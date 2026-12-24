//! Windows mode apps use the same list and page styling as installed packages.
use std::process::Command;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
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
    search: gtk::SearchEntry,
    results: gtk::Box,
}

/// Written weekly by windoesnot-winget-refresh (root timer) from Microsoft's source.
const REFRESHED_INDEX: &str = "/var/lib/windoesnot/winmode/winget-index.json";

fn index_path() -> Option<PathBuf> {
    std::env::var_os("WINDOESNOT_WINGET_INDEX").map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(REFRESHED_INDEX)).filter(|p| p.is_file()))
        .or_else(|| data_file("winget-index.json"))
}

fn load_index(path: &Path) -> Vec<serde_json::Value> {
    std::fs::read(path).ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<serde_json::Value>>(&bytes).ok())
        .unwrap_or_default()
}

fn index_rows() -> &'static [serde_json::Value] {
    static INDEX: OnceLock<Vec<serde_json::Value>> = OnceLock::new();
    INDEX.get_or_init(|| index_path().map_or_else(Vec::new, |path| load_index(&path)))
}

#[derive(Clone)]
struct Match { row: serde_json::Value, curated: bool }

fn search_rows(curated: &[serde_json::Value], index: &[serde_json::Value], query: &str) -> Vec<Match> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_owned).collect();
    if words.is_empty() { return Vec::new(); }
    let matches = |row: &serde_json::Value| {
        let hay = ["id", "wingetId", "name", "publisher", "description_de", "description_en", "tags"]
            .iter().map(|key| row[*key].to_string().to_lowercase()).collect::<Vec<_>>().join(" ");
        words.iter().all(|word| hay.contains(word))
    };
    // Best first: the name equals the search, starts with it, holds every word, the id holds it; then the rest.
    let phrase = words.join(" ");
    let icons = std::env::var_os("WINDOESNOT_WINGET_ICONS").map(PathBuf::from).or_else(|| data_file("winget-icons"));
    let has_icon = |row: &serde_json::Value| icons.as_ref().is_some_and(|dir|
        dir.join(format!("{}.png", row["id"].as_str().unwrap_or(""))).is_file());
    let rank = |row: &serde_json::Value| -> (u8, bool, usize) {
        let name = row["name"].as_str().unwrap_or("").to_lowercase();
        let id = row["id"].as_str().or(row["wingetId"].as_str()).unwrap_or("").to_lowercase();
        let score = if name == phrase { 0 }
            else if name.starts_with(&phrase) { 1 }
            else if words.iter().all(|w| name.contains(w.as_str())) { 2 }
            else if words.iter().all(|w| id.contains(w.as_str())) { 3 }
            else { 4 };
        // Equal names: packages with an icon first (the known, checked ones), then the shorter name.
        (score, !has_icon(row), name.len())
    };
    let mut result: Vec<Match> = curated.iter().filter(|row| matches(row))
        .map(|row| Match { row: row.clone(), curated: true }).collect();
    result.sort_by_key(|m| rank(&m.row));
    let curated_ids: std::collections::HashSet<&str> = curated.iter().filter_map(|row| row["wingetId"].as_str()).collect();
    let mut found: Vec<Match> = index.iter().filter(|row| matches(row) && !curated_ids.contains(row["id"].as_str().unwrap_or("")))
        .map(|row| Match { row: row.clone(), curated: false }).collect();
    found.sort_by_key(|m| rank(&m.row));
    result.extend(found);
    result
}

fn manifest_cache(id: &str) -> Option<PathBuf> {
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+')) { return None; }
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("windoesnot-store/winget").join(format!("{id}.yaml")))
}

/// Icons the Store fetched itself from a package's winget manifest (only
/// cdn.winget.microsoft.com/icons), for packages without a shipped icon.
fn icon_cache(id: &str) -> Option<PathBuf> {
    let file = manifest_cache(id)?;
    Some(file.parent()?.parent()?.join("winget-icons").join(format!("{id}.png")))
}

