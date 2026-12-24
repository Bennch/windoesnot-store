use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use libadwaita as adw;
use adw::prelude::*;
use glib::ControlFlow;
use gtk::prelude::*;

use crate::core::installation::InstalledApps;
use crate::core::pending::{self, PendingApp};
use crate::core::models::{PackageSource, PackageSummary};
use crate::i18n::{t, tf};
use crate::ui::home_data::{self, Category, HomeApp};
use crate::ui::widgets::app_icon::app_icon;
use crate::ui::widgets::card;
use crate::ui::{AppContext, UiHandles};

fn selection_summary(name: &str, summary: &str, source: PackageSource, origin: Option<&str>, button: &gtk::Button) -> PackageSummary {
    PackageSummary {
        name: name.to_string(), summary: summary.to_string(), version: String::new(),
        source, installed: !button.is_sensitive(), origin: origin.map(str::to_string), installed_via: None,
    }
}

/// Home page in the style of Bazaar/GNOME Software: banner carousel, category
/// tiles and curated picks.
#[derive(Clone)]
pub struct HomePage {
    pub root: gtk::Box,
    pub open_search_btn: gtk::Button,
    pub open_updates_btn: gtk::Button,
    pub open_installed_btn: gtk::Button,
    summary_label: gtk::Label,
    /// Apps picked in the installer that still wait for the user (repository / AUR).
    pending: adw::Banner,
    waiting: Rc<RefCell<Vec<PendingApp>>>,
    carousel: adw::Carousel,
    categories: gtk::Grid,
    /// Big search field; Enter hands the text to the Search page.
    pub search: gtk::SearchEntry,
    browse: gtk::Box,
    quick: gtk::Box,
    quick_status: gtk::Label,
    quick_results: gtk::FlowBox,
    full_search: gtk::Button,
    /// WinDoesNot's own programs, shown when the WinDoesNot repository is configured.
    own_title: gtk::Label,
    own: gtk::FlowBox,
    popular_title: gtk::Label,
    popular: gtk::FlowBox,
    trending_title: gtk::Label,
    trending: gtk::FlowBox,
    /// Popular native apps of Arch users (pkgstats) that have a catalogue entry.
    native_title: gtk::Label,
    native: gtk::FlowBox,
    /// Endless list below: Flathub popular pages 2, 3, ... loaded when the page is scrolled to the end.
    discover_title: gtk::Label,
    discover: gtk::FlowBox,
    discover_status: gtk::Label,
    discover_page: Rc<Cell<u32>>,
    discover_busy: Rc<Cell<bool>>,
    shown_ids: Rc<RefCell<HashSet<String>>>,
    scroller: gtk::ScrolledWindow,
    /// Install buttons of Flathub-only tiles, by application id.
    flatpak_buttons: Rc<RefCell<Vec<(String, gtk::Button)>>>,
    /// Install buttons by app, so installed apps can be marked.
    buttons: Rc<RefCell<Vec<(&'static HomeApp, gtk::Button)>>>,
    installed: Rc<RefCell<Option<InstalledApps>>>,
}

/// The source an app is installed from: its package (repo/AUR) or a Flatpak.
fn installed_via(installed: &InstalledApps, app: &HomeApp) -> Option<PackageSource> {
    installed.find(app.package, Some(app.flathub)).first().map(|installation| installation.source)
}

impl HomePage {
    pub fn new() -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.set_hexpand(true);
        root.set_vexpand(true);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 24);
        content.add_css_class("page-root");
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);

        let title = gtk::Label::new(Some(t("Home")));
        title.add_css_class("title-1");
        title.add_css_class("page-title");
        title.set_xalign(0.0);
        // Title and search stay put; only what is below them scrolls, so the
        // search field never slides under the floating Activity/Queue buttons.
        let top = gtk::Box::new(gtk::Orientation::Vertical, 24);
        top.add_css_class("page-root");
        top.set_margin_top(12);
        top.set_margin_bottom(12);
        top.set_margin_start(12);
        top.set_margin_end(12);
        top.append(&title);

        let pending = adw::Banner::new("");
        pending.set_button_label(Some(t("Add all to queue")));
        pending.set_revealed(false);
        top.append(&pending);

        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some(t("Search apps and packages")));
        search.add_css_class("home-search");
        search.set_hexpand(true);
        search.set_height_request(52);
        top.append(&search);

        // Carousel with previous/next arrows and page dots below.
        let carousel = adw::Carousel::new();
        carousel.set_hexpand(true);
        carousel.set_height_request(280);
        carousel.set_spacing(12);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&carousel));
        for (icon, align, step) in [("go-previous-symbolic", gtk::Align::Start, -1i32), ("go-next-symbolic", gtk::Align::End, 1)] {
            let arrow = gtk::Button::from_icon_name(icon);
            arrow.add_css_class("banner-arrow");
            arrow.set_halign(align);
            arrow.set_valign(gtk::Align::Center);
            arrow.set_margin_start(16);
            arrow.set_margin_end(16);
            let carousel = carousel.clone();
            arrow.connect_clicked(move |_| step_carousel(&carousel, step));
            overlay.add_overlay(&arrow);
        }
        let dots = adw::CarouselIndicatorDots::new();
        dots.set_carousel(Some(&carousel));
        let banner_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        banner_box.append(&overlay);
        banner_box.append(&dots);
        let browse = gtk::Box::new(gtk::Orientation::Vertical, 24);
        browse.append(&banner_box);

        let categories = gtk::Grid::new();
        categories.set_column_spacing(12);
        categories.set_row_spacing(12);
        categories.set_column_homogeneous(true);
        browse.append(&categories);

        let section = |text: &str| {
            let label = gtk::Label::new(Some(text));
            label.add_css_class("title-2");
            label.set_xalign(0.0);
            label.set_visible(false);
            label
        };
        // Sections start visible with skeleton tiles; the loaders swap in the real
        // apps (or hide a section that stays empty), so the page does not jump.
        let skeleton_section = |text: &str, count: usize| {
            let label = section(text);
            label.set_visible(true);
            let grid = card::tile_grid();
            card::show_skeletons(&grid, count);
            (label, grid)
        };
        let (own_title, own) = skeleton_section(t("WinDoesNot apps"), home_data::OWN_APPS.len().min(6));
        let (popular_title, popular) = skeleton_section(t("Popular"), 6);
        let (trending_title, trending) = skeleton_section(t("Trending"), 6);
        let (native_title, native) = skeleton_section(t("Popular with Arch users"), 6);
        let discover_title = section(t("Discover more"));
        let discover = card::tile_grid();
        discover.set_visible(false);
        let discover_status = gtk::Label::new(None);
        discover_status.add_css_class("dim-label");
        discover_status.set_margin_bottom(24);
        browse.append(&own_title);
        browse.append(&own);
        browse.append(&popular_title);
        browse.append(&popular);
        browse.append(&native_title);
        browse.append(&native);
        browse.append(&trending_title);
        browse.append(&trending);
        browse.append(&discover_title);
        browse.append(&discover);
        browse.append(&discover_status);

        // Quick search: results appear here while typing and replace the browse area.
        let quick = gtk::Box::new(gtk::Orientation::Vertical, 12);
        quick.set_visible(false);
        let quick_status = gtk::Label::new(None);
        quick_status.set_xalign(0.0);
        quick_status.add_css_class("dim-label");
        let quick_results = card::tile_grid();
        let full_search = gtk::Button::with_label(t("Search properly"));
        full_search.set_halign(gtk::Align::Start);
        full_search.add_css_class("suggested-action");
        quick.append(&quick_status);
        quick.append(&quick_results);
        quick.append(&full_search);
        content.append(&quick);
        content.append(&browse);

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_hexpand(true);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&content));
        root.append(&top);
        root.append(&scroller);

        // Kept for the window's navigation wiring; the sidebar covers these pages.
        let open_search_btn = gtk::Button::with_label(t("Browse Packages"));
        let open_updates_btn = gtk::Button::with_label(t("Open Updates"));
        let open_installed_btn = gtk::Button::with_label(t("View Installed"));
        let summary_label = gtk::Label::new(None);

        Self {
            root,
            open_search_btn,
            open_updates_btn,
            open_installed_btn,
            summary_label,
            pending,
            waiting: Rc::new(RefCell::new(Vec::new())),
            carousel,
            categories,
            search,
            browse,
            quick,
            quick_status,
            quick_results,
            full_search,
            own_title,
            own,
            popular_title,
            popular,
            trending_title,
            trending,
            native_title,
            native,
            discover_title,
            discover,
            discover_status,
            discover_page: Rc::new(Cell::new(1)),
            discover_busy: Rc::new(Cell::new(false)),
            shown_ids: Rc::new(RefCell::new(HashSet::new())),
            scroller,
            flatpak_buttons: Rc::new(RefCell::new(Vec::new())),
            buttons: Rc::new(RefCell::new(Vec::new())),
            installed: Rc::new(RefCell::new(None)),
        }
    }

    pub fn bind(&self, ctx: AppContext, handles: UiHandles) {
        for (package, css_class) in home_data::BANNERS {
            if let Some(app) = home_data::app(package) {
                self.carousel.append(&self.banner(app, css_class, &ctx, &handles));
            }
        }
        let carousel = self.carousel.clone();
        glib::timeout_add_seconds_local(7, move || {
            step_carousel(&carousel, 1);
            ControlFlow::Continue
        });

        for (index, category) in Category::ALL.into_iter().enumerate() {
            let tile = self.category_tile(category, &ctx, &handles);
            self.categories.attach(&tile, (index % 3) as i32, (index / 3) as i32, 1, 1);
        }

        self.load_own(&ctx, &handles);
        self.load_flathub(&ctx, &handles);
        self.bind_quick_search(&ctx, &handles);

        self.refresh_installed(ctx.clone());
        self.refresh_pending(ctx.clone(), handles.clone());
        let page = self.clone();
        let ctx_for_refresh = ctx.clone();
        let handles_for_refresh = handles.clone();
        handles.queue.connect_finished(move || {
            page.refresh_installed(ctx_for_refresh.clone());
            page.refresh_pending(ctx_for_refresh.clone(), handles_for_refresh.clone());
        });
        let (banner, queue, waiting) = (self.pending.clone(), handles.queue.clone(), self.waiting.clone());
        banner.connect_button_clicked(move |banner| {
            for app in waiting.borrow().iter() {
                for (name, source, origin) in &app.actions {
                    queue.add_install(name.clone(), *source, origin.clone());
                }
            }
            banner.set_revealed(false);
        });
        refresh_summary(self.summary_label.clone(), ctx);
    }

    /// Results while typing; "Search properly" opens the full Search page.
    fn bind_quick_search(&self, ctx: &AppContext, handles: &UiHandles) {
        let search = self.search.clone();
        self.full_search.connect_clicked(move |_| {
            search.emit_by_name::<()>("activate", &[]);
        });

        let page = self.clone();
        let (ctx, handles) = (ctx.clone(), handles.clone());
        let debounce: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
        let generation = Rc::new(std::cell::Cell::new(0u64));
        self.search.connect_search_changed(move |entry| {
            if let Some(id) = debounce.borrow_mut().take() {
                let _ = std::panic::catch_unwind(|| id.remove());
            }
            generation.set(generation.get() + 1);
            let query = entry.text().trim().to_string();
            let searching = !query.is_empty();
            page.browse.set_visible(!searching);
            page.quick.set_visible(searching);
            if !searching {
                clear_grid(&page.quick_results);
                return;
            }
            page.quick_status.set_text(&tf("Searching for \"{}\"...", &[&query]));
            let (page, ctx, handles) = (page.clone(), ctx.clone(), handles.clone());
            let (debounce_inner, generation) = (debounce.clone(), generation.clone());
            let request = generation.get();
            let id = glib::timeout_add_local(Duration::from_millis(300), move || {
                *debounce_inner.borrow_mut() = None;
                let (tx, rx) = mpsc::channel();
                let (ctx_thread, query_thread) = (ctx.clone(), query.clone());
                std::thread::spawn(move || {
                    let _ = tx.send(crate::ui::search_all(&ctx_thread, &query_thread));
                });
                let (page, ctx, handles, generation, query) = (page.clone(), ctx.clone(), handles.clone(), generation.clone(), query.clone());
                glib::timeout_add_local(Duration::from_millis(60), move || match rx.try_recv() {
                    Ok(results) => {
                        if generation.get() == request {
                            page.show_quick_results(&query, results, &ctx, &handles);
                        }
                        ControlFlow::Break
                    }
                    Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
                    Err(mpsc::TryRecvError::Disconnected) => ControlFlow::Break,
                });
                ControlFlow::Break
            });
            *debounce.borrow_mut() = Some(id);
        });
    }

    fn show_quick_results(&self, query: &str, results: Vec<PackageSummary>, ctx: &AppContext, handles: &UiHandles) {
        clear_grid(&self.quick_results);
        // Windows programs from the Windows mode catalog first, marked as such.
        let windows = crate::ui::windows::catalog_matches(query);
        for row in &windows {
            let (tile, _) = crate::ui::windows::catalog_tile(row, true, || {});
            self.quick_results.insert(&tile, -1);
        }
        if results.is_empty() && !windows.is_empty() {
            self.quick_status.set_text(&tf("Best {} of {} results", &[&windows.len(), &windows.len()]));
            return;
        }
        if results.is_empty() {
            self.quick_status.set_text(&tf("No results for \"{}\".", &[&query]));
            return;
        }
        let shown = results.len().min(8);
        self.quick_status.set_text(&tf("Best {} of {} results", &[&(shown + windows.len()), &(results.len() + windows.len())]));
        for pkg in results.into_iter().take(8) {
            let queue = handles.queue.clone();
            let (ctx_details, handles_details) = (ctx.clone(), handles.clone());
            let flathub_id = (pkg.source == PackageSource::Flatpak).then(|| pkg.name.clone());
            let (name, source, origin) = (pkg.name.clone(), pkg.source, pkg.origin.clone());
            let (pkg_details, id_details) = (pkg.clone(), flathub_id.clone());
            let badge = match pkg.source {
                PackageSource::Repo => "Pacman",
                PackageSource::Aur => "AUR",
                PackageSource::Flatpak => "Flatpak",
            };
            let (tile, button) = card::build_tile(
                &pkg.name,
                &pkg.name,
                flathub_id.as_deref(),
                &pkg.summary,
                Some(badge),
                move || queue.add_install(name.clone(), source, origin.clone()),
                move || crate::ui::details::show_details(&ctx_details, &handles_details, pkg_details.clone(), id_details.clone()),
            );
            if pkg.installed {
                card::mark_installed(&button, pkg.installed_via.or(Some(pkg.source)));
            }
            handles.selection.attach(&tile, &button, pkg);
            self.quick_results.insert(&tile, -1);
        }
    }

    /// Flathub's popular and trending apps, filled in once the network answers.
    /// Apps that the curated list offers from the repositories use that entry.
    /// Our own programs that the configured repositories actually offer (`pacman -Sl`, no refresh).
    fn load_own(&self, ctx: &AppContext, handles: &UiHandles) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(offered_packages(home_data::OWN_APPS));
        });
        let (page, ctx, handles) = (self.clone(), ctx.clone(), handles.clone());
        glib::timeout_add_local(Duration::from_millis(100), move || match rx.try_recv() {
            Ok(offered) => {
                card::clear_grid(&page.own);
                for app in home_data::OWN_APPS.iter().filter(|app| offered.contains(app.package)) {
                    page.own.insert(&page.app_tile(app, &ctx, &handles), -1);
                }
                let any = !offered.is_empty();
                page.own_title.set_visible(any);
                page.own.set_visible(any);
                ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => ControlFlow::Break,
        });
    }

    fn load_flathub(&self, ctx: &AppContext, handles: &UiHandles) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send((fetch_flathub("popular", 1, 24), fetch_flathub("trending", 1, 24), fetch_native_popular()));
        });
        let (page, ctx, handles) = (self.clone(), ctx.clone(), handles.clone());
        glib::timeout_add_local(Duration::from_millis(100), move || match rx.try_recv() {
            Ok((popular, trending, native)) => {
                for hit in popular.iter().chain(trending.iter()) {
                    page.shown_ids.borrow_mut().insert(hit.id.clone());
                }
                page.fill_flathub(&page.popular_title, &page.popular, &popular, &ctx, &handles);
                page.fill_native(&native, &ctx, &handles);
                page.fill_flathub(&page.trending_title, &page.trending, &trending, &ctx, &handles);
                page.discover_title.set_visible(true);
                page.discover.set_visible(true);
                page.load_more(&ctx, &handles);
                let (more, ctx_scroll, handles_scroll) = (page.clone(), ctx.clone(), handles.clone());
                page.scroller.connect_edge_reached(move |_, position| {
                    if position == gtk::PositionType::Bottom {
                        more.load_more(&ctx_scroll, &handles_scroll);
                    }
                });
                ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => ControlFlow::Break,
        });
    }

    /// Fills a category page: curated apps first, then the Flathub categories page by page while scrolling.
    fn fill_category_feed(&self, category: Category, grid: &gtk::FlowBox, status: &gtk::Label, scroller: &gtk::ScrolledWindow, ctx: &AppContext, handles: &UiHandles) {
        for app in home_data::APPS.iter().filter(|app| app.category == category) {
            self.shown_ids.borrow_mut().insert(app.flathub.to_string());
        }
        let paths: Vec<String> = category.flathub_categories().iter().map(|c| format!("category/{c}")).collect();
        let state = Rc::new(RefCell::new((0usize, 0u32))); // (category index, last page)
        let busy = Rc::new(Cell::new(false));
        let load = {
            let (page, grid, status, ctx, handles) = (self.clone(), grid.clone(), status.clone(), ctx.clone(), handles.clone());
            Rc::new(move || {
                if busy.replace(true) {
                    return;
                }
                let (index, last) = *state.borrow();
                let Some(path) = paths.get(index).cloned() else {
                    status.set_text(t("That is everything for now."));
                    return;
                };
                status.set_text(t("Loading more apps…"));
                let (tx, rx) = mpsc::channel();
                let next = last + 1;
                std::thread::spawn(move || {
                    let _ = tx.send(fetch_flathub(&path, next, 24));
                });
                let (page, grid, status, ctx, handles, state, busy) = (page.clone(), grid.clone(), status.clone(), ctx.clone(), handles.clone(), state.clone(), busy.clone());
                glib::timeout_add_local(Duration::from_millis(100), move || match rx.try_recv() {
                    Ok(hits) => {
                        let empty = hits.is_empty();
                        let fresh: Vec<FlathubApp> = hits.into_iter().filter(|hit| page.shown_ids.borrow_mut().insert(hit.id.clone())).collect();
                        page.append_flathub_tiles(&grid, &fresh, &ctx, &handles);
                        let mut st = state.borrow_mut();
                        if empty { st.0 += 1; st.1 = 0; } else { st.1 = next; }
                        status.set_text("");
                        busy.set(false);
                        ControlFlow::Break
                    }
                    Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        status.set_text(t("No connection: more apps could not be loaded."));
                        busy.set(false);
                        ControlFlow::Break
                    }
                });
            })
        };
        load();
        let load_on_scroll = load.clone();
        scroller.connect_edge_reached(move |_, position| {
            if position == gtk::PositionType::Bottom {
                load_on_scroll();
            }
        });
    }

    /// Next page of Flathub's popular list, without apps that are already on the page.
    fn load_more(&self, ctx: &AppContext, handles: &UiHandles) {
        if self.discover_busy.replace(true) {
            return;
        }
        let next = self.discover_page.get() + 1;
        self.discover_status.set_text(t("Loading more apps…"));
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(fetch_flathub("popular", next, 24));
        });
        let (page, ctx, handles) = (self.clone(), ctx.clone(), handles.clone());
        glib::timeout_add_local(Duration::from_millis(100), move || match rx.try_recv() {
            Ok(hits) => {
                page.discover_page.set(next);
                let fresh: Vec<FlathubApp> = hits.into_iter().filter(|hit| page.shown_ids.borrow_mut().insert(hit.id.clone())).collect();
                let reached_end = fresh.is_empty() && next > 140;
                page.append_flathub_tiles(&page.discover, &fresh, &ctx, &handles);
                page.discover_status.set_text(if reached_end { t("That is everything for now.") } else { "" });
                page.discover_busy.set(reached_end);
                ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => {
                page.discover_status.set_text(t("No connection: more apps could not be loaded."));
                page.discover_busy.set(false);
                ControlFlow::Break
            }
        });
    }

    fn fill_native(&self, apps: &[(String, String, String)], ctx: &AppContext, handles: &UiHandles) {
        card::clear_grid(&self.native);
        for (package, name, summary) in apps {
            let queue = handles.queue.clone();
            let (ctx_details, handles_details) = (ctx.clone(), handles.clone());
            let (install_name, detail_name, summary_text) = (package.clone(), package.clone(), summary.clone());
            let (tile, button) = card::build_tile(
                package,
                name,
                None,
                summary,
                Some("Pacman"),
                move || queue.add_install(install_name.clone(), PackageSource::Repo, None),
                move || {
                    crate::ui::details::show_details(
                        &ctx_details,
                        &handles_details,
                        PackageSummary {
                            name: detail_name.clone(),
                            summary: summary_text.clone(),
                            version: String::new(),
                            source: PackageSource::Repo,
                            installed: false,
                            origin: None,
                            installed_via: None,
                        },
                        None,
                    )
                },
            );
            if let Some(installed) = self.installed.borrow().as_ref() {
                card::mark_installed(&button, installed.find(package, None).first().map(|i| i.source));
            }
            handles.selection.attach(&tile, &button, selection_summary(package, summary, PackageSource::Repo, None, &button));
            self.native.insert(&tile, -1);
        }
        let any = !apps.is_empty();
        self.native_title.set_visible(any);
        self.native.set_visible(any);
    }

    fn fill_flathub(&self, title: &gtk::Label, grid: &gtk::FlowBox, hits: &[FlathubApp], ctx: &AppContext, handles: &UiHandles) {
        card::clear_grid(grid);
        self.append_flathub_tiles(grid, hits, ctx, handles);
        let any = !hits.is_empty();
        title.set_visible(any);
        grid.set_visible(any);
    }

    fn append_flathub_tiles(&self, grid: &gtk::FlowBox, hits: &[FlathubApp], ctx: &AppContext, handles: &UiHandles) {
        for hit in hits {
            if let Some(app) = home_data::APPS.iter().find(|app| app.flathub == hit.id) {
                grid.insert(&self.app_tile(app, ctx, handles), -1);
                continue;
            }
            let queue = handles.queue.clone();
            let (ctx_details, handles_details) = (ctx.clone(), handles.clone());
            let (id_install, id_details, summary_text) = (hit.id.clone(), hit.id.clone(), hit.summary.clone());
            let (tile, button) = card::build_tile(
                &hit.id,
                &hit.name,
                Some(&hit.id),
                &hit.summary,
                Some("Flatpak"),
                move || queue.add_install(id_install.clone(), PackageSource::Flatpak, Some("flathub".into())),
                move || {
                    crate::ui::details::show_details(
                        &ctx_details,
                        &handles_details,
                        PackageSummary {
                            name: id_details.clone(),
                            summary: summary_text.clone(),
                            version: String::new(),
                            source: PackageSource::Flatpak,
                            installed: false,
                            origin: Some("flathub".into()),
                            installed_via: None,
                        },
                        Some(id_details.clone()),
                    )
                },
            );
            if let Some(installed) = self.installed.borrow().as_ref() {
                card::mark_installed(&button, installed.find(&hit.id, Some(&hit.id)).first().map(|i| i.source));
            }
            handles.selection.attach(&tile, &button, selection_summary(&hit.id, &hit.summary, PackageSource::Flatpak, Some("flathub"), &button));
            self.flatpak_buttons.borrow_mut().push((hit.id.clone(), button));
            grid.insert(&tile, -1);
        }
    }

    fn banner(&self, app: &'static HomeApp, css_class: &str, ctx: &AppContext, handles: &UiHandles) -> gtk::Widget {
        let banner = gtk::Box::new(gtk::Orientation::Vertical, 12);
        banner.add_css_class("banner");
        banner.add_css_class(css_class);
        banner.set_hexpand(true);
        banner.set_vexpand(true);
        banner.set_valign(gtk::Align::Fill);

        let inner = gtk::Box::new(gtk::Orientation::Vertical, 10);
        inner.set_valign(gtk::Align::Center);
        inner.set_vexpand(true);
        let icon = app_icon(app.package, Some(app.flathub), 112);
        icon.set_halign(gtk::Align::Center);
        let name = gtk::Label::new(Some(app.name));
        name.add_css_class("banner-title");
        let summary = gtk::Label::new(Some(app.summary()));
        summary.add_css_class("banner-summary");
        inner.append(&icon);
        inner.append(&name);
        inner.append(&summary);
        banner.append(&inner);

        let (ctx, handles) = (ctx.clone(), handles.clone());
        let gesture = gtk::GestureClick::new();
        gesture.connect_pressed(move |_, _, _, _| open_details(app, &ctx, &handles));
        banner.add_controller(gesture);
        banner.upcast()
    }

    fn category_tile(&self, category: Category, ctx: &AppContext, handles: &UiHandles) -> gtk::Button {
        let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        content.set_halign(gtk::Align::Center);
        let icon = gtk::Image::from_icon_name(category.icon());
        icon.set_pixel_size(32);
        let label = gtk::Label::new(Some(category.label()));
        label.add_css_class("category-label");
        content.append(&icon);
        content.append(&label);

        let tile = gtk::Button::new();
        tile.add_css_class("category-tile");
        tile.add_css_class(category.css_class());
        tile.set_child(Some(&content));
        let (page, ctx, handles) = (self.clone(), ctx.clone(), handles.clone());
        tile.connect_clicked(move |_| page.show_category(category, &ctx, &handles));
        tile
    }

    fn app_tile(&self, app: &'static HomeApp, ctx: &AppContext, handles: &UiHandles) -> gtk::Box {
        let queue = handles.queue.clone();
        let (ctx_details, handles_details) = (ctx.clone(), handles.clone());
        let (tile, button) = card::build_tile(
            app.package,
            app.name,
            Some(app.flathub),
            app.summary(),
            None,
            move || queue.add_install(app.package.to_string(), PackageSource::Repo, None),
            move || open_details(app, &ctx_details, &handles_details),
        );
        if let Some(installed) = self.installed.borrow().as_ref() {
            card::mark_installed(&button, installed_via(installed, app));
        }
        let installed_source = self.installed.borrow().as_ref().and_then(|installed| installed_via(installed, app));
        let selected_name = if installed_source == Some(PackageSource::Flatpak) { app.flathub } else { app.package };
        let mut selected = selection_summary(selected_name, app.summary(), PackageSource::Repo, None, &button);
        selected.installed_via = installed_source;
        handles.selection.attach(&tile, &button, selected);
        self.buttons.borrow_mut().push((app, button));
        tile
    }

    fn show_category(&self, category: Category, ctx: &AppContext, handles: &UiHandles) {
        let content = gtk::Box::new(gtk::Orientation::Vertical, 24);
        content.add_css_class("page-root");
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);
        let back = gtk::Button::with_label(t("Back"));
        back.set_halign(gtk::Align::Start);
        let nav_view = handles.nav_view.clone();
        back.connect_clicked(move |_| {
            nav_view.pop();
        });
        let title = gtk::Label::new(Some(category.label()));
        title.add_css_class("title-1");
        title.add_css_class("page-title");
        title.set_xalign(0.0);
        let grid = card::tile_grid();
        for app in home_data::APPS.iter().filter(|app| app.category == category) {
            grid.insert(&self.app_tile(app, ctx, handles), -1);
        }
        let more_grid = card::tile_grid();
        let more_status = gtk::Label::new(None);
        more_status.add_css_class("dim-label");
        more_status.set_margin_bottom(24);
        content.append(&back);
        content.append(&title);
        content.append(&grid);
        content.append(&more_grid);
        content.append(&more_status);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_child(Some(&content));
        // Every category page keeps its own list of shown apps.
        let feed_page = Self { shown_ids: Rc::new(RefCell::new(HashSet::new())), ..self.clone() };
        feed_page.fill_category_feed(category, &more_grid, &more_status, &scroller, ctx, handles);
        let page = adw::NavigationPage::builder().title(category.label()).child(&scroller).build();
        handles.nav_view.push(&page);
    }

    /// Shows the apps from the installer that are still missing, e.g. Ollama or an AUR tool.
    fn refresh_pending(&self, ctx: AppContext, _handles: UiHandles) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let german = crate::desktop::language() == crate::desktop::Language::De;
            let waiting = pending::load(german);
            if waiting.is_empty() {
                let _ = tx.send(Vec::new());
                return;
            }
            let installed = ctx.installed_apps();
            let open: Vec<PendingApp> = waiting
                .into_iter()
                .filter(|app| app.actions.iter().any(|(name, _, _)| installed.find(name, Some(name)).is_empty()))
                .collect();
            let _ = tx.send(open);
        });
        let (banner, store) = (self.pending.clone(), self.waiting.clone());
        glib::timeout_add_local(Duration::from_millis(100), move || match rx.try_recv() {
            Ok(open) => {
                let names: Vec<String> = open.iter().map(|app| app.name.clone()).collect();
                banner.set_title(&tf("{} apps from setup are waiting: {}", &[&open.len(), &names.join(", ")]));
                banner.set_revealed(!open.is_empty());
                *store.borrow_mut() = open;
                ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => ControlFlow::Break,
        });
    }

    fn refresh_installed(&self, ctx: AppContext) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(ctx.installed_apps());
        });
        let (buttons, installed) = (self.buttons.clone(), self.installed.clone());
        let flatpak_buttons = self.flatpak_buttons.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || match rx.try_recv() {
            Ok(apps) => {
                for (app, button) in buttons.borrow().iter() {
                    card::mark_installed(button, installed_via(&apps, app));
                }
                for (id, button) in flatpak_buttons.borrow().iter() {
                    card::mark_installed(button, apps.find(id, Some(id)).first().map(|i| i.source));
                }
                *installed.borrow_mut() = Some(apps);
                ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => ControlFlow::Break,
        });
    }
}

