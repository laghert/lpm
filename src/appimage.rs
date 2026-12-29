//! AppImage: kopia w `~/Applications`, wpis w menu i ikona.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Czy argument `lpm install` to plik AppImage, a nie nazwa pakietu.
#[cfg(test)]
pub fn is_file_argument(arg: &str) -> bool {
    arg.to_lowercase().ends_with(".appimage")
}

fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "brak katalogu domowego".into())
}

pub struct Paths {
    pub apps: PathBuf,
    menu: PathBuf,
    icons: PathBuf,
}

impl Paths {
    pub fn under(home: &Path) -> Self {
        Paths {
            apps: home.join("Applications"),
            menu: home.join(".local/share/applications"),
            icons: home.join(".local/share/lpm/icons"),
        }
    }

    pub fn current() -> Result<Self, String> {
        home().map(|h| Self::under(&h))
    }

    pub fn file(&self, id: &str) -> PathBuf {
        self.apps.join(format!("{id}.AppImage"))
    }

    fn entry(&self, id: &str) -> PathBuf {
        self.menu.join(format!("lpm-appimage-{id}.desktop"))
    }
}

/// Identyfikator z nazwy pliku: tylko bezpieczne znaki.
pub fn id_of(path: &Path) -> Result<String, String> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or("zła nazwa pliku")?;
    let id: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._+-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    let id = id.trim_start_matches(['-', '.']).to_string();
    (!id.is_empty())
        .then_some(id)
        .ok_or_else(|| "zła nazwa pliku".into())
}

/// Nazwa bez wersji i architektury: `Caprine-2.61.0` → `caprine`.
pub fn short_name(id: &str) -> String {
    let mut lower = id.to_lowercase();
    // architektura najpierw: „_64” wyglądałoby jak numer wersji
    for arch in ["x86_64", "x86-64", "amd64", "x64", "aarch64", "arm64"] {
        lower = lower
            .replace(&format!("-{arch}"), "")
            .replace(&format!("_{arch}"), "");
    }
    let end = lower
        .char_indices()
        .find(|&(i, c)| {
            "-_".contains(c)
                && lower[i + 1..]
                    .trim_start_matches('v')
                    .starts_with(|n: char| n.is_ascii_digit())
        })
        .map_or(lower.len(), |(i, _)| i);
    lower[..end].to_string()
}

/// Starsze wersje tego samego programu w `~/Applications`: ta sama nazwa bez numeru wersji.
pub fn older(apps: &Path, stem: &str) -> Vec<String> {
    let name = short_name(stem);
    let mut found: Vec<String> = fs::read_dir(apps)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let file = e.file_name();
            file.to_str()?.strip_suffix(".AppImage").map(str::to_string)
        })
        .filter(|other| other != stem && short_name(other) == name)
        .collect();
    found.sort();
    found
}

/// Odkłada plik do kosza, skąd można go odzyskać.
fn trash(file: &Path, home: &Path) -> std::io::Result<()> {
    let base = home.join(".local/share/Trash");
    fs::create_dir_all(base.join("files"))?;
    fs::create_dir_all(base.join("info"))?;
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let free = (1..)
        .map(|n| if n == 1 { name.to_string() } else { format!("{n}-{name}") })
        .find(|n| !base.join("files").join(n).exists())
        .unwrap_or_default();
    let encoded: String = file
        .display()
        .to_string()
        .bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'.' | b'-' | b'_' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect();
    let date = Command::new("date")
        .arg("+%Y-%m-%dT%H:%M:%S")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    fs::write(
        base.join("info").join(format!("{free}.trashinfo")),
        format!("[Trash Info]\nPath={encoded}\nDeletionDate={date}\n"),
    )?;
    fs::rename(file, base.join("files").join(free))
}

