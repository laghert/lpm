//! Instalacja z plików (`.deb`, `.rpm`, `.pkg.tar.zst`, `.AppImage`, `.exe`/`.msi`, `.flatpakref`),
//! pakiety z AUR w kontenerze oraz przygotowanie środowisk (`setup`).
//! Przejęte z Amethystem; jeden komplet kontenerów i jeden rejestr `registry.rs`.

use crate::demo::Source;
use crate::registry::{self, Record, Registry, RegistryPaths};
use crate::windows;
use std::path::Path;
use std::process::{Command, Stdio};

pub const BOTTLE: &str = "Amethyst";
pub const BOTTLES_FLATPAK: &str = "com.usebottles.bottles";
const FLATHUB: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Deb,
    Rpm,
    Aur,
    Arch,
    AppImage,
    Windows,
    Flatpak,
}

impl FileKind {
    pub fn from_path(path: &str) -> Option<Self> {
        let lower = path.to_lowercase();
        if lower.ends_with(".pkg.tar.zst") || lower.ends_with(".pkg.tar.xz") {
            return Some(Self::Arch);
        }
        let ext = lower.rsplit_once('.')?.1;
        Some(match ext {
            "deb" => Self::Deb,
            "rpm" => Self::Rpm,
            "appimage" => Self::AppImage,
            "exe" | "msi" => Self::Windows,
            "flatpakref" => Self::Flatpak,
            _ => return None,
        })
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "deb" | "ubuntu" => Some(Self::Deb),
            "rpm" | "fedora" => Some(Self::Rpm),
            "aur" => Some(Self::Aur),
            "arch" | "pacman" => Some(Self::Arch),
            "appimage" => Some(Self::AppImage),
            "windows" | "exe" | "msi" => Some(Self::Windows),
            "flatpak" => Some(Self::Flatpak),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Deb => "Pakiet Debiana i Ubuntu",
            Self::Rpm => "Pakiet Fedory",
            Self::Aur => "AUR",
            Self::Arch => "Pakiet Archa",
            Self::AppImage => "AppImage",
            Self::Windows => "Program Windows",
            Self::Flatpak => "Flatpak",
        }
    }

    pub fn short_id(self) -> &'static str {
        match self {
            Self::Deb => "deb",
            Self::Rpm => "rpm",
            Self::Aur => "aur",
            Self::Arch => "arch",
            Self::AppImage => "appimage",
            Self::Windows => "windows",
            Self::Flatpak => "flatpak",
        }
    }

    pub fn source(self) -> Source {
        match self {
            Self::Deb => Source::Deb,
            Self::Rpm => Source::Rpm,
            Self::Aur => Source::Aur,
            Self::Arch => Source::Arch,
            Self::AppImage => Source::AppImage,
            Self::Windows => Source::Windows,
            Self::Flatpak => Source::Flatpak,
        }
    }

    /// Domyślny kontener dla nowych instalacji i jego obraz. Zwykłe obrazy dystrybucji zamiast
    /// toolboxowych są dużo mniejsze, a czego brakuje, doinstaluje Distrobox.
    pub fn default_container(self) -> Option<(&'static str, &'static str)> {
        match self {
            // Musi zgadzać się z indeksem w `ubuntu.rs` (Ubuntu 26.04 resolute).
            Self::Deb => Some(("lpm-deb", "docker.io/library/ubuntu:26.04")),
            Self::Rpm => Some(("lpm-rpm", "registry.fedoraproject.org/fedora:45")),
            Self::Aur | Self::Arch => Some(("lpm-arch", "docker.io/library/archlinux:latest")),
            _ => None,
        }
    }

    /// Starsze nazwy kontenerów, które mogły już powstać (Amethyst lub wcześniejszy `lpm`).
    fn legacy_containers(self) -> &'static [&'static str] {
        match self {
            Self::Deb => &["amethyst-deb", "lpm-ubuntu"],
            Self::Rpm => &["amethyst-rpm", "lpm-fedora"],
            Self::Aur | Self::Arch => &["amethyst-arch"],
            _ => &[],
        }
    }
}