fn fetch_icon(id: &str, manifest: &serde_json::Value) -> Option<PathBuf> {
    let path = icon_cache(id)?;
    if path.is_file() { return Some(path); }
    let url = manifest["Icons"].as_array()?.iter()
        .filter_map(|icon| icon["IconUrl"].as_str())
        .find(|url| url.starts_with("https://cdn.winget.microsoft.com/icons/"))?;
    let response = ureq::get(url).timeout(Duration::from_secs(8)).call().ok()?;
    let mut bytes = Vec::new();
    use std::io::Read;
    response.into_reader().take(1_000_001).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.len() > 1_000_000 { return None; }
    // Only keep what GTK can actually draw, stored as PNG: manifests also link .ico files, which
    // gtk::Image::from_file does not load.
    let texture = gtk::gdk::Texture::from_bytes(&gtk::glib::Bytes::from(&bytes)).ok()?;
    std::fs::create_dir_all(path.parent()?).ok()?;
    std::fs::write(&path, texture.save_to_png_bytes()).ok()?;
    Some(path)
}

fn parse_manifest(text: &str) -> Option<serde_json::Value> {
    let yaml: serde_yaml::Value = serde_yaml::from_str(text).ok()?;
    let json = serde_json::to_value(yaml).ok()?;
    if !json.is_object() { return None; }
    Some(json)
}

fn load_manifest(row: &serde_json::Value) -> Option<serde_json::Value> {
    let id = row["id"].as_str()?;
    let cache = manifest_cache(id)?;
    if let Ok(text) = std::fs::read_to_string(&cache) {
        if let Some(data) = parse_manifest(&text) {
            if data["PackageIdentifier"] == id && data["PackageVersion"] == row["version"] { return Some(data); }
        }
    }
    let path = row["manifest"].as_str()?;
    if !path.split('/').all(|segment| !segment.is_empty() && segment != ".." && segment.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))) { return None; }
    let url = format!("https://cdn.winget.microsoft.com/cache/{path}");
    let response = ureq::get(&url).timeout(Duration::from_secs(8)).call().ok()?;
    if response.header("Content-Length").and_then(|x| x.parse::<usize>().ok()).is_some_and(|n| n > 2_000_000) { return None; }
    let text = response.into_string().ok()?;
    if text.len() > 2_000_000 { return None; }
    let data = parse_manifest(&text)?;
    if data["PackageIdentifier"] != id || data["PackageVersion"] != row["version"] { return None; }
    if std::fs::create_dir_all(cache.parent()?).is_ok() { let _ = std::fs::write(cache, text); }
    Some(data)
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
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../winmode/data").join(name);
    std::iter::once(Some(std::path::PathBuf::from("/usr/share/windoesnot/winmode").join(name))).chain(std::iter::once(user))
        .chain(std::iter::once(Some(repo)))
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

/// Catalog entries carry `"tested": false` until we ran their install in Windows mode.
fn tested(row: &serde_json::Value) -> bool {
    row["tested"].as_bool() != Some(false)
}

fn trust_label(row: &serde_json::Value, curated: bool) -> &'static str {
    if !curated { t("From winget, untested") }
    else if tested(row) { t("Tested by us") }
    else { t("Recommended, not tested yet") }
}

fn windows_icon(row: &serde_json::Value, curated: bool, size: i32) -> Option<gtk::Widget> {
    if curated { return catalog_icon(row); }
    let id = row["id"].as_str()?;
    let dir = std::env::var_os("WINDOESNOT_WINGET_ICONS").map(PathBuf::from)
        .or_else(|| data_file("winget-icons"))?;
    let shipped = dir.join(format!("{id}.png"));
    let path = if shipped.is_file() { shipped } else { icon_cache(id).filter(|p| p.is_file())? };
    let image = gtk::Image::from_file(path);
    image.set_pixel_size(size);
    Some(image.upcast())
}

