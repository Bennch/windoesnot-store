use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use glib::clone;
use glib::ControlFlow;
use gtk::prelude::*;
use gtk::gdk;
use gtk::gio;
use glib::variant::StaticVariantType;
use libadwaita as adw;
use adw::prelude::*;

use crate::core::appstream::AppStreamClient;
use crate::core::cache::{ensure_cache_dirs, load_settings, InstalledCache};
use crate::core::models::{
    ActionKind, PackageSource, PackageSummary, Settings, TerminalMode, ThemeMode,
    TransactionAction, TransactionQueue,
};
use crate::core::providers::aur::Aur;
use crate::core::providers::flatpak::Flatpak;
use crate::core::providers::pacman::Pacman;
use crate::core::providers::{AurProvider, FlatpakProvider, PacmanProvider};
use crate::core::runner::{CommandRunner, LogEvent, RunningHandle};
use crate::core::transactions::{all_upgrade_actions, plan_transactions, plugin_removal_command, TransactionPlan};
use crate::i18n::{t, tf};

pub mod aur_review;
pub mod details;
pub mod home;
pub mod home_data;
pub mod installed;
pub mod search;
pub mod selection;
pub mod settings;
pub mod updates;
pub mod windows;
pub mod widgets;

#[derive(Clone)]
pub struct AppContext {
    pub pacman: Arc<dyn PacmanProvider>,
    pub aur: Arc<dyn AurProvider>,
    pub flatpak: Arc<dyn FlatpakProvider>,
    pub appstream: Arc<AppStreamClient>,
    pub settings: Arc<Mutex<Settings>>,
    pub queue: Arc<Mutex<TransactionQueue>>,
    pub runner: Arc<CommandRunner>,
    pub transaction_in_progress: Arc<Mutex<bool>>,
    pub pacman_installed: Arc<InstalledCache>,
    pub flatpak_installed: Arc<InstalledCache>,
    pub flatpak_available: Arc<Mutex<bool>>,
}

impl AppContext {
    /// Everything installed natively or as Flatpak; call off the main thread.
    pub fn installed_apps(&self) -> crate::core::installation::InstalledApps {
        let flatpak = *self.flatpak_available.lock().unwrap();
        crate::core::installation::InstalledApps::load(self.pacman.as_ref(), flatpak.then(|| self.flatpak.as_ref()))
    }
}

#[derive(Clone)]
pub struct UiHandles {
    pub nav_view: adw::NavigationView,
    pub log_drawer: widgets::log_drawer::LogDrawer,
    pub queue: QueueController,
    pub toasts: adw::ToastOverlay,
    pub selection: selection::Selection,
}

#[derive(Clone)]
pub struct QueueController {
    ctx: AppContext,
    button: gtk::Button,
    log_drawer: widgets::log_drawer::LogDrawer,
    parent: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    finished: FinishedListeners,
    /// Called whenever the queue changes or a run starts, so install buttons can lock themselves.
    changed: FinishedListeners,
    /// Packages of the transaction that is running right now.
    active: Rc<RefCell<Vec<String>>>,
    /// Turns "Start actions immediately" on through its Settings switch, so
    /// the switch, the saved settings and the queue button agree.
    skip_queue: Rc<RefCell<Option<Rc<dyn Fn()>>>>,
}

/// Called on the main thread whenever a transaction run ends, successful or
/// not, so pages can show the new installed state.
type FinishedListeners = Rc<RefCell<Vec<Rc<dyn Fn()>>>>;

impl QueueController {
    pub fn new(
        ctx: AppContext,
        button: gtk::Button,
        log_drawer: widgets::log_drawer::LogDrawer,
        parent: adw::ApplicationWindow,
        toasts: adw::ToastOverlay,
    ) -> Self {
        let finished: FinishedListeners = Rc::new(RefCell::new(Vec::new()));
        let changed: FinishedListeners = Rc::new(RefCell::new(Vec::new()));
        let active: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        {
            // Registered first, so pages see the run as over when their own listener runs.
            let active = active.clone();
            finished.borrow_mut().push(Rc::new(move || active.borrow_mut().clear()));
        }
        let controller = Self { ctx, button, log_drawer, parent, toasts, finished, changed, active, skip_queue: Rc::new(RefCell::new(None)) };
        controller.sync_button();
        controller
    }

    /// Lock an install/remove button while the package is queued or being worked on (no double entries).
    pub fn connect_changed(&self, listener: impl Fn() + 'static) {
        self.changed.borrow_mut().push(Rc::new(listener));
    }

    fn notify_changed(&self) {
        let listeners: Vec<_> = self.changed.borrow().clone();
        for listener in listeners {
            listener();
        }
    }

    /// 0 = free, 1 = waiting in the queue, 2 = running right now.
    pub fn package_state(&self, name: &str) -> u8 {
        if *self.ctx.transaction_in_progress.lock().unwrap() && self.active.borrow().iter().any(|n| n == name) {
            return 2;
        }
        if self.ctx.queue.lock().unwrap().actions.iter().any(|a| a.name == name) {
            return 1;
        }
        0
    }

    fn mark_active(&self, queue: &TransactionQueue) {
        *self.active.borrow_mut() = queue.actions.iter().map(|a| a.name.clone()).collect();
        self.notify_changed();
    }

    pub fn connect_finished(&self, listener: impl Fn() + 'static) {
        self.finished.borrow_mut().push(Rc::new(listener));
    }

    fn update_label(&self) {
        let len = self.ctx.queue.lock().unwrap().len();
        self.button.set_label(&tf("Queue ({})", &[&len]));
        self.sync_button();
        self.notify_changed();
    }

    /// Without the queue (actions start at once) its button is not needed,
    /// unless something is still waiting in it.
    pub fn sync_button(&self) {
        let immediate = self.ctx.settings.lock().unwrap().immediate_actions;
        let waiting = self.ctx.queue.lock().unwrap().len() > 0;
        self.button.set_visible(!immediate || waiting);
    }

    pub fn set_skip_queue(&self, hook: impl Fn() + 'static) {
        *self.skip_queue.borrow_mut() = Some(Rc::new(hook));
    }

    fn toast(&self, message: &str) {
        let toast = adw::Toast::new(message);
        self.toasts.add_toast(toast);
    }

    pub fn add_install(&self, name: String, source: PackageSource, origin: Option<String>) {
        let action = TransactionAction {
            name,
            source,
            kind: ActionKind::Install,
            origin,
        };
        let immediate = self.ctx.settings.lock().unwrap().immediate_actions;
        if immediate {
            if matches!(source, PackageSource::Repo | PackageSource::Aur) {
                self.show_review_dialog_for(Some(TransactionQueue { actions: vec![action] }));
            } else {
                self.execute_action(action);
            }
            return;
        }
        let mut queue = self.ctx.queue.lock().unwrap();
        let added = queue.push(action);
        drop(queue);
        self.update_label();
        if !added {
            self.toast(t("Already in the queue"));
            return;
        }
        // The way out of the queue, right where it shows up (Benni: "keine
        // Lust auf Warteliste?"): switch it off and start what is waiting.
        let toast = adw::Toast::new(t("Added to queue. Rather install right away?"));
        toast.set_button_label(Some(t("Turn off the queue")));
        toast.set_timeout(6);
        let controller = self.clone();
        toast.connect_button_clicked(move |_| {
            if let Some(hook) = controller.skip_queue.borrow().clone() { hook(); }
            controller.sync_button();
            controller.show_review_dialog();
        });
        self.toasts.add_toast(toast);
    }