/// Usuwa starsze wersje: plik do kosza, wpis z menu i ikony znikają. Zwraca ich identyfikatory.
pub fn retire(home: &Path, stem: &str) -> Vec<String> {
    let paths = Paths::under(home);
    older(&paths.apps, stem)
        .into_iter()
        .filter(|old| trash(&paths.file(old), home).is_ok())
        .inspect(|old| {
            let _ = fs::remove_file(paths.entry(old));
            // nie `with_extension`: numer wersji w nazwie ma kropki
            for ext in ["svg", "png", "AppImage"] {
                let _ = fs::remove_file(paths.icons.join(format!("{old}.{ext}")));
            }
        })
        .collect()
}

/// Co AppImage mówi o sobie w swoim pliku `.desktop`.
#[derive(Default)]
struct Info {
    name: Option<String>,
    terminal: bool,
    icon: Option<PathBuf>,
}

/// Wypakowuje wpis i ikonę. To uruchamia plik AppImage, więc dopiero po zgodzie użytkownika.
fn inspect(file: &Path, work: &Path) -> Info {
    let extract = |pattern: &str| {
        let _ = Command::new("timeout")
            .arg("60")
            .arg(file)
            .args(["--appimage-extract", pattern])
            .current_dir(work)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    };
    let root = work.join("squashfs-root");
    extract("*.desktop");
    let text = fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        .find(|e| e.path().extension().is_some_and(|x| x == "desktop"))
        .and_then(|e| fs::read_to_string(e.path()).ok())
        .unwrap_or_default();
    let value = |key: &str| text.lines().find_map(|l| l.strip_prefix(key));
    let name = value("Name=").map(|n| n.chars().filter(|c| !c.is_control()).take(80).collect());

    let mut icon = None;
    if let Some(wanted) = value("Icon=").filter(|i| !i.contains('/') && !i.starts_with('-')) {
        for ext in ["svg", "png"] {
            let pattern = format!("{wanted}.{ext}");
            extract(&pattern);
            let found = root.join(&pattern);
            // dowiązanie prowadzące poza wypakowany katalog nie jest ikoną z tego pliku
            if found
                .canonicalize()
                .is_ok_and(|p| p.starts_with(&root) && p.is_file())
            {
                icon = Some(found);
                break;
            }
        }
    }
    Info {
        name,
        terminal: value("Terminal=") == Some("true"),
        icon,
    }
}

/// Cytowanie ścieżki w wierszu `Exec=`.
fn quoted(path: &Path) -> String {
    let text = path.display().to_string();
    let escaped = text
        .replace('\\', "\\\\\\\\")
        .replace('"', "\\\\\"")
        .replace('`', "\\\\`")
        .replace('$', "\\\\$")
        .replace('%', "%%");
    format!("\"{escaped}\"")
}