/// Wybiera nazwę kontenera: jeśli istnieje już kontener Amethystem lub starszy kontener `lpm`,
/// używamy go ponownie, żeby był jeden komplet kontenerów i nie przepadły skróty w menu.
pub fn resolve_container(kind: FileKind, mut exists: impl FnMut(&str) -> bool) -> Option<(String, &'static str)> {
    let (default_name, image) = kind.default_container()?;
    // gdy są oba, wygrywa obecny: starszy mógł powstać bez sterowników i z innego obrazu
    if exists(default_name) {
        return Some((default_name.to_string(), image));
    }
    for legacy in kind.legacy_containers() {
        if exists(legacy) {
            return Some(((*legacy).to_string(), image));
        }
    }
    Some((default_name.to_string(), image))
}

pub fn container_exists(name: &str) -> bool {
    Command::new("podman")
        .args(["container", "exists", name])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Jedno polecenie bez powłoki z czytelnym opisem etapu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub title: String,
    pub argv: Vec<String>,
}

fn task(title: &str, argv: &[&str]) -> Task {
    Task {
        title: title.into(),
        argv: argv.iter().map(|s| s.to_string()).collect(),
    }
}

/// Przygotowanie zaplecza (kontener distrobox albo Bottles dla Windows). Bezpieczne do powtarzania.
pub fn setup_with_container(kind: FileKind, container: Option<(&str, &str)>) -> Vec<Task> {
    if let Some((name, image)) = container {
        let script = r#"podman container exists "$1" || {
  nvidia=; { [ -e /dev/nvidia0 ] || [ -e /dev/nvidiactl ]; } && nvidia=--nvidia
  distrobox create --yes --no-entry $nvidia --name "$1" --image "$2"
}"#;
        return vec![
            task(
                "Tworzenie kontenera (pierwszy raz trwa kilka minut)",
                &["sh", "-c", script, "sh", name, image],
            ),
            task(
                "Uruchamianie kontenera",
                &["distrobox", "enter", "--name", name, "--", "true"],
            ),
        ];
    }
    match kind {
        FileKind::Windows => vec![
            task(
                "Dodawanie Flathub",
                &[
                    "flatpak",
                    "remote-add",
                    "--user",
                    "--if-not-exists",
                    "flathub",
                    FLATHUB,
                ],
            ),
            task(
                "Instalowanie Bottles",
                &[
                    "flatpak",
                    "install",
                    "--user",
                    "--noninteractive",
                    "--or-update",
                    "flathub",
                    BOTTLES_FLATPAK,
                ],
            ),
            task(
                "Tworzenie środowiska Windows",
                &[
                    "sh",
                    "-c",
                    r#"flatpak run --command=bottles-cli com.usebottles.bottles list bottles | grep -q -- "$1" || flatpak run --command=bottles-cli com.usebottles.bottles new --bottle-name "$1" --environment application"#,
                    "sh",
                    BOTTLE,
                ],
            ),
        ],
        _ => Vec::new(),
    }
}

pub fn setup(kind: FileKind) -> Vec<Task> {
    let resolved = resolve_container(kind, container_exists);
    let pair = resolved.as_ref().map(|(n, i)| (n.as_str(), *i));
    setup_with_container(kind, pair)
}

// Skrypty wykonywane w kontenerze. Ścieżka pliku lub nazwa pakietu zawsze idą przez $1.
// Linie LPM_* trafiają do rejestru.
const APPIMAGE_INFO: &str = r#"dir=$(mktemp -d); cd "$dir" || exit 0
timeout 60 "$1" --appimage-extract '*.desktop' >/dev/null 2>&1
timeout 60 "$1" --appimage-extract .DirIcon >/dev/null 2>&1
if [ -L squashfs-root/.DirIcon ]; then
  timeout 60 "$1" --appimage-extract "$(readlink squashfs-root/.DirIcon)" >/dev/null 2>&1