    pub fn add_remove(&self, name: String, source: PackageSource) {
        if !matches!(source, PackageSource::Repo | PackageSource::Aur) {
            self.finish_remove(name, source, None);
            return;
        }
        // Look first at what pacman would take along (read-only), then ask if it is more than the one program.
        let (tx, rx) = mpsc::channel();
        let probe = name.clone();
        std::thread::spawn(move || { let _ = tx.send(crate::core::removal::removal_preview(&probe)); });
        let controller = self.clone();
        glib::timeout_add_local(Duration::from_millis(50), move || match rx.try_recv() {
            Ok(preview) => {
                controller.confirm_removal(name.clone(), source, preview);
                ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
            Err(_) => {
                controller.finish_remove(name.clone(), source, Some(crate::core::transactions::KEEP_DEPENDENCIES.to_string()));
                ControlFlow::Break
            }
        });
    }

    /// Stage a group together. Native removals are previewed before any action
    /// is queued; -Rn then keeps dependencies and unrelated Flatpak apps safe.
    pub fn add_selected(&self, packages: Vec<PackageSummary>, remove: bool) {
        let actions: Vec<_> = packages.into_iter().filter(|pkg| pkg.installed == remove).map(|pkg| TransactionAction {
            name: pkg.name, source: pkg.source,
            kind: if remove { ActionKind::Remove } else { ActionKind::Install },
            origin: if remove && matches!(pkg.source, PackageSource::Repo | PackageSource::Aur) {
                Some(crate::core::transactions::KEEP_DEPENDENCIES.to_string())
            } else { pkg.origin },
        }).collect();
        if actions.is_empty() { return; }
        if remove {
            let (tx, rx) = mpsc::channel();
            let ctx = self.ctx.clone();
            std::thread::spawn(move || {
                let installed = ctx.installed_apps();
                let mut actions = actions;
                for action in &mut actions {
                    if let Some(actual) = installed.find(&action.name, None).first() {
                        action.name = actual.name.clone();
                        action.source = actual.source;
                        action.origin = matches!(actual.source, PackageSource::Repo | PackageSource::Aur)
                            .then(|| crate::core::transactions::KEEP_DEPENDENCIES.to_string());
                    }
                }
                let names: Vec<_> = actions.iter().filter(|a| matches!(a.source, PackageSource::Repo | PackageSource::Aur)).map(|a| a.name.clone()).collect();
                let previews: Vec<_> = names.iter().map(|name| (name.clone(), crate::core::removal::removal_preview(name))).collect();
                let _ = tx.send((actions, previews));
            });
            let controller = self.clone();
            glib::timeout_add_local(Duration::from_millis(50), move || match rx.try_recv() {
                Ok((actions, previews)) => {
                    let extras: Vec<_> = previews.iter().filter(|(_, p)| !p.extras.is_empty()).map(|(name, p)| format!("{}: {}", name, p.extras.join(", "))).collect();
                    if extras.is_empty() { controller.stage_selected(actions.clone()); }
                    else {
                        let body = format!("{}\n\n{}", t("Removing these programs would also remove:"), extras.join("\n"));
                        let dialog = adw::MessageDialog::new(Some(&controller.parent), Some(t("Remove more than these programs?")), Some(&body));
                        dialog.add_response("cancel", t("Cancel"));
                        dialog.add_response("only", t("Only remove selected programs"));
                        dialog.set_response_appearance("only", adw::ResponseAppearance::Destructive);
                        dialog.set_default_response(Some("cancel"));
                        dialog.set_close_response("cancel");
                        let controller = controller.clone();
                        let confirmed_actions = actions.clone();
                        dialog.connect_response(None, move |_, response| {
                            if response == "only" { controller.stage_selected(confirmed_actions.clone()); }
                        });
                        dialog.present();
                    }
                    ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
                Err(_) => { controller.toast(t("Removal preview failed")); ControlFlow::Break }
            });
        } else { self.stage_selected(actions); }
    }

    fn stage_selected(&self, actions: Vec<TransactionAction>) {
        let immediate = self.ctx.settings.lock().unwrap().immediate_actions;
        if immediate {
            self.show_review_dialog_for(Some(TransactionQueue { actions }));
        } else {
            let mut queue = self.ctx.queue.lock().unwrap();
            for action in actions { queue.push(action); }
            drop(queue);
            self.update_label();
            self.toast(t("Added to queue"));
        }
    }

    fn confirm_removal(&self, name: String, source: PackageSource, preview: crate::core::removal::RemovalPreview) {
        if preview.extras.is_empty() {
            self.finish_remove(name, source, None);
            return;
        }
        let mut body = tf("Removing {} would also remove: {}", &[&name, &preview.extras.join(", ")]);
        if preview.flatpak_apps > 0 {
            body.push_str("\n\n");
            body.push_str(&tf("Your {} Flatpak apps would stop working.", &[&preview.flatpak_apps.to_string()]));
        }
        let dialog = adw::MessageDialog::new(Some(&self.parent), Some(t("Remove more than this program?")), Some(&body));
        dialog.add_response("cancel", t("Cancel"));
        dialog.add_response("only", t("Only remove this program"));
        dialog.add_response("all", t("Remove all of them"));
        dialog.set_response_appearance("only", adw::ResponseAppearance::Suggested);
        dialog.set_response_appearance("all", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("only"));
        dialog.set_close_response("cancel");
        let controller = self.clone();
        dialog.connect_response(None, move |_, response| match response {
            "only" => controller.finish_remove(name.clone(), source, Some(crate::core::transactions::KEEP_DEPENDENCIES.to_string())),
            "all" => controller.finish_remove(name.clone(), source, None),
            _ => {}
        });
        dialog.present();
    }

    fn finish_remove(&self, name: String, source: PackageSource, origin: Option<String>) {
        let action = TransactionAction {
            name,
            source,
            kind: ActionKind::Remove,
            origin,
        };
        let immediate = self.ctx.settings.lock().unwrap().immediate_actions;
        if immediate {
            self.execute_action(action);
            return;
        }
        let mut queue = self.ctx.queue.lock().unwrap();
        let added = queue.push(action);
        drop(queue);
        self.update_label();
        self.toast(if added { t("Added to queue") } else { t("Already in the queue") });
    }

    pub fn add_upgrade_repo(&self) {
        let mut queue = self.ctx.queue.lock().unwrap();
        queue.push(TransactionAction {
            name: String::from("system"),
            source: PackageSource::Repo,
            kind: ActionKind::Upgrade,
            origin: None,
        });
        drop(queue);
        self.update_label();
        self.toast("System upgrade queued");
    }

    pub fn add_upgrade_packages(&self, actions: Vec<TransactionAction>) {
        if actions.is_empty() {
            self.toast("No packages selected");
            return;
        }
        let total = actions.len();
        let mut queue = self.ctx.queue.lock().unwrap();
        let mut added = 0usize;
        for action in actions {
            if queue.push(action) {
                added += 1;
            }
        }
        drop(queue);
        self.update_label();
        if added == 0 {
            self.toast("Selected updates already queued");
        } else if added == total {
            self.toast("Selected updates queued");
        } else {
            self.toast(&tf(
                "Queued {} update(s), skipped {} duplicates",
                &[&added, &(total - added)],
            ));
        }
    }

    pub fn add_upgrade_all(&self) {
        self.add_upgrade_source(None);
    }

    /// Queue the full upgrade of one source, or of all when `only` is None.
    pub fn add_upgrade_source(&self, only: Option<PackageSource>) {
        let aur_available = self.ctx.settings.lock().unwrap().aur_available();
        let flatpak_available = crate::core::cache::command_exists("flatpak");
        let mut queue = self.ctx.queue.lock().unwrap();
        for action in all_upgrade_actions(aur_available, flatpak_available) {
            if only.map_or(true, |source| action.source == source) {
                queue.push(action);
            }
        }
        drop(queue);
        self.update_label();
        self.toast("All updates queued");
    }

    pub fn show_review_dialog(&self) {
        self.show_review_dialog_for(None);
    }

    /// Installs an older cached package file through the privileged helper (`pacman -U`).
    pub fn run_downgrade(&self, file: &std::path::Path) {
        let Some(path) = file.to_str() else { return };
        let mut args = vec![crate::core::transactions::helper_path_public(), "pacman".to_string(), "-U".to_string()];
        if self.ctx.settings.lock().unwrap().allow_noconfirm
            || self.ctx.settings.lock().unwrap().terminal_mode == crate::core::TerminalMode::Integrated
        {
            args.push("--noconfirm".to_string());
        }
        args.push(path.to_string());
        let plan = TransactionPlan { commands: vec![crate::core::CommandSpec::new("pkexec", args)] };
        start_checked_plan(plan, self.ctx.clone(), self.log_drawer.clone(), self.parent.clone(), self.toasts.clone(), self.finished.clone(), None);
    }

    pub fn parent_window(&self) -> adw::ApplicationWindow {
        self.parent.clone()
    }

    fn execute_action(&self, action: TransactionAction) {
        let queue = TransactionQueue { actions: vec![action] };
        let plan = match plan_transactions(&queue, &self.ctx.settings.lock().unwrap()) {
            Ok(plan) => plan,
            Err(err) => { self.toast(&err.to_string()); return; }
        };
        start_checked_plan(plan, self.ctx.clone(), self.log_drawer.clone(), self.parent.clone(), self.toasts.clone(), self.finished.clone(), None);
        self.mark_active(&queue);
    }

    fn show_review_dialog_for(&self, immediate_queue: Option<TransactionQueue>) {
        let immediate_queue = immediate_queue.map(|queue| Rc::new(RefCell::new(queue)));
        let queue = immediate_queue.as_ref().map(|queue| queue.borrow().clone())
            .unwrap_or_else(|| self.ctx.queue.lock().unwrap().clone());
        if queue.is_empty() {
            let dialog = adw::MessageDialog::new(
                Some(&self.parent),
                Some(t("Queue is empty")),
                Some(t("Add install/remove actions first.")),
            );
            dialog.add_response("ok", t("OK"));
            dialog.connect_response(None, |d: &adw::MessageDialog, _| d.close());
            dialog.present();
            return;
        }

        let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let only_updates = queue.actions.iter().all(|action| action.kind == ActionKind::Upgrade);
        // A new native package always goes in together with a full system update.
        let installs_native = queue.actions.iter().any(|action| {
            action.kind == ActionKind::Install && matches!(action.source, PackageSource::Repo | PackageSource::Aur)
        });
        let (heading, body) = if only_updates {
            (t("Install updates"), t("Everything is updated together in one step. Your files and settings stay as they are."))
        } else if installs_native {
            (
                t("This also updates the whole system"),
                t("On Arch a new program is installed together with an update of the whole system. Cancel if you do not want to update right now."),
            )
        } else {
            (t("Review Transactions"), t("Installing native packages also updates the whole system. Matching WinDoesNot components are required."))
        };
        let dialog = adw::MessageDialog::new(Some(&self.parent), Some(heading), Some(body));
        if installs_native {
            // Not just a line of small text: a highlighted notice with the number of waiting updates.
            let notice = gtk::Box::new(gtk::Orientation::Vertical, 4);
            notice.add_css_class("card");
            notice.set_margin_bottom(8);
            let title = gtk::Label::new(Some(t("Not only this program: the whole system is updated.")));
            title.add_css_class("heading");
            title.add_css_class("warning");
            title.set_xalign(0.0);
            title.set_wrap(true);
            title.set_margin_top(8);
            title.set_margin_start(10);
            title.set_margin_end(10);
            let count = gtk::Label::new(Some(t("Counting waiting updates …")));
            count.set_xalign(0.0);
            count.set_wrap(true);
            count.set_margin_start(10);
            count.set_margin_end(10);
            let late = gtk::Label::new(Some(t("Once started, this cannot be cancelled and can take several minutes.")));
            late.add_css_class("dim-label");
            late.set_xalign(0.0);
            late.set_wrap(true);
            late.set_margin_start(10);
            late.set_margin_end(10);
            late.set_margin_bottom(8);
            notice.append(&title);
            notice.append(&count);
            notice.append(&late);
            content.append(&notice);
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(updates::collect_pacman_updates().len());
            });
            glib::timeout_add_local(Duration::from_millis(100), move || match rx.try_recv() {
                Ok(waiting) => {
                    count.set_text(&tf("Currently {} updates are waiting.", &[&waiting]));
                    ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => ControlFlow::Break,
            });
        }
        for action in &queue.actions {
            // The full upgrade's actions are named after their source, not a package.
            let text = match (action.kind, action.name.as_str()) {
                (ActionKind::Upgrade, "system") => t("System and programs").to_string(),
                (ActionKind::Upgrade, "aur") => t("Programs from the AUR").to_string(),
                (ActionKind::Upgrade, "flatpak") => t("Flatpak apps").to_string(),
                (kind, _) => {
                    let template = match kind {
                        ActionKind::Install => "Install {} ({})",
                        ActionKind::Remove => "Remove {} ({})",
                        ActionKind::Upgrade => "Update {} ({})",
                    };
                    tf(template, &[&action.name, &action.source.label()])
                }
            };
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let label = gtk::Label::new(Some(&text));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            label.set_wrap(true);
            let remove = gtk::Button::from_icon_name("window-close-symbolic");
            remove.add_css_class("flat");
            remove.set_valign(gtk::Align::Center);
            remove.set_tooltip_text(Some(t("Remove from queue")));
            // A single AUR package can be looked at before it is built.
            let check = (action.source == PackageSource::Aur && action.kind != ActionKind::Remove && action.name != "aur").then(|| {
                let check = gtk::Button::with_label(t("Check"));
                check.add_css_class("flat");
                check.set_valign(gtk::Align::Center);
                check.set_tooltip_text(Some(t("Show build instructions and hints")));
                let (dialog_for_check, name) = (dialog.clone(), action.name.clone());
                check.connect_clicked(move |_| aur_review::show(&dialog_for_check, name.clone()));
                check
            });
            let (controller, content_for_row, row_for_remove, dialog_for_row, action, local_queue) =
                (self.clone(), content.clone(), row.clone(), dialog.clone(), action.clone(), immediate_queue.clone());
            remove.connect_clicked(move |_| {
                let empty = if let Some(queue) = &local_queue {
                    let mut queue = queue.borrow_mut();
                    queue.remove(&action.name, action.source, action.kind);
                    queue.is_empty()
                } else {
                    let mut queue = controller.ctx.queue.lock().unwrap();
                    queue.remove(&action.name, action.source, action.kind);
                    queue.is_empty()
                };
                content_for_row.remove(&row_for_remove);
                if local_queue.is_none() { controller.update_label(); }
                if empty {
                    dialog_for_row.close();
                }
            });
            row.append(&label);
            if let Some(check) = &check {
                row.append(check);
            }
            row.append(&remove);
            content.append(&row);
        }

        // Arch asks to read its news before upgrading; native installs upgrade
        // the whole system, so show unread items here and mark them read on execute.
        let shown_news: Rc<RefCell<Vec<crate::core::news::NewsItem>>> = Rc::new(RefCell::new(Vec::new()));
        let upgrades_system = queue.actions.iter().any(|action| {
            action.kind != ActionKind::Remove && matches!(action.source, PackageSource::Repo | PackageSource::Aur)
        });
        if upgrades_system {
            content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            let heading = gtk::Label::new(Some(t("Arch news")));
            heading.add_css_class("heading");
            heading.set_xalign(0.0);
            content.append(&heading);
            let news_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
            let pending = gtk::Label::new(Some(t("Checking news …")));
            pending.add_css_class("dim-label");
            pending.set_xalign(0.0);
            news_box.append(&pending);
            content.append(&news_box);
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(crate::core::news::unread().map_err(|err| err.to_string()));
            });
            let shown = shown_news.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || match rx.try_recv() {
                Ok(result) => {
                    news_box.remove(&pending);
                    match result {
                        Ok(items) if items.is_empty() => {
                            let none = gtk::Label::new(Some(t("No unread news.")));
                            none.add_css_class("dim-label");
                            none.set_xalign(0.0);
                            news_box.append(&none);
                        }
                        Ok(mut items) => {
                            // Items that need action come first, each with its warning.
                            items.sort_by_key(|item| !item.needs_intervention());
                            for item in &items {
                                if item.needs_intervention() {
                                    let warning = gtk::Label::new(Some(t("Manual intervention required – read before updating")));
                                    warning.add_css_class("warning");
                                    warning.set_xalign(0.0);
                                    news_box.append(&warning);
                                }
                                let link = gtk::LinkButton::with_label(&item.link, &item.title);
                                link.set_halign(gtk::Align::Start);
                                if let Some(label) = link.child().and_then(|child| child.downcast::<gtk::Label>().ok()) {
                                    label.set_wrap(true);
                                    label.set_xalign(0.0);
                                }
                                news_box.append(&link);
                            }
                            *shown.borrow_mut() = items;
                        }
                        Err(_) => {
                            let offline = gtk::Label::new(Some(t("News could not be loaded (offline?).")));
                            offline.add_css_class("dim-label");
                            offline.set_xalign(0.0);
                            news_box.append(&offline);
                        }
                    }
                    ControlFlow::Break
                }
                Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
                Err(mpsc::TryRecvError::Disconnected) => ControlFlow::Break,
            });
        }

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_min_content_height(260);
        scroller.set_max_content_height(420);
        scroller.set_child(Some(&content));

        dialog.set_extra_child(Some(&scroller));
        dialog.add_response("cancel", t("Cancel"));
        dialog.add_response("execute", t(if installs_native { "Install and update system" } else { "Execute" }));
        dialog.set_response_appearance("execute", adw::ResponseAppearance::Suggested);
        // Safe default: Enter or Escape cancels; the system update has to be chosen on purpose.
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");

        let ctx = self.ctx.clone();
        let log_drawer = self.log_drawer.clone();
        let parent = self.parent.clone();
        let button = self.button.clone();
        let toasts = self.toasts.clone();
        let finished = self.finished.clone();
        let local_queue = immediate_queue.clone();
        let controller = self.clone();

        dialog.connect_response(None, move |d: &adw::MessageDialog, resp| {
            if resp == "execute" {
                crate::core::news::mark_read(&shown_news.borrow());
                // Entries may have been removed in this dialog.
                let queue = local_queue.as_ref().map(|queue| queue.borrow().clone())
                    .unwrap_or_else(|| ctx.queue.lock().unwrap().clone());
                let plan = match plan_transactions(&queue, &ctx.settings.lock().unwrap()) {
                    Ok(plan) => plan,
                    Err(err) => {
                        toasts.add_toast(adw::Toast::new(&err.to_string()));
                        d.close();
                        return;
                    }
                };
                start_checked_plan(plan, ctx.clone(), log_drawer.clone(), parent.clone(), toasts.clone(), finished.clone(),
                    local_queue.is_none().then(|| button.clone()));
                controller.mark_active(&queue);
            }
            d.close();
        });
        dialog.present();
    }
}

