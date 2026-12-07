//! Curated content of the home page. Packages come from the official/CachyOS
//! repositories; the Flathub id is only used to find an icon.
use crate::desktop::{language, Language};

pub struct HomeApp {
    pub package: &'static str,
    pub flathub: &'static str,
    pub name: &'static str,
    pub category: Category,
    pub summary_de: &'static str,
    pub summary_en: &'static str,
}

impl HomeApp {
    pub fn summary(&self) -> &'static str {
        if language() == Language::De { self.summary_de } else { self.summary_en }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Create,
    Work,
    Games,
    Social,
    Media,
    Develop,
    /// WinDoesNot's own programs; shown in their own row, not as a category tile.
    Own,
}

impl Category {
    /// Flathub categories that fill this category's page below the curated apps.
    pub fn flathub_categories(self) -> &'static [&'static str] {
        match self {
            Category::Create => &["Graphics", "Audio", "Video"],
            Category::Work => &["Office", "Education", "Science"],
            Category::Games => &["Game"],
            Category::Social => &["Network"],
            Category::Media => &["AudioVideo", "Audio", "Video"],
            Category::Develop => &["Development"],
            Category::Own => &[],
        }
    }

    pub const ALL: [Category; 6] = [
        Category::Create,
        Category::Work,
        Category::Games,
        Category::Social,
        Category::Media,
        Category::Develop,
    ];

    pub fn label(self) -> &'static str {
        let (de, en) = match self {
            Category::Create => ("Erstellen", "Create"),
            Category::Work => ("Arbeit", "Work"),
            Category::Games => ("Spiele", "Games"),
            Category::Social => ("Sozial", "Social"),
            Category::Media => ("Medien", "Media"),
            Category::Develop => ("Programmieren", "Develop"),
            Category::Own => ("WinDoesNot", "WinDoesNot"),
        };
        if language() == Language::De { de } else { en }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Category::Create => "applications-graphics",
            Category::Work => "applications-office",
            Category::Games => "applications-games",
            Category::Social => "applications-internet",
            Category::Media => "applications-multimedia",
            Category::Develop => "applications-development",
            Category::Own => "windoesnot",
        }
    }

    /// CSS class with the tile gradient.
    pub fn css_class(self) -> &'static str {
        match self {
            Category::Create => "cat-create",
            Category::Work => "cat-work",
            Category::Games => "cat-games",
            Category::Social => "cat-social",
            Category::Media => "cat-media",
            Category::Develop => "cat-develop",
            Category::Own => "cat-work",
        }
    }
}

/// Large carousel banners: (package, CSS class with the banner colours).
pub const BANNERS: &[(&str, &str)] = &[
    ("steam", "banner-steam"),
    ("gimp", "banner-gimp"),
    ("obs-studio", "banner-obs"),
    ("libreoffice-fresh", "banner-office"),
    ("localsend", "banner-localsend"),
];