fn detail_row(group: &adw::PreferencesGroup, title: &str, value: &str) {
    if value.trim().is_empty() { return; }
    let row = adw::ActionRow::builder().title(title).subtitle(value).build();
    row.add_css_class("property");
    row.set_subtitle_selectable(true);
    group.add(&row);
}

fn manifest_text<'a>(data: &'a serde_json::Value, key: &str) -> &'a str {
    data[key].as_str().unwrap_or("")
}

fn add_link(group: &adw::PreferencesGroup, title: &str, url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) { return; }
    let row = adw::ActionRow::builder().title(title).subtitle(url).build();
    row.add_css_class("property");
    let link = gtk::LinkButton::with_label(url, t("Open"));
    link.set_valign(gtk::Align::Center);
    row.add_suffix(&link);
    group.add(&row);
}

fn show_windows_details(nav: &adw::NavigationView, row: serde_json::Value, curated: bool) {
    let name = row["name"].as_str().unwrap_or("").to_owned();
    let page = adw::NavigationPage::builder().title(&name).build();
    let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);
    let back = gtk::Button::from_icon_name("go-previous-symbolic");
    back.add_css_class("flat");
    back.set_halign(gtk::Align::Start);
    let nav_back = nav.clone();
    back.connect_clicked(move |_| { nav_back.pop(); });
    root.append(&back);
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let has_icon = if let Some(icon) = windows_icon(&row, curated, 96) { header.append(&icon); true } else { false };
    let heading = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let title = gtk::Label::new(Some(&name));
    title.add_css_class("title-1");
    title.set_xalign(0.0);
    heading.append(&title);
    let publisher = gtk::Label::new(Some(row["publisher"].as_str().unwrap_or("")));
    publisher.set_xalign(0.0);
    heading.append(&publisher);
    let badge = gtk::Label::new(Some(trust_label(&row, curated)));
    badge.add_css_class("pill");
    badge.set_halign(gtk::Align::Start);
    heading.append(&badge);
    header.append(&heading);
    root.append(&header);
    let note = gtk::Label::new(Some(t("Runs in Windows mode")));
    note.add_css_class("dim-label");
    note.set_xalign(0.0);
    root.append(&note);
    if !mode_ready() {
        root.append(&not_set_up());
    } else {
        let install = gtk::Button::with_label(t("Install"));
        install.add_css_class("suggested-action");
        install.set_halign(gtk::Align::Start);
        let command = if curated { "install-catalog" } else { "install-winget" };
        let id = row["id"].as_str().unwrap_or("").to_owned();
        let webapp = curated && row["source"] == "webapp";
        // Why it failed, under the button (the plain error stays in the tooltip).
        let failure = gtk::Label::new(None);
        failure.add_css_class("caption");
        failure.add_css_class("error");
        failure.set_xalign(0.0);
        failure.set_wrap(true);
        failure.set_visible(false);
        let failure_label = failure.clone();
        install.connect_clicked(move |button| {
            button.set_sensitive(false);
            button.set_label(t("Installing …"));
            failure_label.set_visible(false);
            let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
            let id = id.clone();
            std::thread::spawn(move || {
                let output = if webapp {
                    Command::new("windoesnot-webapp").args(["--create", "--name", "Edgepresso", "https://edgepresso.trade/"]).output().ok()
                } else { Command::new("windoesnot-winmode").args([command, &id]).output().ok() };
                let reply = output.as_ref().and_then(|o| std::str::from_utf8(&o.stdout).ok())
                    .and_then(|s| s.lines().rev().find_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()));
                let ran = output.as_ref().is_some_and(|o| o.status.success());
                let result = if ran && (webapp || reply.as_ref().is_some_and(|v| v["ok"] == true)) { Ok(()) } else {
                    let stderr = output.as_ref().map(|o| String::from_utf8_lossy(&o.stderr).trim().to_owned()).unwrap_or_default();
                    Err(reply.as_ref().and_then(|v| v["error"].as_str().or(v["message"].as_str())).map(str::to_owned)
                        .unwrap_or(if stderr.is_empty() { "no answer from Windows mode".to_owned() } else { stderr }))
                };
                let _ = tx.send(result);
            });
            let button = button.clone();
            let failure_label = failure_label.clone();
            gtk::glib::timeout_add_local(Duration::from_millis(300), move || match rx.try_recv() {
                Ok(Ok(())) => { button.set_label(t("Installed")); gtk::glib::ControlFlow::Break }
                Ok(Err(error)) => {
                    let reason = if error.contains("AccessDenied") || error.contains("Not allowed") { t("Windows mode isn't allowed for this account.") }
                        else if error.contains("unknown_winget_app") { t("This program isn't in the winget list any more.") }
                        else if error.contains("host_unavailable") || error.contains("not_setup") { t("Windows mode isn't ready. Start it in Settings > Windows mode.") }
                        else { t("Windows couldn't install the program.") };
                    failure_label.set_text(reason);
                    failure_label.set_tooltip_text(Some(&error));
                    failure_label.set_visible(true);
                    button.set_label(t("Try again")); button.set_sensitive(true); gtk::glib::ControlFlow::Break
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
                Err(_) => gtk::glib::ControlFlow::Break,
            });
        });
        root.append(&install);
        root.append(&failure);
    }
    let info = adw::PreferencesGroup::new();
    info.set_title(t("Information"));
    detail_row(&info, t("Version"), row["version"].as_str().unwrap_or(""));
    detail_row(&info, t("Developer"), row["publisher"].as_str().unwrap_or(""));
    if curated { detail_row(&info, t("License"), licence_label(row["licence"].as_str().unwrap_or(""))); }
    let tags = row["tags"].as_array().map(|tags| tags.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    detail_row(&info, t("Categories"), &tags);
    root.append(&info);
    let short = gtk::Label::new(Some(if curated { row[if german() { "description_de" } else { "description_en" }].as_str().unwrap_or("") } else { "" }));
    short.set_xalign(0.0);
    short.set_wrap(true);
    root.append(&short);
    let description = gtk::Label::new(None);
    description.set_xalign(0.0);
    description.set_wrap(true);
    description.set_selectable(true);
    root.append(&description);
    let links = adw::PreferencesGroup::new();
    links.set_title(t("Links"));
    if curated { add_link(&links, t("Website"), row["url"].as_str().unwrap_or("")); }
    root.append(&links);
    // Capped in width like the Linux details, so long texts stay readable.
    let clamp = adw::Clamp::new();
    clamp.set_maximum_size(960);
    clamp.set_child(Some(&root));
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_vexpand(true);
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&clamp));
    page.set_child(Some(&scroller));
    nav.push(&page);
    let index_row = if curated {
        let winget_id = row["wingetId"].as_str().unwrap_or("");
        index_rows().iter().find(|r| r["id"] == winget_id).cloned()
    } else { Some(row) };
    if let Some(index_row) = index_row {
        let (tx, rx) = std::sync::mpsc::channel();
        let want_icon = !has_icon;
        std::thread::spawn(move || {
            let manifest = load_manifest(&index_row);
            // No shipped icon: fetch the one the manifest names, cached for search results too.
            let icon = manifest.as_ref().filter(|_| want_icon)
                .and_then(|m| fetch_icon(index_row["id"].as_str().unwrap_or(""), m));
            let _ = tx.send(manifest.map(|m| (m, icon)));
        });
        let header_for_icon = header.clone();
        gtk::glib::timeout_add_local(Duration::from_millis(200), move || match rx.try_recv() {
            Ok(Some((manifest, icon))) => {
                if let Some(path) = icon {
                    let image = gtk::Image::from_file(path);
                    image.set_pixel_size(96);
                    header_for_icon.prepend(&image);
                }
                let short_text = manifest_text(&manifest, "ShortDescription");
                if !short_text.is_empty() { short.set_text(short_text); }
                description.set_text(manifest_text(&manifest, "Description"));
                detail_row(&info, t("License"), manifest_text(&manifest, "License"));
                detail_row(&info, t("Installer type"), manifest_text(&manifest, "InstallerType"));
                add_link(&links, t("Website"), manifest_text(&manifest, "PackageUrl"));
                add_link(&links, t("Publisher website"), manifest_text(&manifest, "PublisherUrl"));
                add_link(&links, t("Release notes"), manifest_text(&manifest, "ReleaseNotesUrl"));
                add_link(&links, t("License"), manifest_text(&manifest, "LicenseUrl"));
                gtk::glib::ControlFlow::Break
            }
            Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => gtk::glib::ControlFlow::Break,
            Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
        });
    }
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

        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some(t("Search Windows programs")));
        root.append(&search);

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
        let results = gtk::Box::new(gtk::Orientation::Vertical, 4);
        content.append(&results);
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
        let page = Self { root, list, install: install_button, catalog, search, results };
        let page_for_search = page.clone();
        page.search.connect_search_changed(move |_| page_for_search.show_search());
        page.install.connect_notify_local(Some("visible"), move |button, _| {
            if let Some(title) = installed_title_weak.upgrade() { title.set_visible(button.is_visible()); }
        });
        page
    }

    pub fn refresh(&self) {
        while let Some(row) = self.list.first_child() { self.list.remove(&row); }
        while let Some(child) = self.catalog.first_child() { self.catalog.remove(&child); }
        let ready = mode_ready();
        self.show_search();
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

    fn show_search(&self) {
        while let Some(child) = self.results.first_child() { self.results.remove(&child); }
        let query = self.search.text();
        if query.trim().is_empty() {
            self.catalog.set_visible(true);
            return;
        }
        self.catalog.set_visible(false);
        let matches = search_rows(&shown_catalog(), index_rows(), &query);
        if matches.is_empty() {
            self.results.append(&gtk::Label::new(Some(t("No Windows apps found"))));
            return;
        }
        let count = matches.len();
        for item in matches.into_iter().take(60) {
            // Same build as the Linux rows: padding, a 32 px icon (a stand-in when winget has none),
            // the name in bold, publisher and source below; the whole row opens the details.
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.add_css_class("package-row");
            row.add_css_class("package-row-inner");
            row.set_margin_top(3);
            row.set_margin_bottom(3);
            let icon = windows_icon(&item.row, item.curated, 32).unwrap_or_else(|| {
                let fallback = gtk::Image::from_icon_name("application-x-executable");
                fallback.set_pixel_size(32);
                fallback.upcast()
            });
            icon.set_size_request(32, 32);
            icon.set_valign(gtk::Align::Center);
            row.append(&icon);
            let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
            text.set_hexpand(true);
            text.set_valign(gtk::Align::Center);
            let name = gtk::Label::new(Some(item.row["name"].as_str().unwrap_or("")));
            name.add_css_class("heading");
            name.set_xalign(0.0);
            name.set_ellipsize(gtk::pango::EllipsizeMode::End);
            text.append(&name);
            let publisher = item.row["publisher"].as_str().unwrap_or("");
            let source = trust_label(&item.row, item.curated);
            let sub = if publisher.is_empty() { source.to_string() } else { format!("{publisher} · {source}") };
            let badge = gtk::Label::new(Some(&sub));
            badge.add_css_class("caption");
            badge.add_css_class("dim-label");
            badge.set_xalign(0.0);
            badge.set_ellipsize(gtk::pango::EllipsizeMode::End);
            text.append(&badge);
            row.append(&text);
            if item.curated && tested(&item.row) {
                let pill = gtk::Label::new(Some(t("Tested by us")));
                pill.add_css_class("pill");
                pill.set_valign(gtk::Align::Center);
                row.append(&pill);
            }
            let data = item.row.clone();
            let curated = item.curated;
            let open = move |widget: &gtk::Widget| {
                if let Some(nav) = widget.ancestor(adw::NavigationView::static_type()).and_downcast::<adw::NavigationView>() {
                    show_windows_details(&nav, data.clone(), curated);
                }
            };
            let chevron = gtk::Image::from_icon_name("go-next-symbolic");
            chevron.add_css_class("dim-label");
            chevron.set_valign(gtk::Align::Center);
            row.append(&chevron);
            let click = gtk::GestureClick::new();
            click.connect_released(move |gesture, _, _, _| {
                open(&gesture.widget());
            });
            row.add_controller(click);
            row.set_cursor_from_name(Some("pointer"));
            self.results.append(&row);
        }
        if count > 60 {
            let more = gtk::Label::new(Some(&crate::i18n::tf("Showing {} of {}. Refine the search.", &[&60, &count])));
            more.add_css_class("dim-label");
            self.results.append(&more);
        }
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
                if !ready && row["source"] != "webapp" { button.set_sensitive(false); }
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
        let badge = gtk::Label::new(Some(if is_webapp { t("Web app") } else { trust_label(row, true) }));
        badge.add_css_class("pill");
        badge.set_halign(gtk::Align::Start);
        text.append(&badge);
    }
    tile.append(&text);
    // Like the Linux cards: a click anywhere on the tile opens the details,
    // except on its own controls (install button, source choice).
    let detail_row = row.clone();
    let click = gtk::GestureClick::new();
    let tile_weak = tile.downgrade();
    click.connect_released(move |_, _, x, y| {
        let Some(tile) = tile_weak.upgrade() else { return };
        let tile_widget = tile.clone().upcast::<gtk::Widget>();
        let on_control = std::iter::successors(tile.pick(x, y, gtk::PickFlags::DEFAULT), |w| w.parent())
            .take_while(|w| *w != tile_widget)
            .any(|w| w.is::<gtk::Button>() || w.is::<gtk::DropDown>() || w.is::<gtk::CheckButton>());
        if on_control { return; }
        if let Some(nav) = tile.ancestor(adw::NavigationView::static_type()).and_downcast::<adw::NavigationView>() {
            show_windows_details(&nav, detail_row.clone(), true);
        }
    });
    tile.add_controller(click);
    tile.set_cursor_from_name(Some("pointer"));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_index_and_handles_invalid_file() {
        let path = std::env::temp_dir().join(format!("winget-index-test-{}.json", std::process::id()));
        std::fs::write(&path, r#"[{"id":"Example.App","name":"Example"}]"#).unwrap();
        assert_eq!(load_index(&path)[0]["id"], "Example.App");
        std::fs::write(&path, "invalid").unwrap();
        assert!(load_index(&path).is_empty());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn curated_first_and_no_duplicate_winget_id() {
        let curated = vec![serde_json::json!({"id":"example","wingetId":"Example.App","name":"Example"})];
        let index = vec![serde_json::json!({"id":"Other.App","name":"Example Other"}),
                         serde_json::json!({"id":"Example.App","name":"Example"})];
        let found = search_rows(&curated, &index, "example");
        assert_eq!(found.len(), 2);
        assert!(found[0].curated);
        assert_eq!(found[1].row["id"], "Other.App");
    }

    #[test]
    fn parses_merged_manifest_fixture() {
        let data = parse_manifest(include_str!("../../tests/fixtures/winget-merged.yaml")).unwrap();
        assert_eq!(data["PackageIdentifier"], "Example.App");
        assert_eq!(data["ShortDescription"], "An example program");
        assert_eq!(data["InstallerType"], "msix");
        assert_eq!(data["Installers"][0]["Architecture"], "x64");
    }
}