fn step_carousel(carousel: &adw::Carousel, step: i32) {
    let pages = carousel.n_pages() as i32;
    if pages == 0 {
        return;
    }
    let next = (carousel.position().round() as i32 + step).rem_euclid(pages);
    carousel.scroll_to(&carousel.nth_page(next as u32), true);
}

fn open_details(app: &'static HomeApp, ctx: &AppContext, handles: &UiHandles) {
    crate::ui::details::show_details(
        ctx,
        handles,
        PackageSummary {
            name: app.package.to_string(),
            summary: app.summary().to_string(),
            version: String::new(),
            source: PackageSource::Repo,
            installed: false,
            origin: None,
            installed_via: None,
        },
        Some(app.flathub.to_string()),
    );
}

fn refresh_summary(summary: gtk::Label, ctx: AppContext) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let pacman_count = ctx.pacman.list_installed().map(|v| v.len()).unwrap_or(0);
        let flatpak_count = ctx.flatpak.list_installed().map(|v| v.len()).unwrap_or(0);
        let _ = tx.send((pacman_count, flatpak_count));
    });
    glib::timeout_add_local(Duration::from_millis(100), move || match rx.try_recv() {
        Ok((pacman_count, flatpak_count)) => {
            summary.set_text(&tf(
                "Installed packages: {} (Pacman/AUR), {} Flatpak apps",
                &[&pacman_count, &flatpak_count],
            ));
            ControlFlow::Break
        }
        Err(mpsc::TryRecvError::Empty) => ControlFlow::Continue,
        Err(mpsc::TryRecvError::Disconnected) => ControlFlow::Break,
    });
}

