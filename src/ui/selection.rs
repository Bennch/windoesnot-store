use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;

use crate::core::models::{PackageSource, PackageSummary};
use crate::i18n::{t, tf};
use crate::ui::QueueController;

type Key = (PackageSource, String);

#[derive(Clone, Default)]
pub struct Selection {
    chosen: Rc<RefCell<HashMap<Key, PackageSummary>>>,
    listeners: Rc<RefCell<Vec<Rc<dyn Fn() -> bool>>>>,
}

impl Selection {
    pub fn new() -> Self { Self::default() }

    fn notify(&self) {
        self.listeners.borrow_mut().retain(|listener| listener());
    }

    pub fn clear(&self) {
        self.chosen.borrow_mut().clear();
        self.notify();
    }

    pub fn attach(&self, tile: &gtk::Box, button: &gtk::Button, pkg: PackageSummary) {
        let key = (pkg.source, pkg.name.clone());
        let check = gtk::CheckButton::new();
        check.add_css_class("selection-check");
        check.set_valign(gtk::Align::Center);
        check.set_tooltip_text(Some(t("Select app")));
        tile.prepend(&check);
        let syncing = Rc::new(Cell::new(false));

        let chosen = self.chosen.clone();
        let tile_weak = tile.downgrade();
        let check_weak = check.downgrade();
        let key_for_update = key.clone();
        let syncing_for_update = syncing.clone();
        self.listeners.borrow_mut().push(Rc::new(move || {
            let (Some(tile), Some(check)) = (tile_weak.upgrade(), check_weak.upgrade()) else { return false };
            let active = chosen.borrow().contains_key(&key_for_update);
            if check.is_active() != active {
                syncing_for_update.set(true);
                check.set_active(active);
                syncing_for_update.set(false);
            }
            if active { tile.add_css_class("selected-card"); } else { tile.remove_css_class("selected-card"); }
            if chosen.borrow().is_empty() { tile.remove_css_class("selection-mode"); }
            else { tile.add_css_class("selection-mode"); }
            true
        }));

        let selection = self.clone();
        let button = button.clone();
        check.connect_toggled(move |check| {
            if syncing.get() { return; }
            let mut chosen = selection.chosen.borrow_mut();
            if check.is_active() {
                let mut selected_pkg = pkg.clone();
                selected_pkg.installed = pkg.installed || !button.is_sensitive();
                if selected_pkg.installed {
                    selected_pkg.source = pkg.installed_via.unwrap_or(pkg.source);
                }
                chosen.insert(key.clone(), selected_pkg);
            } else { chosen.remove(&key); }
            drop(chosen);
            selection.notify();
        });

        let check_for_ctrl = check.clone();
        let gesture = gtk::GestureClick::new();
        gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
        gesture.connect_pressed(move |gesture, _, _, _| {
            if gesture.current_event_state().contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                check_for_ctrl.set_active(!check_for_ctrl.is_active());
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        tile.add_controller(gesture);
        self.notify();
    }

    pub fn bar(&self, queue: QueueController) -> gtk::Box {
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        bar.add_css_class("selection-bar");
        bar.set_halign(gtk::Align::Center);
        bar.set_valign(gtk::Align::End);
        bar.set_margin_bottom(20);
        let count = gtk::Label::new(None);
        count.add_css_class("selection-count");
        let install = gtk::Button::with_label(t("Install selected"));
        install.add_css_class("suggested-action");
        let remove = gtk::Button::with_label(t("Remove selected"));
        remove.add_css_class("destructive-action");
        let clear = gtk::Button::with_label(t("Clear selection"));
        bar.append(&count);
        bar.append(&install);
        bar.append(&remove);
        bar.append(&clear);
        let selection = self.clone();
        let install_queue = queue.clone();
        install.connect_clicked(move |_| {
            let apps = selection.chosen.borrow().values().filter(|pkg| !pkg.installed).cloned().collect();
            install_queue.add_selected(apps, false);
            selection.clear();
        });
        let selection = self.clone();
        let queue = queue.clone();
        remove.connect_clicked(move |_| {
            let apps = selection.chosen.borrow().values().filter(|pkg| pkg.installed).cloned().collect();
            queue.add_selected(apps, true);
            selection.clear();
        });
        let selection = self.clone();
        clear.connect_clicked(move |_| selection.clear());
        let chosen = self.chosen.clone();
        let bar_weak = bar.downgrade();
        self.listeners.borrow_mut().push(Rc::new(move || {
            let Some(bar) = bar_weak.upgrade() else { return false };
            let apps = chosen.borrow();
            bar.set_visible(!apps.is_empty());
            count.set_text(&tf("{} selected", &[&apps.len()]));
            install.set_sensitive(apps.values().any(|pkg| !pkg.installed));
            remove.set_sensitive(apps.values().any(|pkg| pkg.installed));
            true
        }));
        self.notify();
        bar
    }
}