pub const APPS: &[HomeApp] = &[
    HomeApp { package: "gimp", flathub: "org.gimp.GIMP", name: "GIMP", category: Category::Create, summary_de: "Fotos bearbeiten und Grafiken gestalten", summary_en: "Edit photos and create graphics" },
    HomeApp { package: "inkscape", flathub: "org.inkscape.Inkscape", name: "Inkscape", category: Category::Create, summary_de: "Vektorgrafiken, Logos und Illustrationen", summary_en: "Vector graphics, logos and illustrations" },
    HomeApp { package: "krita", flathub: "org.kde.krita", name: "Krita", category: Category::Create, summary_de: "Digital malen und zeichnen", summary_en: "Digital painting and drawing" },
    HomeApp { package: "kdenlive", flathub: "org.kde.kdenlive", name: "Kdenlive", category: Category::Create, summary_de: "Videos schneiden wie ein Profi", summary_en: "Edit videos like a pro" },
    HomeApp { package: "blender", flathub: "org.blender.Blender", name: "Blender", category: Category::Create, summary_de: "3D-Modelle, Animation und Rendering", summary_en: "3D modelling, animation and rendering" },
    HomeApp { package: "audacity", flathub: "org.audacityteam.Audacity", name: "Audacity", category: Category::Create, summary_de: "Audio aufnehmen und bearbeiten", summary_en: "Record and edit audio" },
    HomeApp { package: "obs-studio", flathub: "com.obsproject.Studio", name: "OBS Studio", category: Category::Create, summary_de: "Bildschirm aufnehmen und streamen", summary_en: "Record your screen and stream" },
    HomeApp { package: "darktable", flathub: "org.darktable.Darktable", name: "darktable", category: Category::Create, summary_de: "RAW-Fotos entwickeln und verwalten", summary_en: "Develop and manage RAW photos" },
    HomeApp { package: "libreoffice-fresh", flathub: "org.libreoffice.LibreOffice", name: "LibreOffice", category: Category::Work, summary_de: "Texte, Tabellen und Präsentationen", summary_en: "Documents, spreadsheets and slides" },
    HomeApp { package: "thunderbird", flathub: "org.mozilla.Thunderbird", name: "Thunderbird", category: Category::Work, summary_de: "E-Mails, Kontakte und Kalender", summary_en: "Email, contacts and calendars" },
    HomeApp { package: "keepassxc", flathub: "org.keepassxc.KeePassXC", name: "KeePassXC", category: Category::Work, summary_de: "Passwörter sicher verwalten", summary_en: "Manage passwords securely" },
    HomeApp { package: "nextcloud-client", flathub: "com.nextcloud.desktopclient.nextcloud", name: "Nextcloud", category: Category::Work, summary_de: "Dateien mit deiner Cloud abgleichen", summary_en: "Sync files with your cloud" },
    HomeApp { package: "xournalpp", flathub: "com.github.xournalpp.xournalpp", name: "Xournal++", category: Category::Work, summary_de: "Handschriftliche Notizen und PDFs", summary_en: "Handwritten notes and PDFs" },
    HomeApp { package: "okular", flathub: "org.kde.okular", name: "Okular", category: Category::Work, summary_de: "PDFs lesen und kommentieren", summary_en: "Read and annotate PDFs" },
    HomeApp { package: "steam", flathub: "com.valvesoftware.Steam", name: "Steam", category: Category::Games, summary_de: "Tausende Spiele, auch für Windows", summary_en: "Thousands of games, Windows ones too" },
    HomeApp { package: "lutris", flathub: "net.lutris.Lutris", name: "Lutris", category: Category::Games, summary_de: "Alle Spiele an einem Ort", summary_en: "All your games in one place" },
    HomeApp { package: "heroic-games-launcher", flathub: "com.heroicgameslauncher.hgl", name: "Heroic", category: Category::Games, summary_de: "Epic-, GOG- und Amazon-Spiele", summary_en: "Epic, GOG and Amazon games" },
    HomeApp { package: "prismlauncher", flathub: "org.prismlauncher.PrismLauncher", name: "Prism Launcher", category: Category::Games, summary_de: "Minecraft mit Mods und Profilen", summary_en: "Minecraft with mods and profiles" },
    HomeApp { package: "retroarch", flathub: "org.libretro.RetroArch", name: "RetroArch", category: Category::Games, summary_de: "Klassische Konsolen emulieren", summary_en: "Emulate classic consoles" },
    HomeApp { package: "teeworlds", flathub: "com.teeworlds.Teeworlds", name: "Teeworlds", category: Category::Games, summary_de: "Schnelle 2D-Mehrspieler-Action", summary_en: "Fast 2D multiplayer action" },
    HomeApp { package: "supertuxkart", flathub: "net.supertuxkart.SuperTuxKart", name: "SuperTuxKart", category: Category::Games, summary_de: "Kart-Rennen mit Tux und Freunden", summary_en: "Kart racing with Tux and friends" },
    HomeApp { package: "0ad", flathub: "com.play0ad.zeroad", name: "0 A.D.", category: Category::Games, summary_de: "Historisches Echtzeit-Strategiespiel", summary_en: "Historical real-time strategy" },
    HomeApp { package: "xonotic", flathub: "org.xonotic.Xonotic", name: "Xonotic", category: Category::Games, summary_de: "Rasanter Ego-Shooter", summary_en: "Fast-paced first-person shooter" },
    HomeApp { package: "wesnoth", flathub: "org.wesnoth.Wesnoth", name: "The Battle for Wesnoth", category: Category::Games, summary_de: "Rundenstrategie in einer Fantasywelt", summary_en: "Turn-based fantasy strategy" },
    HomeApp { package: "openttd", flathub: "org.openttd.OpenTTD", name: "OpenTTD", category: Category::Games, summary_de: "Verkehrsimperium aufbauen", summary_en: "Build a transport empire" },
    HomeApp { package: "luanti", flathub: "org.luanti.luanti", name: "Luanti", category: Category::Games, summary_de: "Offene Block-Welt (früher Minetest)", summary_en: "Open block sandbox (formerly Minetest)" },
    HomeApp { package: "hedgewars", flathub: "org.hedgewars.Hedgewars", name: "Hedgewars", category: Category::Games, summary_de: "Igel-Artillerie, ähnlich wie Worms", summary_en: "Hedgehog artillery, like Worms" },
    HomeApp { package: "widelands", flathub: "org.widelands.Widelands", name: "Widelands", category: Category::Games, summary_de: "Aufbau-Strategie mit Wirtschaft", summary_en: "Economy-focused strategy" },
    HomeApp { package: "warzone2100", flathub: "net.wz2100.wz2100", name: "Warzone 2100", category: Category::Games, summary_de: "3D-Strategie auf der Zukunfts-Erde", summary_en: "3D strategy on a future Earth" },
    HomeApp { package: "endless-sky", flathub: "io.github.endless_sky.endless_sky", name: "Endless Sky", category: Category::Games, summary_de: "Weltraum erkunden und kämpfen", summary_en: "Explore space and fight" },
    HomeApp { package: "armagetronad", flathub: "org.armagetronad.ArmagetronAdvanced", name: "Armagetron Advanced", category: Category::Games, summary_de: "Tron-Lichtmotorräder in 3D", summary_en: "Tron light cycles in 3D" },
    HomeApp { package: "extremetuxracer", flathub: "net.sourceforge.ExtremeTuxRacer", name: "Extreme Tux Racer", category: Category::Games, summary_de: "Mit Tux den Berg hinunter", summary_en: "Race Tux down the mountain" },
    HomeApp { package: "supertux", flathub: "org.supertuxproject.SuperTux", name: "SuperTux", category: Category::Games, summary_de: "Klassisches 2D-Jump-'n'-Run", summary_en: "Classic 2D platformer" },
    HomeApp { package: "pingus", flathub: "", name: "Pingus", category: Category::Games, summary_de: "Rätselspiel im Stil von Lemmings", summary_en: "Lemmings-style puzzle game" },
    HomeApp { package: "pioneer", flathub: "net.pioneerspacesim.Pioneer", name: "Pioneer", category: Category::Games, summary_de: "Einsames Weltraum-Abenteuer", summary_en: "Lonely space adventure" },
    HomeApp { package: "simutrans", flathub: "com.simutrans.Simutrans", name: "Simutrans", category: Category::Games, summary_de: "Verkehrssimulation", summary_en: "Transportation simulation" },
    HomeApp { package: "openmw", flathub: "org.openmw.OpenMW", name: "OpenMW", category: Category::Games, summary_de: "Morrowind-Engine, frei und modern", summary_en: "Free modern Morrowind engine" },
    HomeApp { package: "openrct2", flathub: "io.openrct2.OpenRCT2", name: "OpenRCT2", category: Category::Games, summary_de: "Freizeitpark-Klassiker (Originaldaten nötig)", summary_en: "Theme park classic (needs original files)" },
    HomeApp { package: "openra", flathub: "net.openra.OpenRA", name: "OpenRA", category: Category::Games, summary_de: "Command & Conquer: Alarmstufe Rot und mehr", summary_en: "Red Alert and other C&C classics" },
    HomeApp { package: "shattered-pixel-dungeon", flathub: "com.shatteredpixel.shatteredpixeldungeon", name: "Shattered Pixel Dungeon", category: Category::Games, summary_de: "Roguelike-Dungeon mit Pixelgrafik", summary_en: "Pixel-art roguelike dungeon" },
    HomeApp { package: "cataclysm-dda", flathub: "org.cataclysmdda.CataclysmDDA", name: "Cataclysm: Dark Days Ahead", category: Category::Games, summary_de: "Roguelike nach der Apokalypse", summary_en: "Post-apocalyptic roguelike" },
    HomeApp { package: "crawl-tiles", flathub: "org.develz.Crawl", name: "Dungeon Crawl Stone Soup", category: Category::Games, summary_de: "Klassisches Dungeon-Roguelike", summary_en: "Classic dungeon roguelike" },
    HomeApp { package: "scummvm", flathub: "org.scummvm.ScummVM", name: "ScummVM", category: Category::Games, summary_de: "Klassische Point-and-Click-Adventures", summary_en: "Classic point-and-click adventures" },
    HomeApp { package: "sauerbraten", flathub: "org.sauerbraten.Sauerbraten", name: "Cube 2: Sauerbraten", category: Category::Games, summary_de: "Schneller Ego-Shooter, kostenlos", summary_en: "Fast free first-person shooter" },
    HomeApp { package: "dolphin-emu", flathub: "org.DolphinEmu.dolphin-emu", name: "Dolphin", category: Category::Games, summary_de: "GameCube- und Wii-Spiele", summary_en: "GameCube and Wii games" },
    HomeApp { package: "ppsspp", flathub: "org.ppsspp.PPSSPP", name: "PPSSPP", category: Category::Games, summary_de: "PSP-Spiele abspielen", summary_en: "Play PSP games" },
    HomeApp { package: "gnome-chess", flathub: "org.gnome.Chess", name: "Schach", category: Category::Games, summary_de: "Schach gegen den Computer", summary_en: "Chess against the computer" },
    HomeApp { package: "gnome-mines", flathub: "org.gnome.Mines", name: "Minen", category: Category::Games, summary_de: "Der Minesweeper-Klassiker", summary_en: "The Minesweeper classic" },
    HomeApp { package: "gnome-sudoku", flathub: "org.gnome.Sudoku", name: "Sudoku", category: Category::Games, summary_de: "Zahlenrätsel mit Hilfen", summary_en: "Number puzzles with hints" },
    HomeApp { package: "aisleriot", flathub: "org.gnome.Aisleriot", name: "Solitaire-Sammlung", category: Category::Games, summary_de: "Über 80 Patience-Spiele", summary_en: "Over 80 solitaire games" },
    HomeApp { package: "discord", flathub: "com.discordapp.Discord", name: "Discord", category: Category::Social, summary_de: "Chat, Sprache und Video für Gruppen", summary_en: "Chat, voice and video for groups" },
    HomeApp { package: "telegram-desktop", flathub: "org.telegram.desktop", name: "Telegram", category: Category::Social, summary_de: "Schneller Messenger", summary_en: "Fast messenger" },
    HomeApp { package: "signal-desktop", flathub: "org.signal.Signal", name: "Signal", category: Category::Social, summary_de: "Privat und verschlüsselt schreiben", summary_en: "Private, encrypted messaging" },
    HomeApp { package: "element-desktop", flathub: "im.riot.Riot", name: "Element", category: Category::Social, summary_de: "Offener Chat mit Matrix", summary_en: "Open chat with Matrix" },
    HomeApp { package: "vlc", flathub: "org.videolan.VLC", name: "VLC", category: Category::Media, summary_de: "Spielt praktisch jedes Video ab", summary_en: "Plays almost every video" },
    HomeApp { package: "mpv", flathub: "io.mpv.Mpv", name: "mpv", category: Category::Media, summary_de: "Schlanker Videoplayer", summary_en: "Lean video player" },
    HomeApp { package: "spotify-launcher", flathub: "com.spotify.Client", name: "Spotify", category: Category::Media, summary_de: "Musik und Podcasts streamen", summary_en: "Stream music and podcasts" },
    HomeApp { package: "strawberry", flathub: "org.strawberrymusicplayer.strawberry", name: "Strawberry", category: Category::Media, summary_de: "Deine Musiksammlung abspielen", summary_en: "Play your music collection" },
    HomeApp { package: "handbrake", flathub: "fr.handbrake.ghb", name: "HandBrake", category: Category::Media, summary_de: "Videos umwandeln und verkleinern", summary_en: "Convert and shrink videos" },
    HomeApp { package: "localsend", flathub: "org.localsend.localsend_app", name: "LocalSend", category: Category::Media, summary_de: "Dateien an Geräte in der Nähe senden", summary_en: "Send files to nearby devices" },
    HomeApp { package: "code", flathub: "com.visualstudio.code", name: "Code - OSS", category: Category::Develop, summary_de: "Code-Editor mit Erweiterungen", summary_en: "Code editor with extensions" },
    HomeApp { package: "geany", flathub: "org.geany.Geany", name: "Geany", category: Category::Develop, summary_de: "Kleiner, schneller Editor", summary_en: "Small, fast editor" },
    HomeApp { package: "kate", flathub: "org.kde.kate", name: "Kate", category: Category::Develop, summary_de: "Vielseitiger Texteditor", summary_en: "Versatile text editor" },
    HomeApp { package: "meld", flathub: "org.gnome.meld", name: "Meld", category: Category::Develop, summary_de: "Dateien und Ordner vergleichen", summary_en: "Compare files and folders" },
    HomeApp { package: "qbittorrent", flathub: "org.qbittorrent.qBittorrent", name: "qBittorrent", category: Category::Media, summary_de: "Torrents herunterladen", summary_en: "Download torrents" },
    HomeApp { package: "scribus", flathub: "net.scribus.Scribus", name: "Scribus", category: Category::Create, summary_de: "Flyer, Magazine und PDFs setzen", summary_en: "Layout flyers, magazines and PDFs" },
    HomeApp { package: "shotcut", flathub: "org.shotcut.Shotcut", name: "Shotcut", category: Category::Create, summary_de: "Einfacher Videoeditor für alle Formate", summary_en: "Simple video editor for any format" },
    HomeApp { package: "rawtherapee", flathub: "com.rawtherapee.RawTherapee", name: "RawTherapee", category: Category::Create, summary_de: "RAW-Fotos entwickeln", summary_en: "Develop RAW photos" },
    HomeApp { package: "pinta", flathub: "com.github.PintaProject.Pinta", name: "Pinta", category: Category::Create, summary_de: "Schnell Bilder zeichnen und bearbeiten", summary_en: "Quickly draw and edit images" },
    HomeApp { package: "ardour", flathub: "org.ardour.Ardour", name: "Ardour", category: Category::Create, summary_de: "Musik aufnehmen und produzieren", summary_en: "Record and produce music" },
    HomeApp { package: "freecad", flathub: "org.freecad.FreeCAD", name: "FreeCAD", category: Category::Create, summary_de: "3D-Konstruktion und CAD", summary_en: "3D design and CAD" },
    HomeApp { package: "kicad", flathub: "org.kicad.kicad", name: "KiCad", category: Category::Create, summary_de: "Schaltpläne und Platinen entwerfen", summary_en: "Design schematics and circuit boards" },
    HomeApp { package: "calibre", flathub: "com.calibre_ecosystem.calibre", name: "Calibre", category: Category::Work, summary_de: "E-Books verwalten und umwandeln", summary_en: "Manage and convert e-books" },
    HomeApp { package: "obsidian", flathub: "md.obsidian.Obsidian", name: "Obsidian", category: Category::Work, summary_de: "Notizen verknüpfen und sammeln", summary_en: "Link and collect notes" },
    HomeApp { package: "bitwarden", flathub: "com.bitwarden.desktop", name: "Bitwarden", category: Category::Work, summary_de: "Passwörter in der Cloud verwalten", summary_en: "Manage passwords in the cloud" },
    HomeApp { package: "foliate", flathub: "com.github.johnfactotum.Foliate", name: "Foliate", category: Category::Work, summary_de: "E-Books bequem lesen", summary_en: "Read e-books comfortably" },
    HomeApp { package: "kdeconnect", flathub: "org.kde.kdeconnect.app", name: "KDE Connect", category: Category::Work, summary_de: "Handy und PC verbinden", summary_en: "Connect your phone and PC" },
    HomeApp { package: "flameshot", flathub: "org.flameshot.Flameshot", name: "Flameshot", category: Category::Work, summary_de: "Screenshots aufnehmen und markieren", summary_en: "Take and annotate screenshots" },
    HomeApp { package: "protonup-qt", flathub: "net.davidotek.pupgui2", name: "ProtonUp-Qt", category: Category::Games, summary_de: "Proton-Versionen für Steam verwalten", summary_en: "Manage Proton versions for Steam" },
    HomeApp { package: "goverlay", flathub: "io.github.benjamimgois.goverlay", name: "GOverlay", category: Category::Games, summary_de: "FPS und Leistung im Spiel anzeigen", summary_en: "Show FPS and performance in games" },
    HomeApp { package: "chromium", flathub: "org.chromium.Chromium", name: "Chromium", category: Category::Social, summary_de: "Schneller Webbrowser", summary_en: "Fast web browser" },
    HomeApp { package: "librewolf", flathub: "io.gitlab.librewolf-community", name: "LibreWolf", category: Category::Social, summary_de: "Privater Browser auf Firefox-Basis", summary_en: "Privacy-focused Firefox-based browser" },
    HomeApp { package: "remmina", flathub: "org.remmina.Remmina", name: "Remmina", category: Category::Social, summary_de: "Fremde Rechner fernsteuern", summary_en: "Control remote computers" },
    HomeApp { package: "transmission-gtk", flathub: "com.transmissionbt.Transmission", name: "Transmission", category: Category::Media, summary_de: "Schlanker Torrent-Client", summary_en: "Lightweight torrent client" },
    HomeApp { package: "mkvtoolnix-gui", flathub: "org.bunkus.mkvtoolnix-gui", name: "MKVToolNix", category: Category::Media, summary_de: "MKV-Videos zusammenstellen und bearbeiten", summary_en: "Merge and edit MKV videos" },
    HomeApp { package: "vscodium", flathub: "com.vscodium.codium", name: "VSCodium", category: Category::Develop, summary_de: "Code-Editor ohne Microsoft-Tracking", summary_en: "Code editor without Microsoft telemetry" },
    HomeApp { package: "dbeaver", flathub: "io.dbeaver.DBeaverCommunity", name: "DBeaver", category: Category::Develop, summary_de: "Datenbanken ansehen und abfragen", summary_en: "Browse and query databases" },
    HomeApp { package: "filezilla", flathub: "org.filezillaproject.Filezilla", name: "FileZilla", category: Category::Develop, summary_de: "Dateien per FTP und SFTP übertragen", summary_en: "Transfer files via FTP and SFTP" },
    HomeApp { package: "wireshark-qt", flathub: "org.wireshark.Wireshark", name: "Wireshark", category: Category::Develop, summary_de: "Netzwerkverkehr analysieren", summary_en: "Analyse network traffic" },
    HomeApp { package: "gitg", flathub: "org.gnome.gitg", name: "gitg", category: Category::Develop, summary_de: "Git-Verlauf grafisch ansehen", summary_en: "Browse Git history graphically" },
    HomeApp { package: "virt-manager", flathub: "org.virt_manager.virt-manager", name: "Virt-Manager", category: Category::Develop, summary_de: "Virtuelle Maschinen verwalten", summary_en: "Manage virtual machines" },
];