fi
name=$(sed -n 's/^Name=//p' squashfs-root/*.desktop 2>/dev/null | head -n1)
[ -n "$name" ] && echo "LPM_NAME=$name"
grep -qi '^Terminal=true' squashfs-root/*.desktop 2>/dev/null && echo "LPM_TERMINAL=true"
if [ ! -s squashfs-root/.DirIcon ]; then
  icon=$(sed -n 's/^Icon=//p' squashfs-root/*.desktop 2>/dev/null | head -n1)
  for f in "$icon.svg" "$icon.png"; do
    timeout 60 "$1" --appimage-extract "$f" >/dev/null 2>&1
    [ -s "squashfs-root/$f" ] && { rm -f squashfs-root/.DirIcon; cp -L "squashfs-root/$f" squashfs-root/.DirIcon; break; }
  done
fi
if [ -s squashfs-root/.DirIcon ]; then
  mkdir -p "$(dirname "$2")" && cp -L squashfs-root/.DirIcon "$2" && echo "LPM_ICON=$2"
fi
rm -rf "$dir""#;

const EXPORT: &str = r#"
found=
for f in $(LIST | grep '^/usr/share/applications/.*\.desktop$'); do
  distrobox-export --app "$f" && echo "LPM_DESKTOP=$f" && found=1
done
if [ -z "$found" ]; then
  for f in $(LIST | grep -E '^/usr/(s?bin|games)/[^/]+$'); do
    [ -e "/run/host/usr/bin/${f##*/}" ] && continue
    distrobox-export --bin "$f" --export-path "$HOME/.local/bin" && echo "LPM_BIN=$f"
  done
fi
echo "LPM_PKG=$pkg""#;

/// Skróty (menu i terminal) do pakietu już zainstalowanego w kontenerze. Zwraca to, co
/// wyeksportował; niepowodzenie nie psuje instalacji, program po prostu zostaje bez skrótu.
pub fn export(container: &str, source: Source, package: &str) -> (Vec<String>, Vec<String>) {
    let list = match source {
        Source::Deb => r#"dpkg -L "$pkg""#,
        Source::Rpm => r#"rpm -ql "$pkg""#,
        Source::Arch | Source::Aur => r#"pacman -Qlq "$pkg""#,
        _ => return Default::default(),
    };
    let script = format!("pkg=$1{}", EXPORT.replace("LIST", list));
    let out = Command::new("distrobox")
        .args(["enter", "--no-tty", container, "--", "sh", "-c", &script, "sh", package])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    out.map(|o| exported(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

fn exported(out: &str) -> (Vec<String>, Vec<String>) {
    let marked = |prefix: &str| {
        out.lines()
            .filter_map(|l| l.strip_prefix(prefix))
            .map(str::to_string)
            .collect()
    };
    (marked("LPM_DESKTOP="), marked("LPM_BIN="))
}

pub(crate) fn install_script(kind: FileKind) -> String {
    let (head, list) = match kind {
        FileKind::Deb => (
            r#"set -e
pkg=$(dpkg-deb -f "$1" Package)
sudo apt-get update
sudo apt-get install -y "$1""#,
            r#"dpkg -L "$pkg""#,
        ),
        FileKind::Rpm => (
            r#"set -e
pkg=$(rpm -qp --qf '%{NAME}' "$1")
sudo dnf install -y "$1""#,
            r#"rpm -ql "$pkg""#,
        ),
        FileKind::Arch => (
            r#"set -e
pkg=$(pacman -Qqp "$1")
sudo pacman -Syu --noconfirm
sudo pacman -U --noconfirm "$1""#,
            r#"pacman -Qlq "$pkg""#,
        ),
        _ => (
            r#"set -e
pkg=$1
if ! command -v paru >/dev/null; then
  sudo pacman -Sy --needed --noconfirm archlinux-keyring
  sudo pacman -Syu --needed --noconfirm base-devel git
  dir=$(mktemp -d)
  git clone --depth 1 https://aur.archlinux.org/paru-bin.git "$dir/paru"
  (cd "$dir/paru" && makepkg -si --noconfirm)
  rm -rf "$dir"
fi
paru -S --noconfirm -- "$pkg""#,
            r#"pacman -Qlq "$pkg""#,
        ),
    };
    format!("{head}{}", EXPORT.replace("LIST", list))
}

fn remove_script(kind: FileKind) -> String {
    let uninstall = match kind {
        FileKind::Deb => r#"sudo apt-get remove -y "$pkg""#,
        FileKind::Rpm => r#"sudo dnf remove -y "$pkg""#,
        _ => r#"sudo pacman -Rns --noconfirm -- "$pkg""#,
    };
    let unexport = r#"pkg=$1; shift
for f; do
  case $f in
    *.desktop) distrobox-export --app "$f" --delete ;;
    *) distrobox-export --bin "$f" --export-path "$HOME/.local/bin" --delete ;;
  esac
done"#;
    format!("{unexport}\n{uninstall}")
}

pub fn valid_aur_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '.'])
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "@._+-".contains(c))
}