struct FlathubApp {
    id: String,
    name: String,
    summary: String,
}

/// Top apps of a Flathub collection ("popular" or "trending"); empty when offline.
fn fetch_flathub(collection: &str, page: u32, per_page: u32) -> Vec<FlathubApp> {
    let url = format!("https://flathub.org/api/v2/collection/{collection}?page={page}&per_page={per_page}");
    // Lists change slowly: 12 hours fresh, older data still serves offline use.
    let Some(json) = crate::core::webcache::get_json(&url, Duration::from_secs(12 * 3600), Duration::from_secs(8)) else {
        return Vec::new();
    };
    json["hits"]
        .as_array()
        .map(|hits| {
            hits.iter()
                .filter(|hit| hit["type"] == "desktop-application")
                .filter_map(|hit| {
                    Some(FlathubApp {
                        id: hit["app_id"].as_str()?.to_string(),
                        name: hit["name"].as_str()?.to_string(),
                        summary: hit["summary"].as_str().unwrap_or("").to_string(),
                    })
                })
                .take(per_page as usize)
                .collect()
        })
        .unwrap_or_default()
}

/// Names from `apps` that some configured repository offers.
fn offered_packages(apps: &[HomeApp]) -> HashSet<&'static str> {
    let dbpath = crate::core::syncdb::local_dbpath();
    let output = std::process::Command::new("pacman")
        .arg("--dbpath")
        .arg(&dbpath)
        .arg("-Sl")
        .env("LC_ALL", "C")
        .output();
    let Ok(output) = output else { return HashSet::new() };
    let text = String::from_utf8_lossy(&output.stdout);
    let listed: HashSet<&str> = text.lines().filter_map(|line| line.split_whitespace().nth(1)).collect();
    apps.iter().filter(|app| listed.contains(app.package)).map(|app| app.package).collect()
}

fn clear_grid(grid: &gtk::FlowBox) {
    while let Some(child) = grid.first_child() {
        grid.remove(&child);
    }
}


/// Native apps that many Arch/CachyOS users have installed (pkgstats), limited to desktop applications
/// of the AppStream catalogue; (package, display name, summary). Empty when offline.
fn fetch_native_popular() -> Vec<(String, String, String)> {
    let url = "https://pkgstats.archlinux.de/api/packages?limit=2500&offset=0";
    let Some(json) = crate::core::webcache::get_json(url, Duration::from_secs(3 * 24 * 3600), Duration::from_secs(10)) else {
        return Vec::new();
    };
    json["packagePopularities"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .filter_map(|row| row["name"].as_str())
                .filter_map(|package| {
                    let (name, summary) = crate::core::icons::catalogue_app(package)?;
                    Some((package.to_string(), name, summary))
                })
                .take(36)
                .collect()
        })
        .unwrap_or_default()
}