pub fn build_ui(app: &adw::Application) {
    let _ = ensure_cache_dirs();

    let settings = load_settings();
    let initial_theme = settings.theme;
    let settings_arc = Arc::new(Mutex::new(settings));
    let ctx = AppContext {
        pacman: Arc::new(Pacman::default()),
        aur: Arc::new(Aur::new(settings_arc.clone())),
        flatpak: Arc::new(Flatpak::default()),
        appstream: Arc::new(AppStreamClient::default()),
        settings: settings_arc,
        queue: Arc::new(Mutex::new(TransactionQueue::default())),
        runner: Arc::new(CommandRunner::default()),
        transaction_in_progress: Arc::new(Mutex::new(false)),
        pacman_installed: Arc::new(InstalledCache::new(std::time::Duration::from_secs(30))),
        flatpak_installed: Arc::new(InstalledCache::new(std::time::Duration::from_secs(30))),
        flatpak_available: Arc::new(Mutex::new(crate::core::cache::command_exists("flatpak"))),
    };

    // App icons for not-installed packages come from AppStream catalogues.
    crate::core::icons::warm_up();

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("WinDoesNot Store")
        .default_width(1200)
        .default_height(800)
        .build();

    if let Some(display) = gdk::Display::default() {
        let icon_theme = gtk::IconTheme::for_display(&display);
        icon_theme.add_search_path("assets/icons");
        // Our own symbols, built in: written to the cache so the icon theme
        // finds them (and recolours the symbolic ones) wherever we run from.
        if let Some(cache) = std::env::var_os("XDG_CACHE_HOME").map(std::path::PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache"))) {
            let root = cache.join("windoesnot-store/icons");
            let dir = root.join("hicolor/scalable/apps");
            if std::fs::create_dir_all(&dir).is_ok() {
                let _ = std::fs::write(dir.join("windoesnot-windows-symbolic.svg"),
                    include_str!("../../assets/icons/hicolor/scalable/apps/windoesnot-windows-symbolic.svg"));
                icon_theme.add_search_path(&root);
            }
        }
    }
    // Freedesktop name: every icon theme (e.g. Win11) supplies its own store icon.
    window.set_icon_name(Some("system-software-install"));

    let header = adw::HeaderBar::new();
    header.add_css_class("aurora-header");

    let queue_button = gtk::Button::with_label(t("Queue (0)"));
    queue_button.add_css_class("suggested-action");
    queue_button.add_css_class("queue-button");

    let sidebar = gtk::ListBox::new();
    // Not "navigation-sidebar": the desktop's gtk.css gives those rows an
    // accent stroke of its own, which stood next to ours (two strokes).
    sidebar.add_css_class("aurora-nav");
    sidebar.set_selection_mode(gtk::SelectionMode::Single);
    sidebar.set_activate_on_single_click(true);

    sidebar.append(&build_nav_row("go-home-symbolic", t("Home")));
    sidebar.append(&build_nav_row("system-search-symbolic", t("Search")));
    let windows_enabled = windows::mode_installed();
    if windows_enabled {
        // Right under Search (Benni, 17.12.2026), not below Settings.
        sidebar.append(&build_nav_row("windoesnot-windows-symbolic", t("Windows apps")));
    }
    sidebar.append(&build_nav_row("view-app-grid-symbolic", t("Installed")));
    sidebar.append(&build_nav_row("system-update-symbolic", t("Updates")));
    sidebar.append(&build_nav_row("preferences-system-symbolic", t("Settings")));

    let sidebar_root = gtk::Box::new(gtk::Orientation::Vertical, 12);
    sidebar_root.add_css_class("sidebar-root");
    sidebar_root.set_size_request(250, -1);
    sidebar_root.set_hexpand(false);
    sidebar_root.set_vexpand(true);

    let sidebar_brand = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    sidebar_brand.add_css_class("sidebar-brand");
    let brand_icon = gtk::Image::from_icon_name("windoesnot");
    brand_icon.set_pixel_size(30);
    let brand_text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let brand_title = gtk::Label::new(Some(t("Store")));
    brand_title.add_css_class("sidebar-brand-title");
    brand_title.set_xalign(0.0);
    let brand_subtitle = gtk::Label::new(Some(t("Apps & updates")));
    brand_subtitle.add_css_class("dim-label");
    brand_subtitle.add_css_class("sidebar-brand-subtitle");
    brand_subtitle.set_xalign(0.0);
    brand_text.append(&brand_title);
    brand_text.append(&brand_subtitle);
    // Settings-style heading only: no logo, subtitle or hint.
    brand_icon.set_visible(false);
    brand_subtitle.set_visible(false);
    // WinDoesNot wordmark followed by "Store"; the variant follows light/dark.
    let brand_logo = gtk::Picture::new();
    brand_logo.add_css_class("brand-logo");
    brand_logo.set_can_shrink(true);
    brand_logo.set_content_fit(gtk::ContentFit::Contain);
    brand_logo.set_size_request(118, -1);
    brand_logo.set_valign(gtk::Align::Center);
    BRAND_LOGO.with(|slot| *slot.borrow_mut() = Some(brand_logo.clone()));
    brand_text.set_valign(gtk::Align::Center);
    sidebar_brand.append(&brand_icon);
    sidebar_brand.append(&brand_logo);
    sidebar_brand.append(&brand_text);

    let sidebar_hint = gtk::Label::new(Some(t("One transaction at a time")));
    sidebar_hint.add_css_class("dim-label");
    sidebar_hint.add_css_class("sidebar-hint");
    sidebar_hint.set_wrap(true);
    sidebar_hint.set_xalign(0.0);

    sidebar_root.append(&sidebar_brand);
    sidebar_root.append(&sidebar);
    sidebar_hint.set_visible(false);
    sidebar_root.append(&sidebar_hint);

    let stack = gtk::Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);

    let home_page = home::HomePage::new();
    let search_page = search::SearchPage::new();
    let installed_page = installed::InstalledPage::new();
    let updates_page = updates::UpdatesPage::new();
    let settings_page = settings::SettingsPage::new();
    let windows_page = windows::WindowsPage::new();

    stack.add_named(&home_page.root, Some("home"));
    stack.add_named(&search_page.root, Some("search"));
    stack.add_named(&installed_page.root, Some("installed"));
    stack.add_named(&updates_page.root, Some("updates"));
    stack.add_named(&settings_page.page, Some("settings"));
    stack.add_named(&windows_page.root, Some("windows"));
    stack.set_visible_child_name("home");

    let nav_view = adw::NavigationView::new();
    let log_drawer = widgets::log_drawer::LogDrawer::new();
    let log_toggle = log_drawer.toggle_button();
    let header_actions = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    header_actions.set_halign(gtk::Align::End);
    header_actions.set_valign(gtk::Align::Start);
    header_actions.set_margin_top(30);
    header_actions.set_margin_end(30);
    header_actions.append(&log_toggle);
    header_actions.append(&queue_button);
    let main_page = adw::NavigationPage::builder()
        .title("WinDoesNot Store")
        .child(&stack)
        .build();
    nav_view.push(&main_page);

    let split = adw::NavigationSplitView::new();
    split.set_min_sidebar_width(250.0);
    split.set_max_sidebar_width(250.0);
    split.set_hexpand(true);
    split.set_vexpand(true);
    let sidebar_page = adw::NavigationPage::builder()
        .title("Navigation")
        .child(&sidebar_root)
        .build();
    let content_page = adw::NavigationPage::builder()
        .title("Content")
        .child(&nav_view)
        .build();
    split.set_sidebar(Some(&sidebar_page));
    split.set_content(Some(&content_page));
    sidebar.select_row(sidebar.row_at_index(nav_visual(0)).as_ref());

    let toast_overlay = adw::ToastOverlay::new();

    let queue_controller = QueueController::new(
        ctx.clone(),
        queue_button.clone(),
        log_drawer.clone(),
        window.clone(),
        toast_overlay.clone(),
    );
    let selection = selection::Selection::new();
    let selection_after_run = selection.clone();
    queue_controller.connect_finished(move || selection_after_run.clear());

    let handles = UiHandles {
        nav_view: nav_view.clone(),
        log_drawer: log_drawer.clone(),
        queue: queue_controller.clone(),
        toasts: toast_overlay.clone(),
        selection: selection.clone(),
    };

    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_css_class("aurora-toolbar");
    // No header bar: the WinDoesNot window title bar (hyprbars) is enough,
    // like the Quickshell settings window.
    let _ = &header;
    toolbar_view.set_content(Some(&split));
    toolbar_view.set_vexpand(true);

    let content_overlay = gtk::Overlay::new();
    content_overlay.set_hexpand(true);
    content_overlay.set_vexpand(true);
    content_overlay.set_child(Some(&toolbar_view));

    let log_widget = log_drawer.widget().clone();
    log_widget.set_hexpand(true);
    log_widget.set_halign(gtk::Align::Fill);
    log_widget.set_valign(gtk::Align::End);
    content_overlay.add_overlay(&log_widget);
    content_overlay.set_measure_overlay(&log_widget, false);
    // Keep both controls reachable on detail pages and above the expanded log panel.
    content_overlay.add_overlay(&header_actions);
    let selection_bar = selection.bar(queue_controller.clone());
    content_overlay.add_overlay(&selection_bar);

    toast_overlay.set_child(Some(&content_overlay));
    toast_overlay.set_hexpand(true);
    toast_overlay.set_vexpand(true);
    window.set_content(Some(&toast_overlay));

    apply_theme(initial_theme);
    crate::desktop::watch(reapply_theme);
    // The System palette depends on the effective light/dark state.
    adw::StyleManager::default().connect_dark_notify(|_| {
        CURRENT_THEME.with(|current| setup_css(current.get()));
    });

    let stack_for_home_search = stack.clone();
    home_page.open_search_btn.connect_clicked(move |_| {
        stack_for_home_search.set_visible_child_name("search");
    });

    let stack_for_home_updates = stack.clone();
    let updates_for_home = updates_page.clone();
    let ctx_for_home_updates = ctx.clone();
    let toasts_for_home_updates = handles.toasts.clone();
    home_page.open_updates_btn.connect_clicked(move |_| {
        stack_for_home_updates.set_visible_child_name("updates");
        updates_for_home.refresh(
            ctx_for_home_updates.clone(),
            Some(toasts_for_home_updates.clone()),
        );
    });

    let stack_for_home_installed = stack.clone();
    let installed_for_home = installed_page.clone();
    let ctx_for_home_installed = ctx.clone();
    let handles_for_home_installed = handles.clone();
    home_page.open_installed_btn.connect_clicked(move |_| {
        stack_for_home_installed.set_visible_child_name("installed");
        installed_for_home.refresh(
            ctx_for_home_installed.clone(),
            handles_for_home_installed.clone(),
        );
    });


    {
        let row = settings_page.immediate_actions_row.clone();
        queue_controller.set_skip_queue(move || row.set_active(true));
        let controller = queue_controller.clone();
        // After the settings page has stored the new value (its handler is
        // connected later, in bind()).
        settings_page.immediate_actions_row.connect_active_notify(move |_| {
            let controller = controller.clone();
            glib::idle_add_local_once(move || controller.sync_button());
        });
    }
    queue_button.connect_clicked(clone!(@strong queue_controller => move |_| {
        queue_controller.show_review_dialog();
    }));

    let ctx_for_sidebar = ctx.clone();
    let stack_for_sidebar = stack.clone();
    let handles_for_sidebar = handles.clone();
    let nav_for_sidebar = nav_view.clone();
    let main_page_for_sidebar = main_page.clone();
    let updates_for_sidebar = updates_page.clone();
    let installed_for_sidebar = installed_page.clone();
    let windows_for_sidebar = windows_page.clone();
    // GTK re-emits row-selected for the current row when focus moves, e.g. when
    // a details page is pushed; returning to the main page then would close it
    // again at once. Only a changed selection switches pages here; clicking the
    // current row is handled by row-activated below.
    let selected_row = Rc::new(std::cell::Cell::new(-1));
    {
        let nav = nav_view.clone();
        let main_page = main_page.clone();
        sidebar.connect_row_activated(move |_, _| {
            let _ = nav.pop_to_page(&main_page);
        });
    }
    sidebar.connect_row_selected(move |_, row| {
        if let Some(row) = row {
            let index = nav_logical(row.index());
            if selected_row.replace(index) == index {
                return;
            }
            let _ = nav_for_sidebar.pop_to_page(&main_page_for_sidebar);
            match index {
                0 => stack_for_sidebar.set_visible_child_name("home"),
                1 => stack_for_sidebar.set_visible_child_name("search"),
                2 => {
                    stack_for_sidebar.set_visible_child_name("installed");
                    installed_for_sidebar.refresh(ctx_for_sidebar.clone(), handles_for_sidebar.clone());
                }
                3 => {
                    stack_for_sidebar.set_visible_child_name("updates");
                    updates_for_sidebar.refresh(ctx_for_sidebar.clone(), Some(handles_for_sidebar.toasts.clone()));
                }
                4 => stack_for_sidebar.set_visible_child_name("settings"),
                5 if windows_enabled => {
                    stack_for_sidebar.set_visible_child_name("windows");
                    windows_for_sidebar.refresh();
                }
                _ => {}
            }
        }
    });
    // Opened from the desktop settings with --updates or --upgrade.
    if matches!(START_PAGE.get(), Some(&"updates") | Some(&"upgrade") | Some(&"windoesnot-updates")) {
        sidebar.select_row(sidebar.row_at_index(nav_visual(3)).as_ref());
    }

    updates_page.connect_apply_all(clone!(@strong queue_controller => move |only| {
        queue_controller.add_upgrade_source(only);
    }));

    if START_PAGE.get() == Some(&"windoesnot-updates") { updates_page.select_windoesnot(); }
    updates_page.connect_only(clone!(@strong queue_controller => move || {
        let dialog = adw::MessageDialog::new(Some(&queue_controller.parent), Some(t("Update WinDoesNot only")),
            Some(t("Only WinDoesNot packages will be updated. If other packages are required, the update stops.")));
        dialog.add_response("cancel", t("Cancel"));
        dialog.add_response("update", t("Update"));
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let controller = queue_controller.clone();
        dialog.connect_response(Some("update"), move |_, _| {
            let args = vec![crate::core::transactions::helper_path_public(), "pacman".to_string(), "--windoesnot-only".to_string(), "--noconfirm".to_string()];
            let plan = TransactionPlan { commands: vec![crate::core::CommandSpec::new("pkexec", args)] };
            start_checked_plan(plan, controller.ctx.clone(), controller.log_drawer.clone(), controller.parent.clone(), controller.toasts.clone(), controller.finished.clone(), None);
        });
        dialog.present();
    }));

    updates_page.connect_install_plugins(clone!(@strong queue_controller => move || {
        queue_controller.add_install("windoesnot-plugins".into(), PackageSource::Repo, None);
    }));

    {
        let ctx_for_details = ctx.clone();
        let handles_for_details = handles.clone();
        updates_page.connect_open_details(move |summary| {
            let flatpak_id = (summary.source == PackageSource::Flatpak).then(|| summary.name.clone());
            details::show_details(&ctx_for_details, &handles_for_details, summary, flatpak_id);
        });
    }

    updates_page.connect_group_update(clone!(@strong queue_controller => move |actions| {
        let whole_system = actions.iter().any(|a| a.source != PackageSource::Flatpak);
        queue_controller.add_upgrade_packages(actions);
        if whole_system {
            queue_controller.toast(t("System packages are updated together: the whole system update is queued."));
        }
    }));

    updates_page.connect_apply_selected(clone!(@strong queue_controller => move |actions| {
        queue_controller.add_upgrade_packages(actions);
    }));

    updates_page.bind(ctx.clone());
    let updates_after_transaction = updates_page.clone();
    let ctx_after_transaction = ctx.clone();
    let installed_after_transaction = installed_page.clone();
    let handles_after_transaction = handles.clone();
    queue_controller.connect_finished(move || {
        updates_after_transaction.refresh(ctx_after_transaction.clone(), None);
        // A removed or installed app must show up in the Installed list without reopening the page.
        installed_after_transaction.refresh(ctx_after_transaction.clone(), handles_after_transaction.clone());
    });
    let aur_updates = updates_page.clone();
    let aur_context = ctx.clone();
    let aur_search = search_page.clone();
    let aur_search_handles = handles.clone();
    settings_page.bind(ctx.clone(), move || {
        aur_search.refresh_sources(&aur_context, &aur_search_handles);
        aur_updates.refresh(aur_context.clone(), None);
    });
    search_page.bind_search(ctx.clone(), handles.clone(), stack.clone());
    // Opening a page lands in its own search field.
    let entry_for_focus = search_page.entry.clone();
    let home_entry_for_focus = home_page.search.clone();
    let installed_entry_for_focus = installed_page.search.clone();
    let updates_entry_for_focus = updates_page.search.clone();
    stack.connect_visible_child_name_notify(move |stack| {
        let entry = match stack.visible_child_name().as_deref() {
            Some("search") => entry_for_focus.clone(),
            Some("home") => home_entry_for_focus.clone(),
            Some("installed") => installed_entry_for_focus.clone(),
            Some("updates") => updates_entry_for_focus.clone(),
            _ => return,
        };
        glib::idle_add_local_once(move || {
            entry.grab_focus();
            entry.set_position(-1);
        });
    });

    // If a result or filter button has focus, typing still starts a search on
    // the current page. Leave shortcuts and actual text editors alone.
    let type_to_search = gtk::EventControllerKey::new();
    type_to_search.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (stack_for_keys, nav_for_keys, main_for_keys) = (stack.clone(), nav_view.clone(), main_page.clone());
    let (home_for_keys, search_for_keys) = (home_page.search.clone(), search_page.entry.clone());
    let (installed_for_keys, updates_for_keys) = (installed_page.search.clone(), updates_page.search.clone());
    let window_for_keys = window.clone();
    type_to_search.connect_key_pressed(move |_, key, _, modifiers| {
        if nav_for_keys.visible_page().as_ref() != Some(&main_for_keys)
            || modifiers.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK)
            || gtk::prelude::GtkWindowExt::focus(&window_for_keys)
                .is_some_and(|focus| focus.is::<gtk::Editable>() || focus.is::<gtk::TextView>())
        {
            return glib::Propagation::Proceed;
        }
        let Some(character) = key.to_unicode().filter(|c| !c.is_control() && !c.is_whitespace()) else {
            return glib::Propagation::Proceed;
        };
        let entry = match stack_for_keys.visible_child_name().as_deref() {
            Some("home") => &home_for_keys,
            Some("search") => &search_for_keys,
            Some("installed") => &installed_for_keys,
            Some("updates") => &updates_for_keys,
            _ => return glib::Propagation::Proceed,
        };
        entry.grab_focus();
        let mut position = -1;
        entry.insert_text(&character.to_string(), &mut position);
        entry.set_position(position);
        glib::Propagation::Stop
    });
    window.add_controller(type_to_search);

    // Enter in the home search field continues on the Search page.
    let (sidebar_for_home_enter, search_entry_for_home) = (sidebar.clone(), search_page.entry.clone());
    home_page.search.connect_activate(move |home_entry| {
        let text = home_entry.text();
        if text.trim().is_empty() {
            return;
        }
        search_entry_for_home.set_text(&text);
        home_entry.set_text("");
        // Through the sidebar so its highlight follows.
        sidebar_for_home_enter.select_row(sidebar_for_home_enter.row_at_index(nav_visual(1)).as_ref());
    });
    home_page.bind(ctx.clone(), handles.clone());

    let updates_page_refresh = updates_page.clone();
    let ctx_updates = ctx.clone();
    let toasts_updates = handles.toasts.clone();
    updates_page_refresh.refresh(ctx_updates.clone(), Some(toasts_updates.clone()));
    glib::timeout_add_local(Duration::from_secs(1800), move || {
        updates_page_refresh.refresh(ctx_updates.clone(), Some(toasts_updates.clone()));
        ControlFlow::Continue
    });

    // "Installed apps" from the Start orb menu: open straight on that page,
    // also when Store is already running.
    let installed_action = gio::SimpleAction::new("show-installed", None);
    let sidebar_for_installed = sidebar.clone();
    let window_for_installed = window.clone();
    installed_action.connect_activate(move |_, _| {
        sidebar_for_installed.select_row(sidebar_for_installed.row_at_index(nav_visual(2)).as_ref());
        window_for_installed.present();
    });
    app.add_action(&installed_action);

    let only_action = gio::SimpleAction::new("show-windoesnot-updates", None);
    let sidebar_for_only = sidebar.clone();
    let page_for_only = updates_page.clone();
    let window_for_only = window.clone();
    only_action.connect_activate(move |_, _| {
        sidebar_for_only.select_row(sidebar_for_only.row_at_index(nav_visual(3)).as_ref());
        page_for_only.select_windoesnot();
        window_for_only.present();
    });
    app.add_action(&only_action);

    // "Update" in the desktop settings while Store is already running: the new process only forwards its arguments, so the
    // running window has to switch to the updates page (and open the review for the full upgrade) itself.
    let updates_action = gio::SimpleAction::new("show-updates", None);
    let sidebar_for_updates = sidebar.clone();
    let window_for_updates = window.clone();
    updates_action.connect_activate(move |_, _| {
        sidebar_for_updates.select_row(sidebar_for_updates.row_at_index(nav_visual(3)).as_ref());
        window_for_updates.present();
    });
    app.add_action(&updates_action);

    let upgrade_action = gio::SimpleAction::new("show-upgrade", None);
    let sidebar_for_upgrade = sidebar.clone();
    let window_for_upgrade = window.clone();
    let controller_for_upgrade = queue_controller.clone();
    upgrade_action.connect_activate(move |_, _| {
        sidebar_for_upgrade.select_row(sidebar_for_upgrade.row_at_index(nav_visual(3)).as_ref());
        window_for_upgrade.present();
        // A second request (another click on the Settings' Update button) must not stack a second review dialog.
        for toplevel in gtk::Window::list_toplevels() {
            if let Ok(dialog) = toplevel.downcast::<adw::MessageDialog>() {
                if dialog.is_visible() && dialog.transient_for().as_ref() == Some(window_for_upgrade.upcast_ref::<gtk::Window>()) {
                    dialog.present();
                    return;
                }
            }
        }
        controller_for_upgrade.add_upgrade_all();
        controller_for_upgrade.show_review_dialog();
    });
    app.add_action(&upgrade_action);

    // A Start-menu request may arrive while Store is already running. The
    // application action is available after activation in either case.
    let open_action = gio::SimpleAction::new("open-desktop", Some(&String::static_variant_type()));
    let open_ctx = ctx.clone();
    let open_handles = handles.clone();
    let open_main_page = main_page.clone();
    open_action.connect_activate(move |_, parameter| {
        let Some(path) = parameter.and_then(|value| value.str()).map(str::to_owned) else { return };
        let ctx = open_ctx.clone();
        let handles = open_handles.clone();
        let main_page = open_main_page.clone();
        let (tx, rx) = mpsc::channel();
        let worker_ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(installed_for_desktop(&worker_ctx, &path));
        });
        glib::timeout_add_local(Duration::from_millis(40), move || match rx.try_recv() {
            Ok(Some(summary)) => {
                let _ = handles.nav_view.pop_to_page(&main_page);
                details::show_details(&ctx, &handles, summary, None);
                ControlFlow::Break
            }
            Ok(None) => {
                handles.toasts.add_toast(adw::Toast::new(t("This app is not managed by Store.")));
                ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => ControlFlow::Break,
        });
    });
    app.add_action(&open_action);

    // App Bridge can request a Store detail page in a fresh or running Store.
    let app_action = gio::SimpleAction::new("open-app", Some(&String::static_variant_type()));
    let app_ctx = ctx.clone();
    let app_handles = handles.clone();
    let app_main_page = main_page.clone();
    let app_sidebar = sidebar.clone();
    let app_search = search_page.entry.clone();
    app_action.connect_activate(move |_, parameter| {
        let Some(id) = parameter.and_then(|value| value.str()).map(str::to_owned) else { return };
        let ctx = app_ctx.clone();
        let handles = app_handles.clone();
        let main_page = app_main_page.clone();
        let sidebar = app_sidebar.clone();
        let search = app_search.clone();
        let (tx, rx) = mpsc::channel();
        let worker_ctx = ctx.clone();
        let worker_id = id.clone();
        std::thread::spawn(move || {
            let results = search_all(&worker_ctx, &worker_id);
            let exact = results.into_iter().find(|item| item.name.eq_ignore_ascii_case(&worker_id));
            let _ = tx.send(exact);
        });
        glib::timeout_add_local(Duration::from_millis(40), move || match rx.try_recv() {
            Ok(Some(summary)) => {
                let flatpak_id = (summary.source == PackageSource::Flatpak).then(|| id.clone());
                let _ = handles.nav_view.pop_to_page(&main_page);
                details::show_details(&ctx, &handles, summary, flatpak_id);
                ControlFlow::Break
            }
            Ok(None) => {
                let fallback = id.rsplit('.').next().unwrap_or(&id).replace('-', " ");
                search.set_text(&fallback);
                sidebar.select_row(sidebar.row_at_index(nav_visual(1)).as_ref());
                ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => ControlFlow::Break,
        });
    });
    app.add_action(&app_action);

    // The initial "home" selection happens before the stack's focus handler
    // is connected, so it needs its own first-window focus.
    if START_PAGE.get().is_none() {
        gtk::prelude::GtkWindowExt::set_focus(&window, Some(&home_page.search));
    }
    window.present();
    if START_PAGE.get().is_none() {
        let initial_search = home_page.search.clone();
        glib::idle_add_local_once(move || {
            initial_search.grab_focus();
            initial_search.set_position(-1);
        });
    }
    if START_PAGE.get() == Some(&"upgrade") {
        let controller = queue_controller.clone();
        glib::idle_add_local_once(move || {
            controller.add_upgrade_all();
            controller.show_review_dialog();
        });
    }
}

