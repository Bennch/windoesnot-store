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

/// Windows mode is installed (its command is on PATH): the page is shown
/// then, before setup too, so it can lead to setting Windows mode up.
pub fn mode_installed() -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("windoesnot-winmode").is_file()))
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
    install: gtk::Button,
    catalog: gtk::Box,
}

/// The catalog Windows mode ships: programs that exist for Windows only,
/// installed without a click (Office through the Deployment Tool, the rest
/// through winget). Read from the file, so the page never wakes Windows.
fn catalog_rows() -> Vec<serde_json::Value> {
    let mut rows = catalog_rows_from().unwrap_or_default();
    let webapp = serde_json::json!({"id":"edgepresso","name":"Edgepresso","publisher":"Edgepresso",
        "description_de":"Trading-Strategien testen, Trades dokumentieren und mit MT5 live handeln",
        "description_en":"Backtest trading strategies, keep a trade journal and trade live with MT5",
        "source":"webapp","url":"https://edgepresso.trade/","licence":"account","category":"finance"});
    let position = rows.iter().position(|row| row["id"] == "metatrader-5").map_or(rows.len(), |i| i + 1);
    rows.insert(position, webapp);
    rows
}

/// A Windows mode data file: the installed package's, else the source tree
/// a user installation links to (~/.local/share/windoesnot/winmode/data).
fn data_file(name: &str) -> Option<std::path::PathBuf> {
    let user = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share")))
        .map(|b| b.join("windoesnot/winmode/data").join(name));
    std::iter::once(Some(std::path::PathBuf::from("/usr/share/windoesnot/winmode").join(name))).chain(std::iter::once(user))
        .flatten().find(|p| p.exists())
}

fn catalog_rows_from() -> Option<Vec<serde_json::Value>> {
    let file = std::env::var_os("WINDOESNOT_CATALOG").map(std::path::PathBuf::from)
        .or_else(|| data_file("catalog.json"))?;
    std::fs::read(file).ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|v| v.as_array().cloned())
}

fn german() -> bool {
    crate::desktop::language() == crate::desktop::Language::De
}

/// The licence a catalog app needs, as a short label.
fn licence_label(licence: &str) -> &'static str {
    match licence {
        "free" => t("Free"),
        "own" => t("Your own licence"),
        _ => t("Account needed"),
    }
}

/// The program's real icon: from the icon theme, else the file shipped
/// with the catalog. None when there is neither; such an entry is not shown
/// (Benni: real icons, never placeholders).
fn catalog_icon(row: &serde_json::Value) -> Option<gtk::Widget> {
    if row["id"] == "edgepresso" {
        let bytes = gtk::glib::Bytes::from_static(include_bytes!("../../assets/edgepresso.png"));
        let texture = gtk::gdk::Texture::from_bytes(&bytes).ok()?;
        let image = gtk::Image::from_paintable(Some(&texture));
        image.set_pixel_size(56);
        return Some(image.upcast());
    }
    let name = row["icon"].as_str().unwrap_or("");
    if !name.is_empty() {
        if let Some(display) = gtk::gdk::Display::default() {
            if gtk::IconTheme::for_display(&display).has_icon(name) {
                let image = gtk::Image::from_icon_name(name);
                image.set_pixel_size(56);
                return Some(image.upcast());
            }
        }
    }
    let id = row["id"].as_str()?;
    let dir = std::env::var_os("WINDOESNOT_CATALOG_ICONS").map(std::path::PathBuf::from)
        .or_else(|| data_file("catalog-icons"))?;
    ["svg", "png"].iter().map(|ext| dir.join(format!("{id}.{ext}"))).find(|p| p.is_file()).map(|path| {
        let image = gtk::Image::from_file(path);
        image.set_pixel_size(56);
        image.upcast()
    })
}

/// Catalog entries that can be shown: with a real icon.
pub fn shown_catalog() -> Vec<serde_json::Value> {
    catalog_rows().into_iter().filter(|row| catalog_icon(row).is_some()).collect()
}

