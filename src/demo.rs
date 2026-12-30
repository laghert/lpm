//! Dane demonstracyjne: źródła, pakiety i polecenia, które lpm by uruchomił.
//! Nic stąd nie jest wykonywane.

/// Kolejność wariantów to priorytet: pierwsze dostępne źródło jest domyślne.
/// System (`Ostree`) i `Aur` są na końcu: pierwszy może zablokować aktualizacje OS,
/// drugi to skrypty spoza oficjalnych repozytoriów.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Source {
    Flatpak,
    Snap,
    Arch,
    Deb,
    Rpm,
    Ostree,
    Aur,
    AppImage,
    Windows,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Ostree => "system",
            Source::Flatpak => "flatpak",
            Source::Snap => "snap",
            Source::Deb => "ubuntu",
            Source::Rpm => "rpm",
            Source::Arch => "pacman",
            Source::Aur => "aur",
            Source::AppImage => "appimage",
            Source::Windows => "exe",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        use Source::*;
        [
            Ostree, Flatpak, Snap, Deb, Rpm, Arch, Aur, AppImage, Windows,
        ]
        .into_iter()
        .find(|s| s.label() == label)
    }

    pub fn description(self) -> &'static str {
        match self {
            Source::Ostree => "W systemie przez rpm-ostree, działa od razu (apply-live)",
            Source::Flatpak => "Flathub, aktualizuje się niezależnie od systemu",
            Source::Snap => "Sklep Snapcraft (potrzebny snapd)",
            Source::Deb => "Repozytoria Ubuntu w kontenerze (distrobox)",
            Source::Rpm => "Kontener Fedory (distrobox)",
            Source::Arch => "Repozytoria Arch Linux (pacman)",
            Source::Aur => "Arch User Repository: skrypty od użytkowników",
            Source::AppImage => "Plik AppImage w ~/Applications",
            Source::Windows => "Program dla Windows przez Lutris: potrzebny plik .exe",
        }
    }

    pub fn install_commands(self, variant: &Variant) -> Vec<String> {
        let id = variant.id.as_str();
        let boxed = |name: &str, cmd: String| {
            vec![
                format!("distrobox enter lpm-{name} -- {cmd}"),
                format!("distrobox enter lpm-{name} -- distrobox-export --app {id}"),
            ]
        };
        match self {
            Source::Ostree => vec![format!("sudo rpm-ostree install --apply-live {id}")],
            Source::Flatpak => vec![format!("flatpak install --user {} {id}", variant.remote)],
            Source::Snap => vec![format!("sudo snap install {id}")],
            Source::Deb => boxed("ubuntu", format!("sudo apt-get install -y {id}")),
            Source::Rpm => boxed("rpm", format!("sudo dnf install -y {id}")),
            Source::Arch => boxed("arch", format!("sudo pacman -S --noconfirm {id}")),
            Source::Aur => boxed("arch", format!("paru -S {id}")),
            Source::AppImage => vec![format!("lpm install {id}.AppImage")],
            Source::Windows => vec![format!(
                "lutris -i {id}.yml  # instalator: ~/Pobrane/{id}-setup.exe"
            )],
        }
    }

    pub fn remove_commands(self, id: &str) -> Vec<String> {
        match self {
            Source::Ostree => vec![format!(
                "sudo rpm-ostree uninstall {id}  # znika po restarcie"
            )],
            Source::Flatpak => vec![format!("flatpak uninstall --user {id}")],
            Source::Snap => vec![format!("sudo snap remove {id}")],
            Source::Deb => vec![format!(
                "distrobox enter lpm-ubuntu -- sudo apt-get remove -y {id}"
            )],
            Source::Rpm => vec![format!(
                "distrobox enter lpm-rpm -- sudo dnf remove -y {id}"
            )],
            Source::Arch | Source::Aur => vec![format!(
                "distrobox enter lpm-arch -- sudo pacman -Rns --noconfirm {id}"
            )],
            Source::AppImage => vec![format!("lpm remove {id}")],
            Source::Windows => vec![format!("lutris: usuń grę „{id}” razem z prefiksem Wine")],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub source: Source,
    pub id: String,
    pub version: String,
    /// 0: nieznany.
    pub size_mb: u32,
    /// Zdalne repozytorium Flatpaka.
    pub remote: String,
    /// Snap z pełnym dostępem do systemu (`--classic`).
    pub classic: bool,
}

impl Variant {
    pub fn new(source: Source, id: &str, version: &str, size_mb: u32) -> Self {
        Variant {
            source,
            id: id.into(),
            version: version.into(),
            size_mb,
            remote: "flathub".into(),
            classic: false,
        }
    }
}

#[derive(Clone)]
pub struct Package {
    pub name: String,
    pub summary: String,
    pub variants: Vec<Variant>,
    pub installed: Option<Source>,
    pub update: Option<String>,
    pub popularity: f32,
}

fn v(source: Source, id: &'static str, version: &'static str, size_mb: u32) -> Variant {
    Variant::new(source, id, version, size_mb)
}

fn p(name: &'static str, summary: &'static str, mut variants: Vec<Variant>) -> Package {
    variants.sort_by_key(|v| v.source);
    Package {
        name: name.into(),
        summary: summary.into(),
        variants,
        installed: None,
        update: None,
        popularity: 0.0,
    }
}

/// Wersje i rozmiary są przykładowe.
pub fn catalog() -> Vec<Package> {
    use Source::*;
    let mut all = vec![
        p(
            "steam",
            "Sklep i biblioteka gier od Valve",
            vec![
                v(Ostree, "steam", "1.0.0.85", 320),
                v(Flatpak, "com.valvesoftware.Steam", "1.0.0.85", 410),
                v(Deb, "steam-installer", "1.0.0.83", 340),
                v(Arch, "steam", "1.0.0.85", 310),
            ],
        ),
        p(
            "python",
            "Język programowania Python 3",
            vec![
                v(Ostree, "python3", "3.15.1", 38),
                v(Deb, "python3", "3.13.9", 35),
                v(Arch, "python", "3.15.1", 70),
            ],
        ),
        p(
            "java",
            "OpenJDK: maszyna wirtualna i kompilator",
            vec![
                v(Ostree, "java-latest-openjdk-devel", "26.0.1", 240),
                v(Deb, "default-jdk", "25.0.2", 230),
                v(Arch, "jdk-openjdk", "26.0.1", 250),
            ],
        ),
        p(
            "htop",
            "Interaktywny podgląd procesów",
            vec![
                v(Ostree, "htop", "3.5.0", 1),
                v(Deb, "htop", "3.4.1", 1),
                v(Rpm, "htop", "3.5.0", 1),
                v(Arch, "htop", "3.5.0", 1),
            ],
        ),
        p(
            "neovim",
            "Rozbudowany edytor w terminalu",
            vec![
                v(Ostree, "neovim", "0.12.0", 34),
                v(Flatpak, "io.neovim.nvim", "0.12.0", 48),
                v(Arch, "neovim", "0.12.0", 31),
            ],
        ),
        p(
            "git",
            "System kontroli wersji",
            vec![
                v(Ostree, "git", "2.52.0", 42),
                v(Deb, "git", "2.51.0", 44),
                v(Arch, "git", "2.52.0", 30),
            ],
        ),
        p(
            "firefox",
            "Przeglądarka internetowa Mozilli",
            vec![
                v(Ostree, "firefox", "147.0", 280),
                v(Flatpak, "org.mozilla.firefox", "147.0", 300),
                v(Deb, "firefox-esr", "140.6", 270),
            ],
        ),
        p(
            "discord",
            "Czat głosowy i tekstowy",
            vec![
                v(Flatpak, "com.discordapp.Discord", "0.0.118", 180),
                v(Arch, "discord", "0.0.118", 170),
            ],
        ),
        p(
            "spotify",
            "Muzyka strumieniowa",
            vec![
                v(Flatpak, "com.spotify.Client", "1.2.78", 210),
                v(Aur, "spotify", "1.2.77", 190),
            ],
        ),
        p(
            "vlc",
            "Odtwarzacz multimediów",
            vec![
                v(Ostree, "vlc", "3.0.23", 90),
                v(Flatpak, "org.videolan.VLC", "3.0.23", 120),
                v(Deb, "vlc", "3.0.22", 85),
            ],
        ),
        p(
            "blender",
            "Modelowanie i animacja 3D",
            vec![
                v(Flatpak, "org.blender.Blender", "5.1", 520),
                v(Ostree, "blender", "5.0.1", 480),
                v(Arch, "blender", "5.1", 500),
            ],
        ),
        p(
            "gimp",
            "Edytor grafiki rastrowej",
            vec![
                v(Ostree, "gimp", "3.2.0", 160),
                v(Flatpak, "org.gimp.GIMP", "3.2.0", 340),
            ],
        ),
        p(
            "obs-studio",
            "Nagrywanie i transmisje na żywo",
            vec![
                v(Ostree, "obs-studio", "32.0.4", 70),
                v(Flatpak, "com.obsproject.Studio", "32.0.4", 260),
            ],
        ),
        p(
            "heroic",
            "Launcher gier z Epic i GOG",
            vec![
                v(Flatpak, "com.heroicgameslauncher.hgl", "2.19", 290),
                v(Aur, "heroic-games-launcher-bin", "2.19", 280),
            ],
        ),
        p(
            "visual-studio-code",
            "Edytor kodu od Microsoftu",
            vec![
                v(Flatpak, "com.visualstudio.code", "1.108", 380),
                v(Deb, "code", "1.108", 350),
                v(Aur, "visual-studio-code-bin", "1.108", 360),
            ],
        ),
        p(
            "google-chrome",
            "Przeglądarka Google",
            vec![
                v(Flatpak, "com.google.Chrome", "144.0", 330),
                v(Deb, "google-chrome-stable", "144.0", 320),
                v(Aur, "google-chrome", "144.0", 325),
            ],
        ),
        p(
            "yay",
            "Pomocnik do pakietów z AUR",
            vec![v(Aur, "yay", "12.5.7", 9)],
        ),
        p(
            "fastfetch",
            "Informacje o systemie w terminalu",
            vec![
                v(Ostree, "fastfetch", "2.58", 2),
                v(Deb, "fastfetch", "2.40", 2),
                v(Arch, "fastfetch", "2.58", 2),
            ],
        ),
        p(
            "osu",
            "Gra rytmiczna",
            vec![
                v(Flatpak, "sh.ppy.osu", "2026.1", 390),
                v(Aur, "osu-lazer-bin", "2026.1", 370),
            ],
        ),
        p(
            "league-of-legends",
            "Gra MOBA od Riot Games (anti-cheat może nie działać)",
            vec![v(Windows, "league-of-legends", "Lutris", 22000)],
        ),
        p(
            "battlenet",
            "Launcher gier Blizzarda",
            vec![v(Windows, "battlenet", "Lutris", 900)],
        ),
        p(
            "ea-app",
            "Launcher gier Electronic Arts",
            vec![v(Windows, "ea-app", "Lutris", 1200)],
        ),
        p(
            "notepad-plus-plus",
            "Edytor tekstu dla Windows",
            vec![
                v(Flatpak, "org.example.NotepadNext", "0.12", 60),
                v(Windows, "notepad-plus-plus", "8.8", 15),
            ],
        ),
    ];
    for (name, source, update) in [
        ("firefox", Ostree, Some("147.0.1")),
        ("discord", Flatpak, Some("0.0.119")),
        ("htop", Ostree, None),
        ("fastfetch", Arch, None),
        ("spotify", Aur, Some("1.2.78")),
    ] {
        if let Some(pkg) = all.iter_mut().find(|p| p.name == name) {
            pkg.installed = Some(source);
            pkg.update = update.map(Into::into);
        }
    }
    all
}