/// Page to show at start, set by main from the command line.
pub static START_PAGE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
static SEARCH_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Resolve a launcher to an installed package. Never guess from the display
/// name: translated names and unrelated packages can share that name.
fn installed_for_desktop(ctx: &AppContext, path: &str) -> Option<PackageSummary> {
    let desktop = Path::new(path);
    if !desktop.is_absolute() || desktop.extension().and_then(|ext| ext.to_str()) != Some("desktop") || !desktop.is_file() {
        return None;
    }

    if let Ok(output) = Command::new("pacman").args(["-Qoq", "--", path]).output() {
        if output.status.success() {
            let installed = ctx.pacman.list_installed().unwrap_or_default();
            for name in String::from_utf8_lossy(&output.stdout).lines() {
                if let Some(summary) = installed.iter().find(|item| item.name == name) {
                    return Some(summary.clone());
                }
            }
        }
    }

    let app_id = desktop.file_stem()?.to_str()?;
    ctx.flatpak.list_installed().ok()?.into_iter()
        .find(|item| item.name.eq_ignore_ascii_case(app_id))
}

/// All sources at once, installed-marked and sorted by relevance; blocking.
pub(crate) fn search_all(ctx_thread: &AppContext, query: &str) -> Vec<PackageSummary> {
    let query = query.to_string();
        // Snap whether flatpak is installed once per call so providers
        // and the installed-set lookup agree.
        let flatpak_enabled = *ctx_thread
            .flatpak_available
            .lock()
            .unwrap();
        let aur_enabled = ctx_thread.settings.lock().unwrap().aur_available();

        // Pull the providers and caches we need into locals so the
        // `move` closures below can capture them without dragging
        // the whole AppContext along.
        let pacman_provider = ctx_thread.pacman.clone();
        let aur_provider = ctx_thread.aur.clone();
        let flatpak_provider = ctx_thread.flatpak.clone();

        // Internal channel: sub-threads → collector loop (same thread).
        let (chunk_tx, chunk_rx) = std::sync::mpsc::channel::<SearchChunk>();

        std::thread::scope(|s| {
            // Pacman search
            let tx_p = chunk_tx.clone();
            let pacman_provider_c = pacman_provider.clone();
            let query_c = query.clone();
            s.spawn(move || {
                let result = pacman_provider_c.search(&query_c).unwrap_or_default();
                let _ = tx_p.send(SearchChunk::Pacman(result));
            });

            // AUR search (skipped if AUR is disabled)
            if aur_enabled {
                let tx_a = chunk_tx.clone();
                let aur_provider_c = aur_provider.clone();
                let query_c = query.clone();
                s.spawn(move || {
                    let result = aur_provider_c.search(&query_c).unwrap_or_default();
                    let _ = tx_a.send(SearchChunk::Aur(result));
                });
            }

            // Flatpak search (skipped if flatpak isn't installed)
            if flatpak_enabled {
                let tx_f = chunk_tx.clone();
                let flatpak_provider_c = flatpak_provider.clone();
                let query_c = query.clone();
                s.spawn(move || {
                    let result = flatpak_provider_c.search(&query_c).unwrap_or_default();
                    let _ = tx_f.send(SearchChunk::Flatpak(result));
                });
            }

        });
        drop(chunk_tx);

        // 2) Collect chunks until all expected providers have reported
        //    in (or the channel closes for some other reason).
        let expected = 1 + usize::from(aur_enabled) + usize::from(flatpak_enabled);
        let mut pacman_results = Vec::new();
        let mut aur_results = Vec::new();
        let mut flatpak_results = Vec::new();
        let mut received = 0usize;
        while received < expected {
            match chunk_rx.recv() {
                Ok(SearchChunk::Pacman(v)) => {
                    pacman_results = v;
                    received += 1;
                }
                Ok(SearchChunk::Aur(v)) => {
                    aur_results = v;
                    received += 1;
                }
                Ok(SearchChunk::Flatpak(v)) => {
                    flatpak_results = v;
                    received += 1;
                }
                Err(_) => break,
            }
        }

        // 3) Mark results installed from any source (e.g. a repo hit for an
        //    app that is installed as Flatpak).
        let installed_apps = ctx_thread.installed_apps();
        for pkg in pacman_results.iter_mut().chain(aur_results.iter_mut()).chain(flatpak_results.iter_mut()) {
            apply_installed(pkg, &installed_apps);
        }

        let mut dedup: HashMap<(PackageSource, String), crate::core::models::PackageSummary> =
            HashMap::new();
        for pkg in pacman_results
            .into_iter()
            .chain(aur_results.into_iter())
            .chain(flatpak_results.into_iter())
        {
            let key = (pkg.source, pkg.name.clone());
            dedup.insert(key, pkg);
        }

        let mut results: Vec<_> = dedup.into_values().collect();
        sort_by_relevance(&mut results, &query);
        results
}