/// WinDoesNot's own programs (icons and names come from `core::icons::OWN_APPS`).
pub const OWN_APPS: &[HomeApp] = &[
    HomeApp { package: "windoesnot-bluetooth", flathub: "", name: "WinDoesNot Bluetooth", category: Category::Own, summary_de: "Geräte koppeln und verbinden", summary_en: "Pair and connect devices" },
    HomeApp { package: "windoesnot-network", flathub: "", name: "WinDoesNot Network", category: Category::Own, summary_de: "WLAN, Kabel und VPN verwalten", summary_en: "Manage Wi-Fi, wired and VPN connections" },
    HomeApp { package: "windoesnot-audio", flathub: "", name: "WinDoesNot Audio", category: Category::Own, summary_de: "Klang verbessern: Equalizer und Effekte", summary_en: "Improve sound: equalizer and effects" },
    HomeApp { package: "windoesnot-graphics", flathub: "", name: "WinDoesNot Graphics", category: Category::Own, summary_de: "Grafikkarte überwachen und einstellen (AMD, NVIDIA, Intel)", summary_en: "Monitor and tune your graphics card (AMD, NVIDIA, Intel)" },
    HomeApp { package: "windoesnot-controller", flathub: "", name: "WinDoesNot Controller", category: Category::Own, summary_de: "Gamepads anschließen, Tasten belegen und als Xbox-Controller nutzen", summary_en: "Connect gamepads, map buttons and use them as an Xbox controller" },
    HomeApp { package: "windoesnot-device-manager", flathub: "", name: "Device Manager", category: Category::Own, summary_de: "Hardware und Treiber verwalten", summary_en: "Manage hardware and drivers" },
    HomeApp { package: "windoesnot-winmode", flathub: "", name: "Windows mode", category: Category::Own, summary_de: "Windows-Programme in einer eigenen Windows-Umgebung nutzen", summary_en: "Run Windows programs in their own Windows environment" },
];

pub fn app(package: &str) -> Option<&'static HomeApp> {
    APPS.iter().find(|app| app.package == package)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_apps_have_icon_and_name_entries() {
        for app in OWN_APPS {
            let (_, title) = crate::core::icons::own_app(app.package).unwrap_or_else(|| panic!("{}", app.package));
            assert_eq!(title, app.name);
        }
        assert_eq!(OWN_APPS.len(), crate::core::icons::OWN_APPS.len());
    }

    #[test]
    fn curated_references_exist() {
        for (package, _) in BANNERS {
            assert!(app(package).is_some(), "{package}");
        }
        for category in Category::ALL {
            assert!(APPS.iter().any(|app| app.category == category));
        }
    }
}