/// Zwraca identyfikator i nazwę programu.
pub fn install(source: &Path, paths: &Paths) -> Result<(String, String), String> {
    let mut magic = [0u8; 4];
    std::io::Read::read_exact(
        &mut fs::File::open(source).map_err(|e| format!("{}: {e}", source.display()))?,
        &mut magic,
    )
    .map_err(|e| e.to_string())?;
    if magic != *b"\x7fELF" {
        return Err("to nie wygląda na AppImage".into());
    }
    let id = id_of(source)?;
    fs::create_dir_all(&paths.apps).map_err(|e| e.to_string())?;
    fs::create_dir_all(&paths.menu).map_err(|e| e.to_string())?;
    let target = paths.file(&id);
    let same = source.canonicalize().ok() == target.canonicalize().ok() && target.exists();
    if !same {
        fs::copy(source, &target).map_err(|e| format!("kopiowanie: {e}"))?;
    }
    fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;

    let work = std::env::temp_dir().join(format!("lpm-appimage-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir(&work).map_err(|e| e.to_string())?;
    let info = inspect(&target, &work);
    let name = info.name.unwrap_or_else(|| id.clone());
    let icon = info.icon.and_then(|from| {
        fs::create_dir_all(&paths.icons).ok()?;
        let to = paths.icons.join(&id).with_extension(from.extension()?);
        fs::copy(from, &to).ok()?;
        Some(to)
    });
    let _ = fs::remove_dir_all(&work);

    let entry = format!(
        "[Desktop Entry]\nType=Application\nName={name}\nExec={} %U\nIcon={}\nTerminal={}\nCategories=Utility;\n",
        quoted(&target),
        icon.map_or_else(
            || "application-x-executable".into(),
            |p| p.display().to_string()
        ),
        info.terminal,
    );
    fs::write(paths.entry(&id), entry).map_err(|e| e.to_string())?;
    // `apps` to zawsze `HOME/Applications`
    if let Some(home) = paths.apps.parent() {
        retire(home, &id);
    }
    Ok((id, name))
}

pub fn remove(id: &str, paths: &Paths) -> Result<(), String> {
    if id.contains('/') || id.starts_with('.') {
        return Err("zła nazwa".into());
    }
    fs::remove_file(paths.file(id)).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(paths.entry(id));
    for ext in ["svg", "png"] {
        let _ = fs::remove_file(paths.icons.join(id).with_extension(ext));
    }
    Ok(())
}

/// Nazwy (bez `.AppImage`) plików w `~/Applications`, także tych spoza lpm.
pub fn installed() -> Vec<String> {
    let Ok(paths) = Paths::current() else {
        return Vec::new();
    };
    fs::read_dir(paths.apps)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_suffix(".AppImage")
                .map(str::to_string)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_version_replaces_the_old_one() {
        let home = std::env::temp_dir().join(format!("lpm-ai-new-{}", std::process::id()));
        let paths = Paths::under(&home);
        fs::create_dir_all(&paths.apps).unwrap();
        for name in ["Tool-1.0", "Tool-2.0", "Toolbox-1.0"] {
            fs::write(paths.file(name), name).unwrap();
        }
        assert_eq!(retire(&home, "Tool-2.0"), ["Tool-1.0"]);
        assert!(paths.file("Tool-2.0").exists() && paths.file("Toolbox-1.0").exists());
        assert!(home.join(".local/share/Trash/files/Tool-1.0.AppImage").exists());
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn names_from_files() {
        assert_eq!(
            id_of(Path::new("/x/Ładna Apka.AppImage")).unwrap(),
            "adna-Apka"
        );
        assert_eq!(short_name("Caprine-2.61.0"), "caprine");
        assert_eq!(short_name("EpicGamesLauncher-x86_64"), "epicgameslauncher");
        assert_eq!(short_name("Pi-Desktop-0.2.3-alpha"), "pi-desktop");
        assert!(is_file_argument("./a.AppImage") && !is_file_argument("vlc"));
    }

    /// Sztuczny „AppImage”: nagłówek ELF wystarcza, bo wypakowanie może się nie udać.
    #[test]
    fn install_and_remove_in_a_temporary_home() {
        let home = std::env::temp_dir().join(format!("lpm-ai-test-{}", std::process::id()));
        fs::create_dir_all(&home).unwrap();
        let source = home.join("Tool-1.0.AppImage");
        fs::write(&source, b"\x7fELF not really").unwrap();
        let paths = Paths::under(&home);
        let (id, name) = install(&source, &paths).unwrap();
        assert_eq!((id.as_str(), name.as_str()), ("Tool-1.0", "Tool-1.0"));
        let entry = fs::read_to_string(paths.entry(&id)).unwrap();
        assert!(entry.contains("Exec=\"") && entry.contains("Tool-1.0.AppImage\" %U"));
        remove(&id, &paths).unwrap();
        assert!(!paths.file(&id).exists() && !paths.entry(&id).exists());
        assert!(source.exists(), "oryginał zostaje");
        fs::write(&source, b"#!/bin/sh").unwrap();
        assert!(install(&source, &paths).is_err());
        fs::remove_dir_all(&home).unwrap();
    }
}