fn run_search(query: String, ctx: AppContext, search_page: search::SearchPage, handles: UiHandles) {
    // A slow earlier search (e.g. "l" while typing) must not overwrite newer results.
    let generation = SEARCH_GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let (done_tx, done_rx) = std::sync::mpsc::channel::<Vec<PackageSummary>>();
    let ctx_thread = ctx.clone();
    std::thread::spawn(move || {
        let _ = done_tx.send(search_all(&ctx_thread, &query));
    });

    glib::timeout_add_local(std::time::Duration::from_millis(40), move || match done_rx.try_recv() {
        Ok(results) => {
            if SEARCH_GENERATION.load(std::sync::atomic::Ordering::SeqCst) == generation {
                search_page.set_results(results, &ctx, &handles);
            }
            ControlFlow::Break
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => ControlFlow::Continue,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => ControlFlow::Break,
    });
}

/// Exact name matches first, then names starting with the query, then the rest;
/// repository packages before AUR and Flatpak at equal relevance.
fn sort_by_relevance(results: &mut [PackageSummary], query: &str) {
    let query = query.trim().to_lowercase();
    results.sort_by_cached_key(|pkg| {
        let name = pkg.name.to_lowercase();
        let rank = if name == query {
            0
        } else if name.starts_with(&query) {
            1
        } else if name.contains(&query) {
            2
        } else {
            3
        };
        let source = match pkg.source {
            PackageSource::Repo => 0,
            PackageSource::Aur => 1,
            PackageSource::Flatpak => 2,
        };
        (rank, source, name.len(), name)
    });
}

enum SearchChunk {
    Pacman(Vec<PackageSummary>),
    Aur(Vec<PackageSummary>),
    Flatpak(Vec<PackageSummary>),
}



/// "All actions finished." plus what the user has to do for updated core parts.
fn completion_text() -> String {
    let mut text = t("All actions finished.").to_string();
    if crate::core::status::needs_reboot() {
        text.push_str("\n\n");
        text.push_str(t("Restart the computer to use the new kernel."));
    } else if crate::core::status::needs_relogin() {
        text.push_str("\n\n");
        text.push_str(t("Log out and in again to use the updated desktop."));
    }
    text
}

/// Marks a result as installed when its app is installed from any source.
pub fn apply_installed(pkg: &mut PackageSummary, installed: &crate::core::installation::InstalledApps) {
    pkg.installed_via = installed.find(&pkg.name, None).first().map(|installation| installation.source);
    pkg.installed = pkg.installed_via.is_some();
}

fn start_checked_plan(
    plan: TransactionPlan,
    ctx: AppContext,
    log_drawer: widgets::log_drawer::LogDrawer,
    parent: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    finished: FinishedListeners,
    clear_button: Option<gtk::Button>,
) {
    let parent_dialog = parent.clone();
    let start = move |plan: TransactionPlan| {
        if run_plan(plan, &ctx, &log_drawer, &parent, &toasts, &finished) {
            if let Some(button) = &clear_button {
                ctx.queue.lock().unwrap().clear();
                button.set_label(t("Queue (0)"));
            }
        }
    };
    if !plan.commands.iter().any(|cmd| cmd.args.iter().any(|arg| arg == "-Syu")) {
        start(plan);
        return;
    }
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || { let _ = tx.send(crate::core::desktop_gate::pending_gate()); });
    let start = Rc::new(start);
    glib::timeout_add_local(Duration::from_millis(50), move || match rx.try_recv() {
        Ok(crate::core::desktop_gate::Gate::Ok) => {
            start(plan.clone());
            ControlFlow::Break
        }
        Ok(crate::core::desktop_gate::Gate::Blocked { package, target_version, reason }) => {
            let detail = tf("{} {} does not yet match the WinDoesNot window bars. We will publish a matching version soon.",
                &[&package, &target_version]);
            let body = if reason == "windoesnot-plugins" { detail } else {
                tf("{} {} does not yet match the WinDoesNot desktop components. We will publish a matching version soon.",
                    &[&package, &target_version])
            };
            let dialog = adw::MessageDialog::new(Some(&parent_dialog),
                Some(t("Update waits for matching desktop components")), Some(&body));
            dialog.add_response("later", t("Later"));
            if reason == "windoesnot-plugins" {
                dialog.add_response("force", t("Update anyway"));
                dialog.set_response_appearance("force", adw::ResponseAppearance::Destructive);
            }
            dialog.set_default_response(Some("later"));
            dialog.set_close_response("later");
            let parent_warning = parent_dialog.clone();
            let start_force = start.clone();
            let force_plan = plan.clone();
            dialog.connect_response(None, move |d, response| {
                if response == "force" {
                    let warning = adw::MessageDialog::new(Some(&parent_warning),
                        Some(t("Window bars will be unavailable")),
                        Some(t("The window bars will be missing until matching plugins are available and installed again.")));
                    warning.add_response("later", t("Later"));
                    warning.add_response("force", t("Update anyway"));
                    warning.set_response_appearance("force", adw::ResponseAppearance::Destructive);
                    warning.set_default_response(Some("later"));
                    warning.set_close_response("later");
                    let start_confirmed = start_force.clone();
                    let plan_confirmed = force_plan.clone();
                    warning.connect_response(None, move |w, choice| {
                        if choice == "force" {
                            let mut plan = plan_confirmed.clone();
                            plan.commands.insert(0, plugin_removal_command());
                            start_confirmed(plan);
                        }
                        w.close();
                    });
                    warning.present();
                }
                d.close();
            });
            dialog.present();
            ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => ControlFlow::Break,
    });
}

fn run_plan(
    plan: TransactionPlan,
    ctx: &AppContext,
    log_drawer: &widgets::log_drawer::LogDrawer,
    parent: &adw::ApplicationWindow,
    toasts: &adw::ToastOverlay,
    finished: &FinishedListeners,
) -> bool {
    if plan.commands.is_empty() {
        return false;
    }

    {
        let mut in_progress = ctx.transaction_in_progress.lock().unwrap();
        if *in_progress {
            toasts.add_toast(adw::Toast::new(
                "A transaction is already running. Wait for it to finish.",
            ));
            return false;
        }
        *in_progress = true;
    }

    let active_managers = match active_package_managers() {
        Ok(active) => active,
        Err(err) => {
            *ctx.transaction_in_progress.lock().unwrap() = false;
            toasts.add_toast(adw::Toast::new(t("Failed to check package manager status")));
            log_drawer.set_visible(true);
            log_drawer.show_notice(t("Failed to check package manager status"));
            log_drawer.append_line(
                &tf("Failed to check active package managers: {}", &[&err]),
                ctx.runner.log_limit,
            );
            return false;
        }
    };

    if !active_managers.is_empty() {
        *ctx.transaction_in_progress.lock().unwrap() = false;
        toasts.add_toast(adw::Toast::new(
            "Another package manager process is already running",
        ));
        log_drawer.set_visible(true);
        log_drawer.show_notice(t("Another package manager process is already running"));
        log_drawer.append_line(
            &tf(
                "Refusing to start: active package manager process detected: {}",
                &[&active_managers.join(", ")],
            ),
            ctx.runner.log_limit,
        );
        return false;
    }

    if Path::new("/var/lib/pacman/db.lck").exists() {
        *ctx.transaction_in_progress.lock().unwrap() = false;
        toasts.add_toast(adw::Toast::new(t("Pacman lock file present")));
        log_drawer.set_visible(true);
        log_drawer.show_notice(t("Pacman lock file present"));
        log_drawer.append_line(
            "Refusing to start because /var/lib/pacman/db.lck exists. Use the Clear Lock button in Logs.",
            ctx.runner.log_limit,
        );
        return false;
    }

    log_drawer.clear();
    log_drawer.set_visible(true);
    log_drawer.begin_transaction();

    let commands = Rc::new(RefCell::new(plan.commands));
    let ctx_clone = ctx.clone();
    let log_drawer = log_drawer.clone();
    let parent = parent.clone();
    let toasts = toasts.clone();
    let prompt_open = Rc::new(RefCell::new(false));
    let lock_hint_shown = Rc::new(RefCell::new(false));
    let abi_conflict = Rc::new(RefCell::new(false));
    let in_progress = ctx_clone.transaction_in_progress.clone();
    // Every end of the run, successful or not, may have changed installed packages.
    let notify_finished: Rc<dyn Fn()> = {
        let (finished, ctx) = (finished.clone(), ctx.clone());
        Rc::new(move || {
            ctx.pacman_installed.invalidate();
            ctx.flatpak_installed.invalidate();
            let listeners: Vec<_> = finished.borrow().clone();
            for listener in listeners {
                listener();
            }
        })
    };

    // Slot that always points at the handle of the currently-running
    // command. The log-drawer Cancel button calls this, which terminates
    // the child / process group. The cell is cleared once the transaction
    // finishes (success or failure) so the button can't kill something
    // that no longer exists.
    let current_handle: Rc<RefCell<Option<RunningHandle>>> = Rc::new(RefCell::new(None));
    {
        let log_drawer_for_cancel = log_drawer.clone();
        let current_handle_for_cancel = current_handle.clone();
        log_drawer.set_cancel_handler(Some(move || {
            if let Some(handle) = current_handle_for_cancel.borrow().as_ref() {
                handle.cancel();
            }
            log_drawer_for_cancel.set_cancel_handler(None::<fn()>);
        }));
    }

    let next: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let next_clone = next.clone();

    *next.borrow_mut() = Some(Box::new(move || {
        let mut cmds = commands.borrow_mut();
        if cmds.is_empty() {
            *in_progress.lock().unwrap() = false;
            log_drawer.append_line(t("Transactions complete"), ctx_clone.runner.log_limit);
            log_drawer.finish_transaction(true);
            notify_finished();
            log_drawer.set_cancel_handler(None::<fn()>);
            let dialog = adw::MessageDialog::new(
                Some(&parent),
                Some(t("Transactions complete")),
                Some(&completion_text()),
            );
            dialog.add_response("ok", t("OK"));
            dialog.connect_response(None, |d: &adw::MessageDialog, _| d.close());
            dialog.present();
            toasts.add_toast(adw::Toast::new(t("Transactions complete")));
            return;
        }
        let cmd = cmds.remove(0);
        let pacman_upgrade = cmd.args.iter().any(|arg| arg == "pacman")
            && cmd.args.iter().any(|arg| arg == "-Syu" || arg == "--windoesnot-only");
        let dependency_failure = Rc::new(RefCell::new(false));
        let unsatisfied: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let transaction_started = Rc::new(RefCell::new(false));
        log_drawer.begin_command();
        let interactive = !cmd.args.iter().any(|arg| arg == "--noconfirm");
        let command_trace = format!("$ {}", cmd.display_line());
        let (tx, rx) = mpsc::channel();
        let (input_tx, input_rx) = mpsc::channel();
        let runner = ctx_clone.runner.clone();
        let log_limit = runner.log_limit;
        log_drawer.append_line(&command_trace, log_limit);

        let (terminal_mode, terminal_emulator) = {
            let settings = ctx_clone.settings.lock().unwrap();
            (settings.terminal_mode, settings.terminal_emulator)
        };

        let start_result = match terminal_mode {
            TerminalMode::External => {
                log_drawer.append_line(
                    &tf(
                        "Launching command in external terminal ({})",
                        &[&terminal_emulator.label()],
                    ),
                    log_limit,
                );
                runner.run_external_terminal(cmd, terminal_emulator, tx)
            }
            TerminalMode::Integrated => runner.run_streaming(cmd, tx, Some(input_rx)),
        };

        let handle = match start_result {
            Ok(h) => h,
            Err(err) => {
                *in_progress.lock().unwrap() = false;
                log_drawer.finish_transaction(false);
                notify_finished();
                log_drawer.set_cancel_handler(None::<fn()>);
                toasts.add_toast(adw::Toast::new(t("Failed to start command")));
                log_drawer.append_line(&tf("Failed to start command: {}", &[&err]), log_limit);
                return;
            }
        };
        *current_handle.borrow_mut() = Some(handle);

        let next_inner = next_clone.clone();
        let log_drawer = log_drawer.clone();
        let toasts = toasts.clone();
        let parent = parent.clone();
        let prompt_open = prompt_open.clone();
        let lock_hint_shown = lock_hint_shown.clone();
        let abi_conflict = abi_conflict.clone();
        let in_progress = in_progress.clone();
        let current_handle = current_handle.clone();
        let notify_finished = notify_finished.clone();
        // --noconfirm answers every prompt itself; a dialog would only linger.
        let allow_prompt_dialog = terminal_mode == TerminalMode::Integrated && interactive;
    // No output for a long time usually means the command waits for the password dialog: say so instead of
    // leaving "Working…" on screen without a hint.
    let got_output = Rc::new(std::cell::Cell::new(false));
    {
        let got_output = got_output.clone();
        let current_handle = current_handle.clone();
        let log_drawer = log_drawer.clone();
        let toasts = toasts.clone();
        glib::timeout_add_local_once(Duration::from_secs(25), move || {
            if !got_output.get() && current_handle.borrow().is_some() {
                log_drawer.append_line(t("Waiting for the authentication. If no password window is open, cancel and try again."), log_limit);
                toasts.add_toast(adw::Toast::new(t("Waiting for the authentication")));
            }
        });
    }
    let got_output_loop = got_output.clone();
    glib::idle_add_local(move || match rx.try_recv() {
            Ok(event) => {
                match event {
                    LogEvent::Line(line) => {
                        got_output_loop.set(true);
                        log_drawer.observe_line(&line);
                        if allow_prompt_dialog && should_prompt(&line) && !*prompt_open.borrow() {
                            *prompt_open.borrow_mut() = true;
                            show_prompt_dialog(
                                &parent,
                                &line,
                                input_tx.clone(),
                                prompt_open.clone(),
                            );
                        }
                        log_drawer.append_line(&line, log_limit);
                        if pacman_upgrade && is_pacman_dependency_failure(&line) {
                            *dependency_failure.borrow_mut() = true;
                        }
                        if pacman_upgrade {
                            if let Some(item) = unsatisfied_dependency(&line) {
                                let mut list = unsatisfied.borrow_mut();
                                if list.len() < 5 && !list.contains(&item) {
                                    list.push(item);
                                }
                            }
                            if is_package_progress_line(&line) {
                                *transaction_started.borrow_mut() = true;
                            }
                        }
                        if is_component_abi_conflict(&line) {
                            *abi_conflict.borrow_mut() = true;
                        }
                        if !*lock_hint_shown.borrow() {
                            let lower = line.to_lowercase();
                            if lower.contains("unable to lock database")
                                || lower.contains("could not lock database")
                                || lower.contains("/var/lib/pacman/db.lck")
                            {
                                *lock_hint_shown.borrow_mut() = true;
                                log_drawer.append_line(
                                    "Hint: pacman lock detected. If no active package manager is running, remove it with: sudo rm -f /var/lib/pacman/db.lck",
                                    log_limit,
                                );
                                toasts.add_toast(adw::Toast::new(t("Pacman lock file detected")));
                            }
                        }
                    }
                    LogEvent::Finished(code) => {
                        *current_handle.borrow_mut() = None;
                        if code != 0 {
                            *in_progress.lock().unwrap() = false;
                            log_drawer.append_line(&tf("Command failed ({})", &[&code]), log_limit);
                            log_drawer.finish_transaction(false);
                            notify_finished();
                            log_drawer.set_cancel_handler(None::<fn()>);
                            toasts.add_toast(adw::Toast::new(&tf(
                                "Command failed ({})",
                                &[&code],
                            )));
                            // The queue stops at the first failure; say so instead of
                            // leaving only the raw log.
                            let (heading, body) = if *abi_conflict.borrow() {
                                (t("System update not possible yet"),
                                 t("The new system packages need matching WinDoesNot components, which are not available yet. Nothing was changed and the remaining actions were not run. Please try again later."))
                            } else if *transaction_started.borrow() && pacman_upgrade {
                                (t("Update incomplete"),
                                 t("The system update stopped after package changes had begun. Do not restart yet: run the update again and wait until it finishes. Details are in the log."))
                            } else if *dependency_failure.borrow() {
                                (t("System update could not be prepared"),
                                 t("The package manager could not resolve the required dependencies, so this system update was not installed. Earlier actions in the queue may already have completed; remaining actions were not run. See the log for the affected packages. Wait and retry the full update later. See Known limitations: https://windoesnot.me/en/help/known-limitations/#libffi-update"))
                            } else {
                                (t("Action failed"),
                                 t("The remaining actions were not run. Details are in the log."))
                            };
                            let affected = unsatisfied.borrow().join("\n");
                            let body_text = if *dependency_failure.borrow() && !affected.is_empty() {
                                format!("{body}\n\n{}\n{affected}", t("Affected packages:"))
                            } else {
                                body.to_string()
                            };
                            let dialog = adw::MessageDialog::new(Some(&parent), Some(heading), Some(&body_text));
                            dialog.add_response("ok", t("OK"));
                            dialog.connect_response(None, |d: &adw::MessageDialog, _| d.close());
                            dialog.present();
                        } else if let Some(next) = &*next_inner.borrow() {
                            next();
                        } else {
                            *in_progress.lock().unwrap() = false;
                            notify_finished();
                            log_drawer.set_cancel_handler(None::<fn()>);
                        }
                        return ControlFlow::Break;
                    }
                }
                ControlFlow::Continue
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                *in_progress.lock().unwrap() = false;
                log_drawer.finish_transaction(false);
                notify_finished();
                log_drawer.set_cancel_handler(None::<fn()>);
                ControlFlow::Break
            }
        });
    }) as Box<dyn Fn()>);

    {
        let next_ref = next.borrow();
        if let Some(next_fn) = next_ref.as_ref() {
            next_fn();
        }
    }
    true
}

fn active_package_managers() -> Result<Vec<String>, String> {
    let mut active = Vec::new();
    let names = ["pacman", "yay", "paru", "pamac", "pkcon", "packagekitd", "windoesnot-store-helper"];
    for name in names {
        match Command::new("pgrep").arg("-x").arg(name).status() {
            Ok(status) if status.success() => active.push(name.to_string()),
            Ok(_) => {}
            Err(err) => return Err(format!("pgrep failed for {name}: {err}")),
        }
    }
    Ok(active)
}

/// "unable to satisfy dependency 'X' required by Y" (English or German pacman output) -> "X (Y)".
fn unsatisfied_dependency(line: &str) -> Option<String> {
    let lower = line.to_lowercase();
    if !(lower.contains("unable to satisfy dependency") || lower.contains("unerfüllbare abhängigkeit")) {
        return None;
    }
    let dep: String = line.split(|c| c == '\'' || c == '»' || c == '«').nth(1)?.trim().to_string();
    let by = line.rsplit(|c: char| c == ' ').next().unwrap_or("").trim().to_string();
    if dep.is_empty() || by.is_empty() { return None; }
    Some(format!("{dep} ({by})"))
}

/// "(3/120) upgrading foo" style lines after the preparation phase; checks and key lines do not count.
fn is_package_progress_line(line: &str) -> bool {
    let trimmed = line.trim_start();
    let Some(rest) = trimmed.strip_prefix('(') else { return false };
    let Some((counter, text)) = rest.split_once(')') else { return false };
    let mut parts = counter.split('/');
    let numeric = parts.next().map_or(false, |a| !a.is_empty() && a.chars().all(|c| c.is_ascii_digit()))
        && parts.next().map_or(false, |b| !b.is_empty() && b.chars().all(|c| c.is_ascii_digit()));
    if !numeric { return false; }
    let lower = text.to_lowercase();
    !["checking", "prüf", "loading", "lade", "keyring", "schlüssel", "conflict", "konflikt", "disk space", "speicherplatz", "integrity", "integrität", "retrieving", "download"]
        .iter().any(|w| lower.contains(w))
}

fn is_pacman_dependency_failure(line: &str) -> bool {
    let line = line.to_lowercase();
    (line.contains("failed to prepare transaction") && line.contains("could not satisfy dependencies"))
        || (line.contains("vorgang konnte nicht vorbereitet werden") && line.contains("abhängigkeiten nicht erfüllen"))
}

/// pacman refuses a full upgrade because a WinDoesNot package pins the exact
/// Hyprland/Qt build it was compiled against.
fn is_component_abi_conflict(line: &str) -> bool {
    line.contains("breaks dependency") && line.contains("required by windoesnot-")
}

fn should_prompt(line: &str) -> bool {
    let l = line.to_lowercase();
    l.contains("packages to cleanbuild")
        || l.contains("proceed with installation")
        || l.contains("proceed with transaction")
        || l.contains("enter a number")
        || l.contains("[y/n]")
        || l.contains("[y]")
        || l.ends_with("?")
}

fn show_prompt_dialog(
    parent: &adw::ApplicationWindow,
    prompt: &str,
    input_tx: mpsc::Sender<String>,
    prompt_open: Rc<RefCell<bool>>,
) {
    // Clean the prompt text: strip trailing ": y", ": n", ": " etc.
    let clean_prompt = prompt
        .trim_end_matches(|c: char| c == ':' || c == ' ')
        .to_string();

    let dialog = adw::MessageDialog::new(
        Some(parent),
        Some("Input Required"),
        Some(&clean_prompt),
    );

    let lower = clean_prompt.to_lowercase();
    let is_yn = lower.contains("[y/n]") || lower.contains("[y/n]");

    if is_yn {
        let _ = input_tx.send("y".to_string());
        *prompt_open.borrow_mut() = false;
        return;
    } else {
        // Generic prompt with all options
        let entry = gtk::Entry::new();
        entry.set_placeholder_text(Some(t("Enter response (e.g., y, n, 1)")));
        dialog.set_extra_child(Some(&entry));

        dialog.add_response("n", t("No"));
        dialog.add_response("ab", t("Abort"));
        dialog.add_response("a", t("All"));
        dialog.add_response("i", t("Installed"));
        dialog.add_response("no", t("NotInstalled"));
        dialog.add_response("cancel", t("Cancel"));
        dialog.add_response("y", t("Yes"));
        dialog.set_response_appearance("y", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("y"));
        dialog.set_close_response("cancel");

        let prompt_open_send = prompt_open.clone();
        let input_tx_send = input_tx.clone();
        dialog.connect_response(Some("send"), move |d, _| {
            let text = entry.text().to_string();
            let _ = input_tx_send.send(text);
            *prompt_open_send.borrow_mut() = false;
            d.close();
        });
        dialog.connect_response(Some("cancel"), move |d, _| {
            d.close();
        });
    }

    let input_tx_quick = input_tx.clone();
    let prompt_open_quick = prompt_open.clone();
    dialog.connect_response(Some("y"), move |d, _| {
        let _ = input_tx_quick.send("y".to_string());
        *prompt_open_quick.borrow_mut() = false;
        d.close();
    });
    let input_tx_quick2 = input_tx.clone();
    let prompt_open_quick2 = prompt_open.clone();
    dialog.connect_response(Some("n"), move |d, _| {
        let _ = input_tx_quick2.send("n".to_string());
        *prompt_open_quick2.borrow_mut() = false;
        d.close();
    });
    let prompt_open_a = prompt_open.clone();
    let input_tx_a = input_tx.clone();
    dialog.connect_response(Some("a"), move |d, _| {
        let _ = input_tx_a.send("a".to_string());
        *prompt_open_a.borrow_mut() = false;
        d.close();
    });
    let prompt_open_i = prompt_open.clone();
    let input_tx_i = input_tx.clone();
    dialog.connect_response(Some("i"), move |d, _| {
        let _ = input_tx_i.send("i".to_string());
        *prompt_open_i.borrow_mut() = false;
        d.close();
    });
    let prompt_open_no = prompt_open.clone();
    let input_tx_no = input_tx.clone();
    dialog.connect_response(Some("no"), move |d, _| {
        let _ = input_tx_no.send("no".to_string());
        *prompt_open_no.borrow_mut() = false;
        d.close();
    });
    let prompt_open_ab = prompt_open.clone();
    let input_tx_ab = input_tx.clone();
    dialog.connect_response(Some("ab"), move |d, _| {
        let _ = input_tx_ab.send("ab".to_string());
        *prompt_open_ab.borrow_mut() = false;
        d.close();
    });
    dialog.present();
}

thread_local! {
    static AURORA_CSS_PROVIDER: RefCell<Option<gtk::CssProvider>> = RefCell::new(None);
}

struct ThemePalette {
    toolbar_from: &'static str,
    toolbar_to: &'static str,
    header_bg: &'static str,
    header_border: &'static str,
    sidebar_from: &'static str,
    sidebar_to: &'static str,
    sidebar_border: &'static str,
    nav_selected_from: &'static str,
    nav_selected_to: &'static str,
    nav_selected_shadow: &'static str,
    card_from: &'static str,
    card_to: &'static str,
    card_border: &'static str,
    page_bg: &'static str,
    table_header_bg: &'static str,
    table_header_border: &'static str,
    table_header_text: &'static str,
    scroller_border: &'static str,
    scroller_bg: &'static str,
    row_border: &'static str,
    row_bg: &'static str,
    row_hover_bg: &'static str,
    pill_from: &'static str,
    pill_to: &'static str,
    pill_secondary_from: &'static str,
    pill_secondary_to: &'static str,
    pill_secondary_fg: &'static str,
}

fn palette_for_theme(theme: ThemeMode) -> ThemePalette {
    match theme {
        ThemeMode::System => {
            if adw::StyleManager::default().is_dark() {
                palette_for_theme(ThemeMode::Dark)
            } else {
                palette_for_theme(ThemeMode::Light)
            }
        }
        // WinDoesNot palette: colours of the Quickshell settings window.
        ThemeMode::Light => ThemePalette {
            toolbar_from: "#f2f2f2",
            toolbar_to: "#f2f2f2",
            header_bg: "#f2f2f2",
            header_border: "#f2f2f2",
            sidebar_from: "#e6e6e6",
            sidebar_to: "#e6e6e6",
            sidebar_border: "#e6e6e6",
            nav_selected_from: "#c8c8c8",
            nav_selected_to: "#c8c8c8",
            nav_selected_shadow: "rgba(0, 0, 0, 0)",
            card_from: "#f5f5f5",
            card_to: "#f5f5f5",
            card_border: "#d0d0d0",
            page_bg: "#f2f2f2",
            table_header_bg: "#f5f5f5",
            table_header_border: "#d0d0d0",
            table_header_text: "#666666",
            scroller_border: "#d0d0d0",
            scroller_bg: "#f2f2f2",
            row_border: "#d0d0d0",
            row_bg: "#f5f5f5",
            row_hover_bg: "#e6e6e6",
            pill_from: "#fe6f2d",
            pill_to: "#fe6f2d",
            pill_secondary_from: "#d0d0d0",
            pill_secondary_to: "#d0d0d0",
            pill_secondary_fg: "#444444",
        },
        // WinDoesNot palette: colours of the Quickshell settings window.
        ThemeMode::Dark => ThemePalette {
            toolbar_from: "#202020",
            toolbar_to: "#202020",
            header_bg: "#202020",
            header_border: "#202020",
            sidebar_from: "#171717",
            sidebar_to: "#171717",
            sidebar_border: "#171717",
            nav_selected_from: "#2a2a2a",
            nav_selected_to: "#2a2a2a",
            nav_selected_shadow: "rgba(0, 0, 0, 0)",
            card_from: "#141414",
            card_to: "#141414",
            card_border: "#3a3a3a",
            page_bg: "#202020",
            table_header_bg: "#141414",
            table_header_border: "#3a3a3a",
            table_header_text: "#888888",
            scroller_border: "#3a3a3a",
            scroller_bg: "#202020",
            row_border: "#3a3a3a",
            row_bg: "#141414",
            row_hover_bg: "#1e1e1e",
            pill_from: "#fe6f2d",
            pill_to: "#fe6f2d",
            pill_secondary_from: "#3a3a3a",
            pill_secondary_to: "#3a3a3a",
            pill_secondary_fg: "#cccccc",
        },
        ThemeMode::Ocean => ThemePalette {
            toolbar_from: "rgba(4, 28, 46, 0.96)",
            toolbar_to: "rgba(5, 45, 71, 0.96)",
            header_bg: "rgba(5, 26, 43, 0.88)",
            header_border: "rgba(74, 167, 207, 0.24)",
            sidebar_from: "rgba(6, 30, 50, 0.95)",
            sidebar_to: "rgba(3, 23, 40, 0.95)",
            sidebar_border: "rgba(67, 171, 210, 0.27)",
            nav_selected_from: "#0aa0d6",
            nav_selected_to: "#1dc4f0",
            nav_selected_shadow: "rgba(15, 152, 211, 0.30)",
            card_from: "rgba(11, 42, 64, 0.94)",
            card_to: "rgba(9, 33, 54, 0.92)",
            card_border: "rgba(74, 171, 209, 0.30)",
            page_bg: "rgba(7, 33, 52, 0.45)",
            table_header_bg: "rgba(8, 41, 63, 0.78)",
            table_header_border: "rgba(72, 163, 201, 0.22)",
            table_header_text: "rgba(177, 226, 242, 0.90)",
            scroller_border: "rgba(73, 163, 202, 0.22)",
            scroller_bg: "rgba(5, 28, 44, 0.44)",
            row_border: "rgba(71, 163, 202, 0.24)",
            row_bg: "rgba(10, 37, 58, 0.76)",
            row_hover_bg: "rgba(13, 48, 72, 0.86)",
            pill_from: "rgba(18, 156, 223, 0.95)",
            pill_to: "rgba(35, 196, 237, 0.95)",
            pill_secondary_from: "rgba(42, 193, 156, 0.92)",
            pill_secondary_to: "rgba(70, 224, 181, 0.92)",
            pill_secondary_fg: "#08271f",
        },
        ThemeMode::Emerald => ThemePalette {
            toolbar_from: "rgba(10, 34, 23, 0.96)",
            toolbar_to: "rgba(14, 49, 32, 0.96)",
            header_bg: "rgba(9, 29, 20, 0.88)",
            header_border: "rgba(93, 178, 128, 0.23)",
            sidebar_from: "rgba(11, 36, 24, 0.95)",
            sidebar_to: "rgba(8, 26, 18, 0.95)",
            sidebar_border: "rgba(91, 182, 130, 0.28)",
            nav_selected_from: "#1ba36f",
            nav_selected_to: "#2ec68a",
            nav_selected_shadow: "rgba(26, 157, 103, 0.30)",
            card_from: "rgba(14, 47, 31, 0.94)",
            card_to: "rgba(10, 36, 24, 0.92)",
            card_border: "rgba(96, 178, 130, 0.30)",
            page_bg: "rgba(10, 35, 23, 0.46)",
            table_header_bg: "rgba(13, 43, 29, 0.78)",
            table_header_border: "rgba(89, 170, 124, 0.22)",
            table_header_text: "rgba(190, 233, 203, 0.90)",
            scroller_border: "rgba(91, 173, 126, 0.22)",
            scroller_bg: "rgba(8, 29, 19, 0.44)",
            row_border: "rgba(93, 173, 126, 0.24)",
            row_bg: "rgba(13, 40, 27, 0.76)",
            row_hover_bg: "rgba(17, 54, 35, 0.86)",
            pill_from: "rgba(29, 176, 110, 0.95)",
            pill_to: "rgba(54, 209, 139, 0.95)",
            pill_secondary_from: "rgba(64, 195, 126, 0.92)",
            pill_secondary_to: "rgba(106, 227, 165, 0.92)",
            pill_secondary_fg: "#0a2a1a",
        },
        ThemeMode::Sunset => ThemePalette {
            toolbar_from: "rgba(46, 23, 20, 0.96)",
            toolbar_to: "rgba(62, 31, 24, 0.96)",
            header_bg: "rgba(44, 21, 18, 0.88)",
            header_border: "rgba(205, 121, 94, 0.25)",
            sidebar_from: "rgba(48, 24, 20, 0.95)",
            sidebar_to: "rgba(37, 18, 15, 0.95)",
            sidebar_border: "rgba(207, 120, 94, 0.28)",
            nav_selected_from: "#e06a3f",
            nav_selected_to: "#ff965c",
            nav_selected_shadow: "rgba(207, 104, 67, 0.32)",
            card_from: "rgba(63, 32, 25, 0.94)",
            card_to: "rgba(51, 25, 20, 0.92)",
            card_border: "rgba(194, 117, 91, 0.30)",
            page_bg: "rgba(42, 22, 18, 0.47)",
            table_header_bg: "rgba(57, 28, 22, 0.78)",
            table_header_border: "rgba(189, 114, 87, 0.24)",
            table_header_text: "rgba(243, 209, 193, 0.90)",
            scroller_border: "rgba(190, 115, 88, 0.24)",
            scroller_bg: "rgba(38, 19, 16, 0.44)",
            row_border: "rgba(193, 117, 90, 0.26)",
            row_bg: "rgba(57, 29, 23, 0.76)",
            row_hover_bg: "rgba(71, 37, 28, 0.86)",
            pill_from: "rgba(225, 104, 63, 0.96)",
            pill_to: "rgba(255, 149, 86, 0.96)",
            pill_secondary_from: "rgba(255, 140, 98, 0.92)",
            pill_secondary_to: "rgba(255, 181, 124, 0.92)",
            pill_secondary_fg: "#3a170d",
        },
        ThemeMode::Graphite => ThemePalette {
            toolbar_from: "rgba(23, 27, 36, 0.96)",
            toolbar_to: "rgba(30, 36, 48, 0.96)",
            header_bg: "rgba(19, 23, 31, 0.88)",
            header_border: "rgba(124, 137, 162, 0.20)",
            sidebar_from: "rgba(24, 29, 39, 0.95)",
            sidebar_to: "rgba(18, 22, 31, 0.95)",
            sidebar_border: "rgba(125, 138, 164, 0.24)",
            nav_selected_from: "#647aa4",
            nav_selected_to: "#86a0cf",
            nav_selected_shadow: "rgba(96, 119, 166, 0.28)",
            card_from: "rgba(29, 35, 48, 0.94)",
            card_to: "rgba(23, 28, 39, 0.92)",
            card_border: "rgba(121, 136, 165, 0.28)",
            page_bg: "rgba(20, 25, 35, 0.46)",
            table_header_bg: "rgba(27, 33, 45, 0.78)",
            table_header_border: "rgba(120, 135, 164, 0.20)",
            table_header_text: "rgba(204, 214, 234, 0.88)",
            scroller_border: "rgba(122, 136, 166, 0.20)",
            scroller_bg: "rgba(17, 21, 30, 0.44)",
            row_border: "rgba(122, 136, 166, 0.22)",
            row_bg: "rgba(25, 31, 43, 0.76)",
            row_hover_bg: "rgba(33, 41, 56, 0.86)",
            pill_from: "rgba(104, 128, 176, 0.95)",
            pill_to: "rgba(133, 161, 210, 0.95)",
            pill_secondary_from: "rgba(120, 168, 180, 0.92)",
            pill_secondary_to: "rgba(146, 196, 208, 0.92)",
            pill_secondary_fg: "#0e1b1f",
        },
    }
}

fn themed_css(theme: ThemeMode) -> String {
    let palette = palette_for_theme(theme);
    let mut css = r#"
        @define-color accent_bg_color #fe6f2d;
        @define-color accent_color #fe783e;
        @define-color accent_fg_color #ffffff;
        :root {
            --accent-bg-color: #fe6f2d;
            --accent-color: #fe783e;
            --accent-fg-color: #ffffff;
        }
        /* Layout and colours follow the Quickshell settings window (Settings.qml). */
        window, .aurora-toolbar {
            font-family: sans-serif;
            background-color: $PAGE_BG$;
            background-image: none;
            color: $TEXT$;
        }
        .sidebar-root {
            background-color: $SIDEBAR_FROM$;
            background-image: none;
            border: none;
            border-radius: 0;
        }
        .sidebar-brand {
            padding: 40px 20px 30px 20px;
        }
        .sidebar-brand-title {
            font-size: 20px;
            font-weight: 700;
            color: $TEXT$;
        }
        .aurora-nav {
            background: transparent;
            border: none;
            padding: 0 10px 30px 10px;
        }
        .aurora-nav row {
            margin: 0 0 8px 0;
            padding: 0;
            border-radius: 6px;
            min-height: 45px;
            color: $NAV_TEXT$;
            background-color: transparent;
            background-image: none;
            box-shadow: none;
            outline: none;
        }
        .aurora-nav row:hover {
            background-color: $NAV_HOVER$;
        }
        .aurora-nav row:selected,
        .aurora-nav row:selected:hover {
            background-color: $NAV_SELECTED_FROM$;
            background-image: none;
            color: $NAV_TEXT$;
            box-shadow: none;
        }
        .nav-row {
            padding: 0 10px 0 4px;
        }
        .nav-indicator {
            border-radius: 2px;
            background-color: transparent;
        }
        .aurora-nav row:selected .nav-indicator {
            background-color: #fe6f2d;
        }
        .nav-label {
            font-size: 14px;
            font-weight: 400;
        }
        .page-root {
            background-color: transparent;
            border-radius: 0;
            padding: 18px;
        }
        .page-title {
            font-size: 24px;
            font-weight: 700;
            color: $TEXT$;
            padding-bottom: 14px;
            border-bottom: 1px solid $DIVIDER$;
        }
        .title-1 {
            font-size: 24px;
            font-weight: 700;
            color: $TEXT$;
        }
        .title-2, .title-3, .title-4 {
            color: $TEXT$;
        }
        flowbox, flowboxchild, flowboxchild:hover, flowboxchild:selected, list.package-list {
            background-color: transparent;
            background-image: none;
            box-shadow: none;
        }
        .page-controls {
            padding: 4px 0;
        }
        button {
            border-radius: 10px;
            min-height: 34px;
            padding: 0 14px;
            font-size: 13px;
            background-color: transparent;
            background-image: none;
            border: 1px solid $BUTTON_BORDER$;
            color: $NAV_TEXT$;
            box-shadow: none;
        }
        button:hover {
            background-color: $NAV_HOVER$;
        }
        button.suggested-action {
            background-color: #fe6f2d;
            border-color: #fe6f2d;
            color: #ffffff;
        }
        button.suggested-action:hover {
            background-color: shade(#fe6f2d, 1.08);
        }
        button.flat, .aurora-nav button {
            border-color: transparent;
        }
        .queue-button {
            font-weight: 600;
        }
        entry, searchbar entry, .search-entry, dropdown > button, spinbutton {
            border-radius: 6px;
            min-height: 34px;
            background-color: $CARD_FROM$;
            border: 1px solid $CARD_BORDER$;
            box-shadow: none;
        }
        .card {
            background-color: $CARD_FROM$;
            background-image: none;
            border-radius: 10px;
            border: 1px solid $CARD_BORDER$;
            box-shadow: none;
            padding: 16px;
        }
        .skeleton-block {
            background-color: alpha(currentColor, 0.09);
            border-radius: 6px;
            animation: skeleton-pulse 1.2s ease-in-out infinite;
        }
        @keyframes skeleton-pulse {
            0% { opacity: 1; }
            50% { opacity: 0.45; }
            100% { opacity: 1; }
        }
        .package-card {
            min-height: 96px;
            padding: 14px 16px;
        }
        .package-card:hover {
            background-color: $ROW_HOVER_BG$;
        }
        .package-card .selection-check,
        .package-row-inner .selection-check { opacity: 0; transition: opacity 120ms ease-out; }
        .package-card:hover .selection-check,
        .package-card.selection-mode .selection-check,
        .package-row-inner:hover .selection-check,
        .package-row-inner.selection-mode .selection-check { opacity: 1; }
        .package-card.selected-card,
        .package-row-inner.selected-card { border-color: @accent_bg_color; background-color: alpha(@accent_bg_color, 0.10); }
        .selection-count { font-weight: 700; margin: 0 6px; }
        .selection-bar {
            background: $CARD_FROM$;
            border: 1px solid $CARD_BORDER$;
            border-radius: 12px;
            padding: 8px 12px;
            box-shadow: 0 6px 20px alpha(black, 0.25);
        }
        .table-header {
            padding: 6px 12px;
            border-radius: 6px;
            background-color: transparent;
            border: none;
            border-bottom: 1px solid $DIVIDER$;
        }
        .table-header-label {
            color: $DIM$;
            font-weight: 600;
            font-size: 12px;
        }
        .table-subtext {
            font-size: 12px;
            color: $DIM$;
        }
        .content-scroller {
            border: none;
            border-radius: 0;
            background-color: transparent;
        }
        .package-row,
        .update-row {
            border-radius: 10px;
            margin: 4px 0;
            border: 1px solid $ROW_BORDER$;
            background-color: $ROW_BG$;
        }
        .package-row:hover,
        .update-row:hover {
            background-color: $ROW_HOVER_BG$;
        }
        .package-row-inner,
        .update-row-inner {
            padding: 8px 12px;
        }
        .pill {
            background-color: alpha(#fe6f2d, 0.18);
            background-image: none;
            color: #fe6f2d;
            border-radius: 9px;
            padding: 1px 8px;
            font-weight: 700;
            font-size: 10px;
        }
        .pill-secondary {
            background-color: $PILL_SECONDARY_FROM$;
            background-image: none;
            color: $PILL_SECONDARY_FG$;
            border-radius: 9px;
            padding: 1px 8px;
            font-weight: 700;
            font-size: 10px;
        }
        .log-drawer-root {
            background-color: $SIDEBAR_FROM$;
            border-top: 1px solid $DIVIDER$;
        }
        .log-drawer-header {
            background-color: $SIDEBAR_FROM$;
            padding: 6px 4px;
        }
        .log-drawer-scroller,
        .log-drawer-scroller > viewport,
        .log-drawer-scroller textview,
        .log-drawer-scroller textview text {
            background-color: $CARD_FROM$;
            color: $TEXT$;
            font-family: monospace;
        }
        .transaction-progress-panel {
            background-color: $SIDEBAR_FROM$;
            color: $TEXT$;
        }
        .transaction-progress-status {
            font-size: 13px;
            font-weight: 600;
            margin-left: 8px;
        }
        .transaction-progress-value {
            color: @accent_color;
            font-size: 14px;
            font-weight: 800;
        }
        progressbar.transaction-progress > trough {
            min-height: 4px;
            border-radius: 0;
            background-color: $DIVIDER$;
        }
        progressbar.transaction-progress > trough > progress {
            min-height: 4px;
            border-radius: 0;
            background-color: @accent_bg_color;
        }
        .log-resize-handle {
            min-height: 6px;
            padding: 0;
            margin: 0;
            background-color: $DIVIDER$;
        }
        .dim-label {
            color: $DIM$;
        }
        separator {
            background-color: $DIVIDER$;
        }
        .brand-logo {
            margin-right: 2px;
        }
        .banner {
            border-radius: 12px;
            padding: 24px;
        }
        .banner-title {
            font-size: 28px;
            font-weight: 800;
            color: #ffffff;
        }
        .banner-summary {
            font-size: 14px;
            color: rgba(255, 255, 255, 0.85);
        }
        .banner-steam { background-image: linear-gradient(135deg, #0b1f3a, #1d4475); }
        .banner-gimp { background-image: linear-gradient(135deg, #3a2414, #7a4a24); }
        .banner-obs { background-image: linear-gradient(135deg, #17162b, #39306f); }
        .banner-office { background-image: linear-gradient(135deg, #0f3a2c, #1a7352); }
        .banner-localsend { background-image: linear-gradient(135deg, #0c3640, #137a86); }
        button.banner-arrow {
            border-radius: 999px;
            min-width: 40px;
            min-height: 40px;
            padding: 0;
            border: none;
            background-color: rgba(0, 0, 0, 0.35);
            color: #ffffff;
        }
        button.banner-arrow:hover {
            background-color: rgba(0, 0, 0, 0.55);
        }
        button.category-tile {
            min-height: 72px;
            border-radius: 10px;
            border: none;
            color: #ffffff;
        }
        .category-label {
            font-size: 17px;
            font-weight: 800;
        }
        button.cat-create { background-image: linear-gradient(135deg, #7b4dbb, #4a5fd6); }
        button.cat-work { background-image: linear-gradient(135deg, #b8661a, #e0a13a); }
        button.cat-games { background-image: linear-gradient(135deg, #d4508f, #6a4ad8); }
        button.cat-social { background-image: linear-gradient(135deg, #d63c6e, #ea7a52); }
        button.cat-media { background-image: linear-gradient(135deg, #168a5f, #2bb57f); }
        button.cat-develop { background-image: linear-gradient(135deg, #34373f, #50545f); }
        button.category-tile:hover { opacity: 0.9; }
        .letter-icon {
            background-color: alpha(#fe6f2d, 0.18);
            color: #fe6f2d;
            border-radius: 12px;
            font-size: 26px;
            font-weight: 800;
        }
        .letter-icon-0 { background-color: alpha(#fe6f2d, 0.18); color: #fe6f2d; }
        .letter-icon-1 { background-color: alpha(#3b82f6, 0.18); color: #3b82f6; }
        .letter-icon-2 { background-color: alpha(#10b981, 0.18); color: #10b981; }
        .letter-icon-3 { background-color: alpha(#a855f7, 0.18); color: #a855f7; }
        .letter-icon-4 { background-color: alpha(#ec4899, 0.18); color: #ec4899; }
        .letter-icon-5 { background-color: alpha(#eab308, 0.18); color: #eab308; }
        .letter-icon-6 { background-color: alpha(#06b6d4, 0.18); color: #06b6d4; }
        .letter-icon-7 { background-color: alpha(#ef4444, 0.18); color: #ef4444; }
    "#.to_string();

    let replacements = [
        ("$TOOLBAR_FROM$", palette.toolbar_from),
        ("$TOOLBAR_TO$", palette.toolbar_to),
        ("$HEADER_BG$", palette.header_bg),
        ("$HEADER_BORDER$", palette.header_border),
        ("$SIDEBAR_FROM$", palette.sidebar_from),
        ("$SIDEBAR_TO$", palette.sidebar_to),
        ("$SIDEBAR_BORDER$", palette.sidebar_border),
        ("$NAV_SELECTED_FROM$", palette.nav_selected_from),
        ("$NAV_SELECTED_TO$", palette.nav_selected_to),
        ("$NAV_SELECTED_SHADOW$", palette.nav_selected_shadow),
        ("$CARD_FROM$", palette.card_from),
        ("$CARD_TO$", palette.card_to),
        ("$CARD_BORDER$", palette.card_border),
        ("$PAGE_BG$", palette.page_bg),
        ("$TABLE_HEADER_BG$", palette.table_header_bg),
        ("$TABLE_HEADER_BORDER$", palette.table_header_border),
        ("$TABLE_HEADER_TEXT$", palette.table_header_text),
        ("$SCROLLER_BORDER$", palette.scroller_border),
        ("$SCROLLER_BG$", palette.scroller_bg),
        ("$ROW_BORDER$", palette.row_border),
        ("$ROW_BG$", palette.row_bg),
        ("$ROW_HOVER_BG$", palette.row_hover_bg),
        ("$PILL_FROM$", palette.pill_from),
        ("$PILL_TO$", palette.pill_to),
        ("$PILL_SECONDARY_FROM$", palette.pill_secondary_from),
        ("$PILL_SECONDARY_TO$", palette.pill_secondary_to),
        ("$PILL_SECONDARY_FG$", palette.pill_secondary_fg),
    ];
    for (from, to) in replacements {
        css = css.replace(from, to);
    }
    let light = match theme {
        ThemeMode::Light => true,
        ThemeMode::System => !adw::StyleManager::default().is_dark(),
        _ => false,
    };
    // Text, divider and hover colours from Settings.qml (dark / light).
    let (text, nav_text, dim, divider, nav_hover, button_border) = if light {
        ("#1a1a1a", "#555555", "#666666", "#d0d0d0", "#dedede", "#cccccc")
    } else {
        ("#ffffff", "#aaaaaa", "#888888", "#3a3a3a", "#1e1e1e", "#555555")
    };
    for (from, to) in [
        ("$TEXT$", text),
        ("$NAV_TEXT$", nav_text),
        ("$DIM$", dim),
        ("$DIVIDER$", divider),
        ("$NAV_HOVER$", nav_hover),
        ("$BUTTON_BORDER$", button_border),
    ] {
        css = css.replace(from, to);
    }
    if matches!(theme, ThemeMode::System | ThemeMode::Light | ThemeMode::Dark) {
        // The WinDoesNot palettes use the desktop accent from the shared settings.
        let accent = crate::desktop::accent();
        let (r, g, b) = crate::desktop::accent_rgb(&accent);
        let foreground = crate::desktop::accent_foreground(&accent);
        css = css
            .replace("#fe6f2d", &accent)
            .replace("#fe783e", &accent)
            .replace("rgba(254, 111, 45,", &format!("rgba({r}, {g}, {b},"))
            .replace("@define-color accent_fg_color #ffffff;", &format!("@define-color accent_fg_color {foreground};"))
            .replace("--accent-fg-color: #ffffff;", &format!("--accent-fg-color: {foreground};"))
            .replace("color: #f5f9ff;", &format!("color: {foreground};"));
        // Runs after the accent swap above, so match the substituted colour.
        css = css.replace(
            &format!("border-color: {accent};\n            color: #ffffff;"),
            &format!("border-color: {accent};\n            color: {foreground};"),
        );
    }
    css
}

fn setup_css(theme: ThemeMode) {
    let Some(display) = gdk::Display::default() else {
        return;
    };

    AURORA_CSS_PROVIDER.with(|slot| {
        let mut slot = slot.borrow_mut();
        let provider = slot.get_or_insert_with(|| {
            let provider = gtk::CssProvider::new();
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
            provider
        });
        provider.load_from_data(&themed_css(theme));
    });
    let light = match theme {
        ThemeMode::Light => true,
        ThemeMode::System => !adw::StyleManager::default().is_dark(),
        _ => false,
    };
    update_brand_logo(!light);
}

fn build_nav_row(icon_name: &str, title: &str) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    content.add_css_class("nav-row");

    // Accent bar of the active entry, as in the Quickshell settings.
    let indicator = gtk::Box::new(gtk::Orientation::Vertical, 0);
    indicator.add_css_class("nav-indicator");
    indicator.set_size_request(3, 22);
    indicator.set_valign(gtk::Align::Center);
    content.append(&indicator);

    let icon = gtk::Image::from_icon_name(icon_name);
    icon.set_pixel_size(20);

    let label = gtk::Label::new(Some(title));
    label.add_css_class("nav-label");
    label.set_xalign(0.0);
    label.set_hexpand(true);

    content.append(&icon);
    content.append(&label);
    row.set_child(Some(&content));
    row
}

thread_local! {
    static CURRENT_THEME: std::cell::Cell<ThemeMode> = std::cell::Cell::new(ThemeMode::System);
    static BRAND_LOGO: RefCell<Option<gtk::Picture>> = RefCell::new(None);
}

/// Light wordmark on dark surfaces, dark wordmark on light ones.
fn update_brand_logo(dark: bool) {
    let bytes: &'static [u8] = if dark {
        include_bytes!("../../assets/brand/windoesnot-logo-hell.png")
    } else {
        include_bytes!("../../assets/brand/windoesnot-logo-dunkel.png")
    };
    let Ok(texture) = gdk::Texture::from_bytes(&glib::Bytes::from_static(bytes)) else {
        return;
    };
    BRAND_LOGO.with(|slot| {
        if let Some(picture) = slot.borrow().as_ref() {
            picture.set_paintable(Some(&texture));
        }
    });
}

/// Re-applies the active theme, e.g. after the desktop accent or light/dark mode changed.
pub(crate) fn reapply_theme() {
    apply_theme(CURRENT_THEME.with(|current| current.get()));
}

pub(crate) fn apply_theme(theme: ThemeMode) {
    CURRENT_THEME.with(|current| current.set(theme));
    let manager = adw::StyleManager::default();
    match theme {
        // "System" follows the WinDoesNot desktop setting, else the global colour scheme.
        ThemeMode::System => manager.set_color_scheme(match crate::desktop::read_prefs().dark {
            Some(true) => adw::ColorScheme::ForceDark,
            Some(false) => adw::ColorScheme::ForceLight,
            None => adw::ColorScheme::Default,
        }),
        ThemeMode::Light => manager.set_color_scheme(adw::ColorScheme::ForceLight),
        ThemeMode::Dark
        | ThemeMode::Ocean
        | ThemeMode::Emerald
        | ThemeMode::Sunset
        | ThemeMode::Graphite => manager.set_color_scheme(adw::ColorScheme::ForceDark),
    }
    setup_css(theme);
}

#[cfg(test)]
mod tests {
    use super::{is_component_abi_conflict, is_pacman_dependency_failure, is_package_progress_line, unsatisfied_dependency};

    #[test]
    fn extracts_unsatisfied_dependency_and_progress() {
        assert_eq!(unsatisfied_dependency(":: unable to satisfy dependency 'firefox>=160.0.1' required by firefox-i18n-de").as_deref(), Some("firefox>=160.0.1 (firefox-i18n-de)"));
        assert_eq!(unsatisfied_dependency(":: Unerfüllbare Abhängigkeit »libffi=3.8.1«, benötigt von lib32-libffi").as_deref(), Some("libffi=3.8.1 (lib32-libffi)"));
        assert!(is_package_progress_line("(12/120) upgrading mesa"));
        assert!(!is_package_progress_line("(12/120) checking keys in keyring"));
        assert!(!is_package_progress_line("error: failed to prepare transaction"));
    }

    #[test]
    fn detects_unresolvable_pacman_stderr() {
        let stderr = "warning: cannot resolve \"libffi=3.8.1\" (a dependency of \"lib32-libffi\")\nerror: failed to prepare transaction (could not satisfy dependencies)\n:: unable to satisfy dependency 'libffi=3.8.1' required by lib32-libffi";
        assert!(stderr.lines().any(is_pacman_dependency_failure));
        assert!(is_pacman_dependency_failure("Fehler: Vorgang konnte nicht vorbereitet werden (Kann Abhängigkeiten nicht erfüllen)"));
        assert!(!is_pacman_dependency_failure("error: failed to commit transaction (conflicting files)"));
    }

    #[test]
    fn detects_pinned_component_conflicts_only() {
        assert!(is_component_abi_conflict(
            ":: installing hyprland (0.56.2-5) breaks dependency 'hyprland=0.56.2-4' required by windoesnot-plugins"
        ));
        assert!(!is_component_abi_conflict(
            ":: installing foo (2-1) breaks dependency 'foo=1-1' required by bar"
        ));
        assert!(!is_component_abi_conflict("error: failed to prepare transaction (could not satisfy dependencies)"));
    }
}

/// The sidebar's pages by number (0 Home, 1 Search, 2 Installed, 3 Updates,
/// 4 Settings, 5 Windows apps); Windows apps sits right under Search when
/// Windows mode is installed, so its row moves the later ones down by one.
fn nav_visual(logical: i32) -> i32 {
    if !windows::mode_installed() { return logical; }
    match logical { 5 => 2, 2..=4 => logical + 1, other => other }
}

fn nav_logical(visual: i32) -> i32 {
    if !windows::mode_installed() { return visual; }
    match visual { 2 => 5, 3..=5 => visual - 1, other => other }
}