/// Catalog entries matching a search: name, publisher or description.
pub fn catalog_matches(query: &str) -> Vec<serde_json::Value> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_owned).collect();
    if words.is_empty() || !mode_installed() { return Vec::new(); }
    shown_catalog().into_iter().filter(|row| {
        let hay = ["id", "name", "publisher", "description_de", "description_en"].iter()
            .map(|k| row[*k].as_str().unwrap_or("").to_lowercase()).collect::<Vec<_>>().join(" ");
        words.iter().all(|w| hay.contains(w))
    }).collect()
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
        let install_button = install.clone();
        install.connect_clicked(move |_| {
            let chooser = gtk::FileChooserNative::new(Some(t("Install a Windows program")),
                None::<&gtk::Window>, gtk::FileChooserAction::Open, Some(t("Open")), Some(t("Cancel")));
            let filter = gtk::FileFilter::new();
            for pattern in ["*.exe", "*.msi", "*.msix", "*.appx", "*.msixbundle", "*.appxbundle"] { filter.add_pattern(pattern); }
            chooser.add_filter(&filter);
            chooser.connect_response(move |chooser, response| {
                if response == gtk::ResponseType::Accept {
                    if let Some(path) = chooser.file().and_then(|f| f.path()) {
                        // The Windows program dialog: it knows the kind of
                        // installer and installs without clicking where it can.
                        let _ = Command::new("windoesnot-windows-program").arg(path).spawn();
                    }
                }
                chooser.destroy();
            });
            chooser.show();
        });

        let list = gtk::ListBox::new();
        list.add_css_class("package-list");
        list.set_selection_mode(gtk::SelectionMode::None);
        // One scrolling page: the catalog first, then what is installed.
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        let catalog = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.append(&catalog);
        let installed_title = gtk::Label::new(Some(t("Installed in Windows mode")));
        installed_title.add_css_class("title-4");
        installed_title.set_xalign(0.0);
        installed_title.set_margin_top(12);
        content.append(&installed_title);
        content.append(&list);
        let scroller = gtk::ScrolledWindow::new();
        scroller.add_css_class("content-scroller");
        scroller.set_vexpand(true);
        scroller.set_child(Some(&content));
        root.append(&scroller);
        let installed_title_weak = installed_title.downgrade();
        let page = Self { root, list, install: install_button, catalog };
        page.install.connect_notify_local(Some("visible"), move |button, _| {
            if let Some(title) = installed_title_weak.upgrade() { title.set_visible(button.is_visible()); }
        });
        page
    }

    pub fn refresh(&self) {
        while let Some(row) = self.list.first_child() { self.list.remove(&row); }
        while let Some(child) = self.catalog.first_child() { self.catalog.remove(&child); }
        let ready = mode_ready();
        self.install.set_visible(ready);
        if !ready {
            // What Windows mode would bring, greyed out below the way to set it up.
            self.catalog.append(&not_set_up());
            self.build_catalog(false);
            return;
        }
        self.build_catalog(true);
        self.fill_list();
    }

    /// The installed Windows programs, below the catalog.
    fn fill_list(&self) {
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

impl WindowsPage {
    fn build_catalog(&self, ready: bool) {
        let rows = shown_catalog();
        if rows.is_empty() { return; }
        let shown = gtk::Box::new(gtk::Orientation::Vertical, 12);
        self.catalog.append(&shown);
        let catalog = shown;
        let title = gtk::Label::new(Some(t("For Windows")));
        title.add_css_class("title-4");
        title.set_xalign(0.0);
        let intro = gtk::Label::new(Some(t("Programs that exist for Windows only. Windows mode installs them without a single click.")));
        intro.add_css_class("dim-label");
        intro.set_xalign(0.0);
        intro.set_wrap(true);
        catalog.append(&title);
        catalog.append(&intro);
        let mut buttons: Vec<(String, gtk::Button)> = Vec::new();
        for (heading, office) in [(t("Microsoft Office"), true), (t("More programs"), false)] {
            let group: Vec<&serde_json::Value> = rows.iter().filter(|r| (r["category"] == "office") == office).collect();
            if group.is_empty() { continue; }
            let label = gtk::Label::new(Some(heading));
            label.add_css_class("heading");
            label.set_xalign(0.0);
            label.set_hexpand(true);
            let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            header.set_margin_top(6);
            header.append(&label);
            catalog.append(&header);
            let grid = crate::ui::widgets::card::tile_grid();
            let mut tiles: Vec<(String, gtk::Box)> = Vec::new();
            for row in group {
                let page = self.clone();
                let (tile, button) = catalog_tile(row, false, move || page.refresh_installed_list());
                if !ready && row["source"] != "webapp" { tile.set_sensitive(false); }
                if row["source"] == "webapp" && webapp_installed() { show_installed(&button); }
                if let Some(id) = row["id"].as_str() { buttons.push((id.to_owned(), button)); }
                grid.insert(&tile, -1);
                tiles.push((row["version"].as_str().unwrap_or("").to_owned(), tile));
            }
            // Office comes in several versions: one at a time, the newest
            // first (365 is a subscription, listed with every version).
            let mut versions: Vec<String> = tiles.iter().map(|(v, _)| v.clone())
                .filter(|v| !v.is_empty() && v != "365").collect();
            versions.sort_by(|a, b| b.cmp(a));
            versions.dedup();
            if versions.len() > 1 {
                let labels: Vec<String> = versions.iter().map(|v| format!("Office {v}")).collect();
                let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                let picker = gtk::DropDown::from_strings(&refs);
                picker.set_valign(gtk::Align::Center);
                picker.set_tooltip_text(Some(t("Office version")));
                header.append(&picker);
                let show = move |chosen: &str| {
                    for (version, tile) in &tiles {
                        let visible = version.is_empty() || version == "365" || version == chosen;
                        if let Some(child) = tile.parent() { child.set_visible(visible); }
                    }
                };
                show(&versions[0]);
                picker.connect_selected_notify(move |d| {
                    if let Some(v) = versions.get(d.selected() as usize) { show(v); }
                });
            }
            catalog.append(&grid);
        }
        // Which ones are installed: only asked when Windows runs anyway, as
        // asking wakes it.
        if !ready { return; }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let running = call(&["status"]).is_some_and(|v| v["state"] == "running");
            let _ = tx.send(if running { call(&["catalog"]) } else { None });
        });
        gtk::glib::timeout_add_local(std::time::Duration::from_millis(300), move || match rx.try_recv() {
            Ok(Some(answer)) => {
                if answer["status_available"] == true {
                    let installed: Vec<String> = answer["apps"].as_array().into_iter().flatten()
                        .filter(|a| a["installed"] == true)
                        .filter_map(|a| a["id"].as_str().map(str::to_owned)).collect();
                    for (id, button) in &buttons {
                        if installed.contains(id) { show_installed(button); }
                    }
                }
                gtk::glib::ControlFlow::Break
            }
            Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => gtk::glib::ControlFlow::Break,
            Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
        });
    }

    /// The installed list only, so the catalog keeps its state.
    fn refresh_installed_list(&self) {
        self.fill_list();
    }
}

