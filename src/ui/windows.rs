//! Windows mode apps use the same list and page styling as installed packages.
use std::process::Command;
use gtk::prelude::*;
use libadwaita as adw;
use adw::prelude::*;
use crate::i18n::t;

fn call(args: &[&str]) -> Option<serde_json::Value> {
    let output = Command::new("windoesnot-winmode").args(args).output().ok()?;
    serde_json::from_slice(&output.stdout).ok()
}

/// Windows mode is set up and knows apps: its app list (written by the
/// Windows mode agent) is there and not empty. A file check, so opening the
/// Store never waits for Windows mode.
pub fn mode_ready() -> bool {
    let base = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share")));
    base.map(|b| b.join("windoesnot/winmode/apps.json"))
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|v| v.as_object().is_some_and(|o| !o.is_empty()))
}

#[derive(Clone)]
pub struct WindowsPage {
    pub root: gtk::Box,
    list: gtk::ListBox,
}

impl WindowsPage {
    pub fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
        root.add_css_class("page-root");
        root.set_margin_top(12);
        root.set_margin_bottom(12);
        root.set_margin_start(12);
        root.set_margin_end(12);
        let title = gtk::Label::new(Some(t("Windows apps")));
        title.add_css_class("title-2");
        title.add_css_class("page-title");
        title.set_xalign(0.0);
        root.append(&title);

        let install = gtk::Button::with_label(t("Install a Windows program"));
        install.set_halign(gtk::Align::Start);
        root.append(&install);
        install.connect_clicked(move |_| {
            let chooser = gtk::FileChooserNative::new(Some(t("Install a Windows program")),
                None::<&gtk::Window>, gtk::FileChooserAction::Open, Some(t("Open")), Some(t("Cancel")));
            let filter = gtk::FileFilter::new();
            filter.add_pattern("*.exe");
            filter.add_pattern("*.msi");
            chooser.add_filter(&filter);
            chooser.connect_response(move |chooser, response| {
                if response == gtk::ResponseType::Accept {
                    if let Some(path) = chooser.file().and_then(|f| f.path()) {
                        std::thread::spawn(move || {
                            let _ = Command::new("windoesnot-winmode").arg("open-file").arg(path).status();
                        });
                    }
                }
                chooser.destroy();
            });
            chooser.show();
        });

        let list = gtk::ListBox::new();
        list.add_css_class("package-list");
        list.set_selection_mode(gtk::SelectionMode::None);
        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("content-scroller");
        scroller.set_vexpand(true);
        scroller.set_child(Some(&list));
        root.append(&scroller);
        Self { root, list }
    }

    pub fn refresh(&self) {
        while let Some(row) = self.list.first_child() { self.list.remove(&row); }
        let mut apps = call(&["apps"]).and_then(|v| v["apps"].as_array().cloned()).unwrap_or_default();
        if apps.is_empty() {
            self.list.append(&gtk::Label::new(Some(t("No Windows apps found"))));
        }
        // The apps in Start first, by name; the hidden ones (Edge and the
        // Microsoft Store by default) after them.
        apps.sort_by_key(|a| (!a["visible"].as_bool().unwrap_or(true), a["name"].as_str().unwrap_or("").to_lowercase()));
        let buttons = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        for app in apps {
            let Some(id) = app["id"].as_str().map(str::to_owned) else { continue };
            let name = app["name"].as_str().unwrap_or(&id).to_owned();
            let visible = app["visible"].as_bool().unwrap_or(true);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.add_css_class("package-row");
            let icon = gtk::Image::from_icon_name(&format!("windows.{id}"));
            icon.set_pixel_size(32);
            row.append(&icon);
            let label = gtk::Label::new(Some(&name));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            row.append(&label);
            let open = gtk::Button::with_label(t("Open"));
            let open_id = id.clone();
            open.connect_clicked(move |_| { let _ = Command::new("windoesnot-winmode").args(["launch", &open_id]).spawn(); });
            row.append(&open);
            let toggle = gtk::Button::with_label(t(if visible { "Hide from Start" } else { "Show in Start" }));
            let toggle_id = id.clone();
            toggle.connect_clicked(move |button| {
                let next = if button.label().as_deref() == Some(t("Hide from Start")) { "off" } else { "on" };
                if call(&["app-visible", &toggle_id, next]).is_some_and(|v| v["ok"] == true) {
                    button.set_label(t(if next == "on" { "Hide from Start" } else { "Show in Start" }));
                }
            });
            buttons.add_widget(&toggle);
            row.append(&toggle);
            let remove = gtk::Button::with_label(t("Uninstall"));
            remove.add_css_class("destructive-action");
            let remove_id = id.clone();
            let remove_name = name.clone();
            let page = self.clone();
            // Windows removes a Store app at once, so it is asked first; a
            // program with its own uninstaller opens that in Windows.
            remove.connect_clicked(move |button| {
                let parent = button.root().and_downcast::<gtk::Window>();
                let dialog = adw::MessageDialog::new(parent.as_ref(), Some(&crate::i18n::tf("Uninstall {}?", &[&remove_name])),
                    Some(t("It is removed from Windows. Its files and settings in Windows may go with it.")));
                dialog.add_response("cancel", t("Cancel"));
                dialog.add_response("remove", t("Uninstall"));
                dialog.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
                dialog.set_default_response(Some("cancel"));
                dialog.set_close_response("cancel");
                let id = remove_id.clone();
                let page = page.clone();
                dialog.connect_response(None, move |_, response| {
                    if response != "remove" { return; }
                    let id = id.clone();
                    let page = page.clone();
                    // Windows can take a while; the list follows when it is done.
                    let (tx, rx) = std::sync::mpsc::channel();
                    std::thread::spawn(move || { let _ = tx.send(call(&["uninstall-app", &id])); });
                    gtk::glib::timeout_add_local(std::time::Duration::from_millis(300), move || {
                        match rx.try_recv() {
                            Ok(_) => { page.refresh(); gtk::glib::ControlFlow::Break }
                            Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
                            Err(_) => gtk::glib::ControlFlow::Break,
                        }
                    });
                });
                dialog.present();
            });
            row.append(&remove);
            self.list.append(&row);
        }
    }
}
