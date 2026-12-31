//! Nazwy w menu programów z kontenerów. `distrobox-export` dopisuje „(on lpm-arch)”; dopisek
//! zostaje tylko wtedy, gdy bez niego w menu byłyby dwie pozycje o tej samej nazwie.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Czyści wpisy w menu bieżącego użytkownika.
pub fn tidy() {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return;
    };
    let others = [
        home.join(".local/share/flatpak/exports/share/applications"),
        PathBuf::from("/var/lib/flatpak/exports/share/applications"),
        PathBuf::from("/usr/share/applications"),
    ];
    tidy_in(&home.join(".local/share/applications"), &others);
}

/// Główna nazwa wpisu: pierwsze `Name=` w sekcji `[Desktop Entry]`.
fn name_of(text: &str) -> Option<&str> {
    text.lines()
        .skip_while(|l| l.trim() != "[Desktop Entry]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .find_map(|l| l.strip_prefix("Name="))
}

/// Usuwa ` (on KONTENER)` z końca; `None`, gdy dopisku nie ma.
fn without_label(value: &str) -> Option<&str> {
    let start = value.rfind(" (on ")?;
    let inner = value[start + 5..].strip_suffix(')')?;
    (inner.starts_with("lpm-") || inner.starts_with("amethyst-")).then(|| &value[..start])
}

fn tidy_in(dir: &Path, others: &[PathBuf]) {
    let read = |dir: &Path| -> Vec<(PathBuf, String)> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "desktop"))
            .filter_map(|p| std::fs::read_to_string(&p).ok().map(|t| (p, t)))
            .collect()
    };
    let mine = read(dir);
    let bare = |text: &str| name_of(text).map(|n| without_label(n).unwrap_or(n).to_lowercase());
    // Nazwy zajęte przez inne programy (widoczne w menu).
    let mut taken: HashSet<String> = others
        .iter()
        .flat_map(|d| read(d))
        .chain(
            mine.iter()
                .filter(|(_, t)| name_of(t).and_then(without_label).is_none())
                .cloned(),
        )
        .filter(|(_, t)| !t.lines().any(|l| l == "NoDisplay=true"))
        .filter_map(|(_, t)| bare(&t))
        .collect();

    let mut labelled: Vec<&(PathBuf, String)> = mine
        .iter()
        .filter(|(_, t)| name_of(t).and_then(without_label).is_some())
        .collect();
    labelled.sort_by(|a, b| a.0.cmp(&b.0));
    for (path, text) in labelled {
        let Some(name) = bare(text) else { continue };
        if !taken.insert(name) {
            continue;
        }
        let cleaned: String = text
            .lines()
            .map(|line| match line.split_once('=') {
                Some((key, value)) if key == "Name" || key.starts_with("Name[") => {
                    format!("{key}={}\n", without_label(value).unwrap_or(value))
                }
                _ => format!("{line}\n"),
            })
            .collect();
        let _ = std::fs::write(path, cleaned);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_stays_only_for_duplicate_names() {
        let dir = std::env::temp_dir().join(format!("lpm-launchers-{}", std::process::id()));
        let system = dir.join("system");
        std::fs::create_dir_all(&system).unwrap();
        let entry = |name: &str| format!("[Desktop Entry]\nName={name}\nName[pl]={name}\nExec=x\n");
        std::fs::write(system.join("firefox.desktop"), entry("Firefox")).unwrap();
        std::fs::write(
            dir.join("lpm-arch-a.desktop"),
            entry("Discord (on lpm-arch)"),
        )
        .unwrap();
        std::fs::write(dir.join("lpm-deb-b.desktop"), entry("Discord (on lpm-deb)")).unwrap();
        std::fs::write(dir.join("lpm-deb-f.desktop"), entry("Firefox (on lpm-deb)")).unwrap();

        tidy_in(&dir, std::slice::from_ref(&system));

        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap();
        assert_eq!(read("lpm-arch-a.desktop"), entry("Discord"));
        assert_eq!(read("lpm-deb-b.desktop"), entry("Discord (on lpm-deb)"));
        assert_eq!(read("lpm-deb-f.desktop"), entry("Firefox (on lpm-deb)"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