/// A catalog tile: real icon, name, what it is for, publisher and licence;
/// `hint` adds "Windows program" (in search, among Linux apps).
pub fn catalog_tile<F: Fn() + Clone + 'static>(row: &serde_json::Value, hint: bool, on_installed: F) -> (gtk::Box, gtk::Button) {
    let id = row["id"].as_str().unwrap_or("").to_owned();
    let is_webapp = row["source"] == "webapp";
    let name = row["name"].as_str().unwrap_or(&id).to_owned();
    let tile = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    tile.add_css_class("card");
    tile.add_css_class("package-card");
    tile.set_hexpand(true);
    let icon = catalog_icon(row).unwrap_or_else(|| gtk::Image::new().upcast());
    icon.set_valign(gtk::Align::Center);
    tile.append(&icon);
    let text = gtk::Box::new(gtk::Orientation::Vertical, 4);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);
    let title = gtk::Label::new(Some(&name));
    title.add_css_class("title-4");
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_width_chars(1);
    title.set_max_width_chars(18);
    title.set_tooltip_text(Some(&name));
    let description = row[if german() { "description_de" } else { "description_en" }].as_str().unwrap_or("");
    let summary = gtk::Label::new(Some(description));
    summary.add_css_class("dim-label");
    summary.set_xalign(0.0);
    summary.set_wrap(true);
    summary.set_lines(2);
    summary.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    summary.set_ellipsize(gtk::pango::EllipsizeMode::End);
    summary.set_width_chars(1);
    summary.set_max_width_chars(22);
    let meta = gtk::Label::new(Some(&format!("{} · {}", row["publisher"].as_str().unwrap_or(""), licence_label(row["licence"].as_str().unwrap_or("")))));
    meta.add_css_class("caption");
    meta.add_css_class("dim-label");
    meta.set_xalign(0.0);
    text.append(&title);
    text.append(&summary);
    text.append(&meta);
    if hint || is_webapp {
        let badge = gtk::Label::new(Some(if is_webapp { t("Web app") } else { t("Windows program · runs in Windows mode") }));
        badge.add_css_class("pill");
        badge.set_halign(gtk::Align::Start);
        text.append(&badge);
    }
    tile.append(&text);
    // Where it comes from, when there is a choice (Office: the Deployment
    // Tool or Microsoft's installation image), as packages offer Flatpak or
    // the repositories.
    let sources: Vec<String> = row["sources"].as_array().into_iter().flatten()
        .filter_map(|v| v.as_str().map(str::to_owned)).collect();
    let picker = (sources.len() > 1).then(|| {
        let labels: Vec<&str> = sources.iter().map(|s| source_label(s)).collect();
        let dropdown = gtk::DropDown::from_strings(&labels);
        dropdown.set_valign(gtk::Align::Center);
        dropdown.set_tooltip_text(Some(t("Where it is installed from")));
        dropdown
    });
    let button = gtk::Button::with_label(t("Install"));
    button.add_css_class("suggested-action");
    button.set_valign(gtk::Align::Center);
    let picker_for_click = picker.clone();
    button.connect_clicked(move |button| {
        let source = picker_for_click.as_ref().and_then(|d| sources.get(d.selected() as usize).cloned());
        if let Some(d) = &picker_for_click { d.set_sensitive(false); }
        // Office downloads for several minutes: the button shows it is
        // busy and the page follows when Windows mode answers.
        button.set_sensitive(false);
        let spinner = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let spin = gtk::Spinner::new();
        spin.start();
        spinner.append(&spin);
        spinner.append(&gtk::Label::new(Some(t("Installing …"))));
        button.set_child(Some(&spinner));
        let (tx, rx) = std::sync::mpsc::channel();
        let id = id.clone();
        std::thread::spawn(move || {
            let mut command = if is_webapp { Command::new("windoesnot-webapp") } else { Command::new("windoesnot-winmode") };
            if is_webapp {
                command.args(["--create", "--name", "Edgepresso", "https://edgepresso.trade/"]);
            } else {
                command.args(["install-catalog", &id]);
                if let Some(source) = &source { command.args(["--source", source]); }
            }
            let output = command.output().ok();
            let last = if is_webapp {
                output.map(|o| serde_json::json!({"ok":o.status.success()}))
            } else {
                // It prints a start and a result object; the last one counts.
                output.and_then(|o| String::from_utf8(o.stdout).ok())
                    .and_then(|text| text.lines().rev().find_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()))
            };
            let _ = tx.send(last);
        });
        let button = button.clone();
        let picker = picker_for_click.clone();
        let on_installed = on_installed.clone();
        gtk::glib::timeout_add_local(std::time::Duration::from_millis(500), move || match rx.try_recv() {
            Ok(answer) => {
                if answer.as_ref().is_some_and(|a| a["ok"] == true) {
                    show_installed(&button);
                    on_installed();
                } else {
                    button.set_label(t("Try again"));
                    button.set_sensitive(true);
                    if let Some(d) = &picker { d.set_sensitive(true); }
                    let reason = answer.as_ref().and_then(|a| a["error"].as_str()).unwrap_or("");
                    button.set_tooltip_text(Some(if reason.is_empty() { t("The installation didn't finish.") } else { reason }));
                }
                gtk::glib::ControlFlow::Break
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
            Err(_) => gtk::glib::ControlFlow::Break,
        });
    });
    if let Some(picker) = &picker {
        // Small, under the text, so the name keeps its width.
        picker.add_css_class("flat");
        picker.add_css_class("caption");
        picker.set_halign(gtk::Align::Start);
        text.append(picker);
    }
    tile.append(&button);
    (tile, button)
}