/// Nazwa pliku sprowadzona do bezpiecznych znaków (trafia do ścieżek i `Exec=`).
pub fn safe_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    clean.trim_start_matches(['.', '-']).to_string()
}

/// Opis pakietu do pokazania przed instalacją (bez uruchamiania instalatora).
pub fn describe(kind: FileKind, path: &str) -> Option<String> {
    let run = |script: &str| {
        let out = Command::new("sh")
            .args(["-c", script, "sh", path])
            .env("LC_ALL", "C.UTF-8")
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        (out.status.success() && !text.is_empty()).then_some(text)
    };
    match kind {
        FileKind::Rpm => {
            run(r#"rpm -qp --nosignature --qf '%{NAME} %{VERSION}\n%{SUMMARY}' "$1" 2>/dev/null"#)
        }
        FileKind::Deb => {
            let control = run(r#"bsdtar -xOf "$1" 'control.tar*' | bsdtar -xOf - '*control'"#)?;
            let field = |f: &str| {
                control
                    .lines()
                    .find_map(|l| l.strip_prefix(f))
                    .unwrap_or_default()
                    .trim()
                    .to_string()
            };
            Some(format!(
                "{} {}\n{}",
                field("Package:"),
                field("Version:"),
                field("Description:")
            ))
        }
        FileKind::Arch => run(
            r#"bsdtar -xOf "$1" .PKGINFO | sed -n 's/^pkgname = //p;s/^pkgver = //p;s/^pkgdesc = //p'"#,
        )
        .map(|t| t.replacen('\n', " ", 1)),
        FileKind::Flatpak => {
            let text = std::fs::read_to_string(path).ok()?;
            let id = text
                .lines()
                .find_map(|l| l.strip_prefix("Name="))
                .map(str::trim)?;
            (!id.is_empty()).then(|| format!("Flatpak: {id}"))
        }
        _ => None,
    }
}

pub struct PreparedInstall {
    pub kind: FileKind,
    pub source: String,
    pub container: Option<String>,
    pub tasks: Vec<Task>,
}

/// Kopiuje plik w miejsce widoczne dla zaplecza i układa listę zadań (bez wykonywania).
pub fn prepare(
    paths: &RegistryPaths,
    kind: FileKind,
    source: &str,
    container: Option<(String, &'static str)>,
) -> Result<PreparedInstall, String> {
    let prep = layout(paths, kind, source, container)?;
    if !matches!(kind, FileKind::Aur | FileKind::Flatpak) {
        copy_once(Path::new(source), Path::new(&prep.source))?;
    }
    Ok(prep)
}

/// Kopiowanie pliku na samego siebie (np. ścieżka względna w katalogu docelowym) wyzerowałoby go.
fn copy_once(src: &Path, dest: &Path) -> Result<(), String> {
    if dest.exists() && src.canonicalize().ok() == dest.canonicalize().ok() {
        return Ok(());
    }
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::copy(src, dest).map_err(|e| format!("kopiowanie: {e}"))?;
    Ok(())
}

/// Lista zadań i ścieżki, bez zmian na dysku: do pokazania w `plan`.
pub fn layout(
    paths: &RegistryPaths,
    kind: FileKind,
    source: &str,
    container: Option<(String, &'static str)>,
) -> Result<PreparedInstall, String> {
    let pair = container.as_ref().map(|(n, i)| (n.as_str(), *i));
    let mut tasks = setup_with_container(kind, pair);
    let container_name = container.map(|(n, _)| n);
    let title = format!("Instalowanie {source}");

    if kind == FileKind::Aur {
        if !valid_aur_name(source) {
            return Err(format!("Niepoprawna nazwa pakietu AUR: {source}"));
        }
        let cname = container_name
            .as_deref()
            .ok_or("brak kontenera dla AUR")?;
        tasks.push(task(
            &title,
            &[
                "distrobox",
                "enter",
                "--name",
                cname,
                "--",
                "sh",
                "-c",
                &install_script(kind),
                "sh",
                source,
            ],
        ));
        return Ok(PreparedInstall {
            kind,
            source: source.into(),
            container: container_name,
            tasks,
        });
    }

    let src = Path::new(source);
    if !src.is_file() {
        return Err(format!("Nie ma takiego pliku: {source}"));
    }

    if kind == FileKind::Flatpak {
        let text = std::fs::read_to_string(src).map_err(|e| format!("{source}: {e}"))?;
        let id = text
            .lines()
            .find_map(|l| l.strip_prefix("Name="))
            .map(str::trim)
            .unwrap_or_default();
        if id.is_empty()
            || id.starts_with('-')
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
        {
            return Err("To nie jest poprawny plik Flatpak.".into());
        }
        tasks.push(task(
            &title,
            &[
                "flatpak",
                "install",
                "--user",
                "--noninteractive",
                "--or-update",
                "--from",
                source,
            ],
        ));
        return Ok(PreparedInstall {
            kind,
            source: id.into(),
            container: None,
            tasks,
        });
    }

    let file = safe_name(src);
    let dir = match kind {
        FileKind::AppImage => paths.home.join("Applications"),
        FileKind::Windows => paths
            .home
            .join(".var/app/com.usebottles.bottles/data/amethyst"),
        _ => paths.staging(),
    };
    let dest = dir.join(&file);
    let dest_str = dest.display().to_string();
    match kind {
        FileKind::Deb | FileKind::Rpm | FileKind::Arch => {
            let cname = container_name
                .as_deref()
                .ok_or("brak kontenera")?;
            tasks.push(task(
                &title,
                &[
                    "distrobox",
                    "enter",
                    "--name",
                    cname,
                    "--",
                    "sh",
                    "-c",
                    &install_script(kind),
                    "sh",
                    &dest_str,
                ],
            ));
        }
        FileKind::Windows => {
            tasks.push(task(
                "Uruchamianie instalatora Windows",
                &[
                    "flatpak",
                    "run",
                    "--command=bottles-cli",
                    BOTTLES_FLATPAK,
                    "run",
                    "-b",
                    BOTTLE,
                    "-e",
                    &dest_str,
                ],
            ));
        }
        FileKind::AppImage => {
            tasks.push(task("Nadawanie praw do uruchamiania", &["chmod", "755", &dest_str]));
            let icon = paths.icons().join(safe_name(&dest)).display().to_string();
            tasks.push(task(
                "Odczytywanie nazwy i ikony",
                &["sh", "-c", APPIMAGE_INFO, "sh", &dest_str, &icon],
            ));
        }
        FileKind::Aur | FileKind::Flatpak => unreachable!(),
    }
    Ok(PreparedInstall {
        kind,
        source: dest_str,
        container: container_name,
        tasks,
    })
}

/// Zapisuje udaną instalację z pliku (lub AUR w kontenerze) do wspólnego rejestru.
pub fn record(
    paths: &RegistryPaths,
    done: &PreparedInstall,
    output: &[String],
) -> Result<Record, String> {
    let marker = |prefix: &str, legacy: &str| {
        output
            .iter()
            .filter_map(|l| l.strip_prefix(prefix).or_else(|| l.strip_prefix(legacy)))
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    let file_stem = Path::new(&done.source)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| done.source.clone());
    let mut rec = Record {
        id: String::new(),
        name: file_stem.clone(),
        source: done.kind.source(),
        package: done.source.clone(),
        desktop_files: Vec::new(),
        bins: Vec::new(),
        container: done.container.clone(),
        legacy_id: None,
    };

    match done.kind {
        FileKind::Deb | FileKind::Rpm | FileKind::Aur | FileKind::Arch => {
            rec.package = marker("LPM_PKG=", "AMETHYST_PKG=")
                .pop()
                .ok_or("instalacja nie zwróciła nazwy pakietu")?;
            rec.name = rec.package.clone();
            rec.desktop_files = marker("LPM_DESKTOP=", "AMETHYST_DESKTOP=");
            rec.bins = marker("LPM_BIN=", "AMETHYST_BIN=");
        }
        FileKind::AppImage => {
            let desktop = paths
                .applications()
                .join(format!("lpm-appimage-{file_stem}.desktop"));
            std::fs::create_dir_all(paths.applications()).map_err(|e| e.to_string())?;
            let exec = done.source.replace('\\', "\\\\").replace('"', "\\\"");
            // gdy program nie dał się uruchomić, to samo czytamy wprost z pliku
            let peek = crate::squash::peek(
                Path::new(&done.source),
                &paths.home.join(".cache/lpm/appimage"),
            );
            if let Some(name) = marker("LPM_NAME=", "AMETHYST_NAME=").pop().or(peek.name) {
                rec.name = name.chars().filter(|c| !c.is_control()).take(80).collect();
            }
            let icon = marker("LPM_ICON=", "AMETHYST_ICON=")
                .pop()
                .or_else(|| {
                    let from = peek.icon?;
                    let to = paths.icons().join(safe_name(Path::new(&done.source)));
                    std::fs::create_dir_all(paths.icons()).ok()?;
                    std::fs::copy(from, &to).ok()?;
                    Some(to.display().to_string())
                })
                .unwrap_or_else(|| "application-x-executable".into());
            let terminal = !marker("LPM_TERMINAL=", "AMETHYST_TERMINAL=").is_empty();
            std::fs::write(
                &desktop,
                format!(
                    "[Desktop Entry]\nType=Application\nName={}\nExec=\"{exec}\" %U\nIcon={icon}\nTerminal={terminal}\nCategories=Utility;\n",
                    rec.name
                ),
            )
            .map_err(|e| e.to_string())?;
            rec.desktop_files = vec![desktop.display().to_string()];
        }
        FileKind::Flatpak => {
            let last = done.source.rsplit('.').next().unwrap_or(&done.source);
            let mut chars = last.chars();
            rec.name = chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect())
                .unwrap_or_default();
        }
        FileKind::Windows => {}
    }

    let key = if done.kind == FileKind::AppImage {
        &file_stem
    } else {
        &rec.name
    };
    rec.id = format!("{}-{key}", done.kind.short_id());

    let _ = registry::migrate(paths);
    let mut reg = Registry::load_raw(&paths.apps_json())?;
    if done.kind == FileKind::Windows {
        // ponowne uruchomienie instalatora nie tworzy nowych wpisów: zostają poprzednie
        if let Some(old) = reg.apps.iter().find(|a| a.id == rec.id) {
            rec.name = old.name.clone();
            rec.desktop_files = old.desktop_files.clone();
        }
        let created = windows::refresh(paths);
        if let Some(first) = created.first() {
            rec.name = first.title.clone();
            rec.desktop_files = created.iter().map(|c| c.desktop.clone()).collect();
        }
    }
    if done.kind == FileKind::AppImage {
        for old in crate::appimage::retire(&paths.home, &file_stem) {
            let gone = format!("appimage-{old}");
            // wpisy z czasów Amethysta mają inne nazwy niż te z `retire`
            for a in reg.apps.iter().filter(|a| a.id == gone) {
                for desktop in &a.desktop_files {
                    if !rec.desktop_files.contains(desktop)
                        && Path::new(desktop).starts_with(paths.applications())
                    {
                        let _ = std::fs::remove_file(desktop);
                    }
                }
            }
            reg.apps.retain(|a| a.id != gone);
        }
    }
    reg.put(rec.clone());
    reg.save(&paths.apps_json())?;
    Ok(rec)
}

/// Układa zadania usunięcia programu z rejestru.
pub fn removal(paths: &RegistryPaths, rec: &Record) -> Vec<Task> {
    if let Some(container) = rec.container.as_deref() {
        let kind = match rec.source {
            Source::Deb => FileKind::Deb,
            Source::Rpm => FileKind::Rpm,
            Source::Arch => FileKind::Arch,
            Source::Aur => FileKind::Aur,
            _ => FileKind::Deb,
        };
        let mut argv: Vec<String> = [
            "distrobox",
            "enter",
            "--name",
            container,
            "--",
            "sh",
            "-c",
            &remove_script(kind),
            "sh",
            &rec.package,
        ]
        .map(String::from)
        .to_vec();
        argv.extend(rec.desktop_files.iter().chain(&rec.bins).cloned());
        return vec![Task {
            title: format!("Usuwanie {}", rec.name),
            argv,
        }];
    }
    match rec.source {
        Source::AppImage => {
            // Instalacja z terminala zapamiętuje samą nazwę, z okna i z Amethystem pełną ścieżkę.
            let mut desktops = rec.desktop_files.clone();
            let file = if Path::new(&rec.package).is_absolute() {
                rec.package.clone()
            } else {
                let menu = paths
                    .applications()
                    .join(format!("lpm-appimage-{}.desktop", rec.package));
                desktops.push(menu.display().to_string());
                paths
                    .home
                    .join("Applications")
                    .join(format!("{}.AppImage", rec.package))
                    .display()
                    .to_string()
            };
            let icon = paths.icons().join(safe_name(Path::new(&file)));
            let mut argv = vec!["rm".into(), "-f".into(), "--".into(), file];
            argv.extend(desktops);
            argv.push(icon.display().to_string());
            for ext in ["svg", "png"] {
                let by_name = paths.icons().join(&rec.package).with_extension(ext);
                if !Path::new(&rec.package).is_absolute() {
                    argv.push(by_name.display().to_string());
                }
            }
            vec![Task {
                title: format!("Usuwanie {}", rec.name),
                argv,
            }]
        }
        Source::Flatpak => vec![task(
            &format!("Usuwanie {}", rec.name),
            &["flatpak", "uninstall", "--noninteractive", &rec.package],
        )],
        // Programy Windows odinstalowuje się w Bottles.
        Source::Windows => vec![task(
            "Otwieranie Bottles (odinstaluj program w „Programy”)",
            &["flatpak", "run", BOTTLES_FLATPAK],
        )],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> RegistryPaths {
        let home = std::env::temp_dir().join(format!("lpm-pkgfile-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        RegistryPaths::under(&home)
    }

    #[test]
    fn plan_touches_nothing_and_self_copy_keeps_the_file() {
        let p = temp("plan");
        let apps = p.home.join("Applications");
        let source = p.home.join("Tool.AppImage");
        std::fs::write(&source, b"tresc").unwrap();
        let path = source.display().to_string();
        layout(&p, FileKind::AppImage, &path, None).unwrap();
        assert!(!apps.exists());

        prepare(&p, FileKind::AppImage, &path, None).unwrap();
        // ta sama kopia, inaczej zapisana ścieżka
        let same = apps.join(".").join("Tool.AppImage");
        copy_once(&same, &apps.join("Tool.AppImage")).unwrap();
        assert_eq!(std::fs::read(apps.join("Tool.AppImage")).unwrap(), b"tresc");
        let _ = std::fs::remove_dir_all(&p.home);
    }

    #[test]
    fn kinds_and_aur_validation() {
        assert_eq!(FileKind::from_path("/a/Setup.EXE"), Some(FileKind::Windows));
        assert_eq!(FileKind::from_path("x.AppImage"), Some(FileKind::AppImage));
        assert_eq!(FileKind::from_path("foo.pkg.tar.zst"), Some(FileKind::Arch));
        assert_eq!(FileKind::from_path("foo.flatpakref"), Some(FileKind::Flatpak));
        assert_eq!(FileKind::from_path("x.tar.gz"), None);
        assert!(valid_aur_name("visual-studio-code-bin"));
        for bad in ["-S", "a;b", "a b", "$(x)", ""] {
            assert!(!valid_aur_name(bad), "{bad}");
        }
    }

    #[test]
    fn reuses_existing_amethyst_container() {
        let reused = resolve_container(FileKind::Deb, |n| n == "amethyst-deb").unwrap();
        assert_eq!(reused.0, "amethyst-deb");
        let fresh = resolve_container(FileKind::Deb, |_| false).unwrap();
        assert_eq!(fresh.0, "lpm-deb");
    }

    #[test]
    fn hostile_file_name_stays_an_argument() {
        let p = temp("deb");
        let src = p.home.join("$(reboot) x.deb");
        std::fs::write(&src, "x").unwrap();
        let prep = prepare(
            &p,
            FileKind::Deb,
            &src.display().to_string(),
            Some(("lpm-deb".into(), "docker.io/library/ubuntu:26.04")),
        )
        .unwrap();
        let argv = &prep.tasks.last().unwrap().argv;
        assert!(argv.last().unwrap().ends_with("reboot--x.deb"));
        assert!(!argv.iter().any(|a| a.contains("$(reboot)")));
        let _ = std::fs::remove_dir_all(&p.home);
    }

    #[test]
    fn flatpakref_id_is_validated() {
        let p = temp("ref");
        let src = p.home.join("a.flatpakref");
        std::fs::write(&src, "[Flatpak Ref]\nName=org.example.App\n").unwrap();
        assert_eq!(
            prepare(&p, FileKind::Flatpak, src.to_str().unwrap(), None)
                .unwrap()
                .source,
            "org.example.App"
        );
        std::fs::write(&src, "[Flatpak Ref]\nName=--system x\n").unwrap();
        assert!(prepare(&p, FileKind::Flatpak, src.to_str().unwrap(), None).is_err());
        let _ = std::fs::remove_dir_all(&p.home);
    }

    #[test]
    fn records_and_removes_terminal_program() {
        let p = temp("bin");
        let done = PreparedInstall {
            kind: FileKind::Deb,
            source: "/x/a.deb".into(),
            container: Some("amethyst-deb".into()),
            tasks: Vec::new(),
        };
        let out = vec![
            "LPM_BIN=/usr/games/hello".to_string(),
            "LPM_PKG=hello".to_string(),
        ];
        let rec = record(&p, &done, &out).unwrap();
        assert_eq!(rec.commands(), "hello");
        assert_eq!(rec.container.as_deref(), Some("amethyst-deb"));
        let rm = removal(&p, &rec);
        assert!(rm[0].argv.contains(&"amethyst-deb".to_string()));
        assert!(rm[0].argv.contains(&"/usr/games/hello".to_string()));
        let _ = std::fs::remove_dir_all(&p.home);
    }

    #[test]
    fn reads_what_was_exported() {
        let (desktop, bins) = exported("szum\nLPM_DESKTOP=/usr/share/applications/a.desktop\nLPM_BIN=/usr/bin/a\n");
        assert_eq!(desktop, ["/usr/share/applications/a.desktop"]);
        assert_eq!(bins, ["/usr/bin/a"]);
    }

    #[test]
    fn windows_uses_bottles() {
        let steps = setup_with_container(FileKind::Windows, None);
        assert_eq!(steps.len(), 3);
        assert!(steps[1].argv.contains(&BOTTLES_FLATPAK.to_string()));
    }
}