fn webapp_installed() -> bool {
    std::env::var_os("HOME").is_some_and(|home| std::path::PathBuf::from(home)
        .join(".local/share/applications/windoesnot-webapp-my-edgepresso.desktop").is_file())
}


fn source_label(source: &str) -> &'static str {
    match source {
        "odt" => t("Deployment Tool"),
        "img" => t("Installation image"),
        "winget" => t("winget"),
        _ => t("Other source"),
    }
}

fn show_installed(button: &gtk::Button) {
    // The source choice next to it no longer matters.
    if let Some(picker) = button.prev_sibling().and_then(|text| text.last_child()).and_downcast::<gtk::DropDown>() { picker.set_visible(false); }
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    content.append(&gtk::Image::from_icon_name("object-select-symbolic"));
    content.append(&gtk::Label::new(Some(t("Installed"))));
    button.set_child(Some(&content));
    button.remove_css_class("suggested-action");
    button.set_sensitive(false);
}

/// Before setup: what the page is for, and the way to Settings, Windows mode.
fn not_set_up() -> gtk::Box {
    let box_ = gtk::Box::new(gtk::Orientation::Vertical, 12);
    box_.set_margin_top(24);
    box_.set_margin_bottom(24);
    box_.set_margin_start(12);
    box_.set_margin_end(12);
    let title = gtk::Label::new(Some(t("Windows mode is not set up yet")));
    title.add_css_class("title-4");
    title.set_xalign(0.0);
    let text = gtk::Label::new(Some(t("Once it is set up, its Windows programs appear here: open them, show them in Start or hide them, uninstall them, or install a new one.")));
    text.set_wrap(true);
    text.set_xalign(0.0);
    text.add_css_class("dim-label");
    let setup = gtk::Button::with_label(t("Set up Windows mode"));
    setup.add_css_class("suggested-action");
    setup.set_halign(gtk::Align::Start);
    setup.connect_clicked(|_| {
        let _ = Command::new("qs").args(["ipc", "call", "windoesnot-welcome", "settings", "winmode"]).spawn();
    });
    box_.append(&title);
    box_.append(&text);
    box_.append(&setup);
    box_
}
