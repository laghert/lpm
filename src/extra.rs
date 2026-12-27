//! Drobne narzędzia: wolne miejsce, uprawnienia Flatpaka, wstrzymane aktualizacje,
//! PKGBUILD przed instalacją, czyszczenie, przenoszenie listy programów i uzupełnianie w powłoce.

use crate::demo::Source;
use crate::index::{cache_dir, curl, output};
use crate::journal::state_dir;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Poniżej tego nie zaczynamy instalacji, gdy rozmiar jest nieznany.
const FLOOR: u64 = 500 * 1024 * 1024;

fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / 1_073_741_824.0).replace('.', ",")
}

/// Wolne bajty z wyjścia `df -Pk`.
fn parse_df(out: &str) -> Option<u64> {
    let kib: u64 = out.lines().nth(1)?.split_whitespace().nth(3)?.parse().ok()?;
    Some(kib * 1024)
}

pub fn free_space(path: &Path) -> Option<u64> {
    // katalog może jeszcze nie istnieć, więc pytamy o najbliższy istniejący
    let existing = path.ancestors().find(|p| p.exists())?;
    let out = Command::new("df")
        .arg("-Pk")
        .arg(existing)
        .env("LC_ALL", "C")
        .stderr(Stdio::null())
        .output()
        .ok()?;
    parse_df(&String::from_utf8_lossy(&out.stdout))
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| "/".into(), PathBuf::from)
}

/// Gdzie ląduje instalacja z tego źródła.
fn target(source: Source) -> PathBuf {
    match source {
        Source::Flatpak => home().join(".local/share/flatpak"),
        Source::Deb | Source::Rpm => home().join(".local/share/containers"),
        Source::Arch => "/usr".into(),
        _ => "/var".into(),
    }
}

fn enough(free: u64, size: Option<u64>) -> Result<(), String> {
    // po rozpakowaniu i z plikami tymczasowymi potrzeba kilka razy więcej niż do pobrania
    let need = size.map_or(FLOOR, |s| s.saturating_mul(3).max(100 * 1024 * 1024));
    if free >= need {
        Ok(())
    } else {
        Err(format!(
            "za mało miejsca: wolne {}, potrzeba około {}; spróbuj lpm clean",
            gib(free),
            gib(need)
        ))
    }
}

/// `size`: bajty do pobrania, jeśli je znamy.
pub fn check_space(source: Source, size: Option<u64>) -> Result<(), String> {
    match free_space(&target(source)) {
        Some(free) => enough(free, size),
        // nie da się sprawdzić, więc nie blokujemy
        None => Ok(()),
    }
}

/// Uprawnienia z metadanych Flatpaka, po ludzku.
pub fn describe_permissions(metadata: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut context = false;
    for line in metadata.lines().map(str::trim) {
        if line.starts_with('[') {
            context = line == "[Context]";
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| context) else {
            continue;
        };
        for item in value.split(';').filter(|v| !v.is_empty() && !v.starts_with('!')) {
            let text = match (key, item) {
                ("shared", "network") => "dostęp do sieci".to_string(),
                ("sockets", "x11" | "fallback-x11") => {
                    "okno X11 (może podglądać inne okna X11)".to_string()
                }
                ("sockets", "pulseaudio") => "dźwięk i mikrofon".to_string(),
                ("sockets", "session-bus" | "system-bus") => {
                    "cała magistrala D-Bus (może wyjść z piaskownicy)".to_string()
                }
                ("sockets", "ssh-auth") => "klucze SSH".to_string(),
                ("devices", "all") => "wszystkie urządzenia, w tym kamera".to_string(),
                ("filesystems", "host") => "wszystkie pliki na komputerze".to_string(),
                ("filesystems", "home") => "cały katalog domowy".to_string(),
                ("filesystems", path) => format!("pliki: {path}"),
                _ => continue,
            };
            if !lines.contains(&text) {
                lines.push(text);
            }
        }
    }
    lines
}

/// Uprawnienia programu z repozytorium. Puste, gdy nie da się ich odczytać.
pub fn permissions(remote: &str, id: &str) -> Vec<String> {
    let user = crate::install::remotes()
        .iter()
        .any(|(n, user)| n == remote && *user);
    let scope = if user { "--user" } else { "--system" };
    crate::backend::output(
        "flatpak",
        &["remote-info", scope, "--show-metadata", remote, id],
    )
    .map(|m| describe_permissions(&m))
    .unwrap_or_default()
}

// --- wstrzymane aktualizacje ---

fn holds_file() -> Result<PathBuf, String> {
    Ok(state_dir()?.join("holds.json"))
}

pub fn holds() -> Vec<(Source, String)> {
    let Some(value) = holds_file()
        .ok()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return Vec::new();
    };
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            let id = v["id"].as_str()?;
            Some((Source::from_label(v["source"].as_str()?)?, id.to_string()))
        })
        .filter(|(_, id)| crate::backend::safe(id))
        .collect()
}

pub fn save_holds(list: &[(Source, String)]) -> Result<(), String> {
    let file = holds_file()?;
    let dir = state_dir()?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let value: Vec<Value> = list
        .iter()
        .map(|(s, id)| json!({ "source": s.label(), "id": id }))
        .collect();
    std::fs::write(file, Value::from(value).to_string()).map_err(|e| e.to_string())
}

/// `--ignore=…` dla pacmana, gdy coś z niego wstrzymano.
pub fn pacman_ignore(list: &[(Source, String)]) -> Option<String> {
    let names: Vec<&str> = list
        .iter()
        .filter(|(s, _)| matches!(s, Source::Arch | Source::Aur))
        .map(|(_, id)| id.as_str())
        .collect();
    (!names.is_empty()).then(|| format!("--ignore={}", names.join(",")))
}

// --- PKGBUILD ---

fn printable(text: &str) -> String {
    // znaki sterujące mogłyby ukryć przed czytającym część skryptu
    text.chars()
        .map(|c| {
            if c.is_control() && c != '\n' && c != '\t' {
                '�'
            } else {
                c
            }
        })
        .collect()
}

fn saved_pkgbuild(name: &str) -> Result<PathBuf, String> {
    Ok(state_dir()?.join("pkgbuild").join(name))
}

/// PKGBUILD do pokazania: cały albo różnice od ostatnio zainstalowanego. Zwraca też surową treść.
pub fn pkgbuild(name: &str) -> Result<(String, String), String> {
    if !crate::backend::safe(name) {
        return Err("podejrzana nazwa pakietu".into());
    }
    let url = format!(
        "https://aur.archlinux.org/cgit/aur.git/plain/PKGBUILD?h={}",
        name.replace('+', "%2B")
    );
    let raw = String::from_utf8_lossy(&output(curl().arg(&url))?).into_owned();
    let old = saved_pkgbuild(name)?;
    let shown = if old.is_file() {
        let new = old.with_extension("nowy");
        std::fs::write(&new, &raw).map_err(|e| e.to_string())?;
        let diff = Command::new("diff")
            .arg("-u")
            .args([&old, &new])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
        let _ = std::fs::remove_file(&new);
        match diff {
            Ok(d) if d.is_empty() => "PKGBUILD bez zmian od ostatniej instalacji.".to_string(),
            Ok(d) => d,
            Err(_) => raw.clone(),
        }
    } else {
        raw.clone()
    };
    Ok((printable(&shown), raw))
}

pub fn remember_pkgbuild(name: &str, raw: &str) {
    if let Ok(file) = saved_pkgbuild(name)
        && let Some(dir) = file.parent()
        && std::fs::create_dir_all(dir).is_ok()
    {
        let _ = std::fs::write(file, raw);
    }
}

// --- czyszczenie ---

fn dir_size(path: &Path) -> u64 {
    std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.path(), e.path().symlink_metadata().ok()?)))
        .map(|(p, m)| if m.is_dir() { dir_size(&p) } else { m.len() })
        .sum()
}

/// Kasuje pamięć podręczną lpm i oddaje, ile zwolniła.
pub fn clear_cache() -> Result<u64, String> {
    let dir = cache_dir()?;
    let size = dir_size(&dir);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    Ok(size)
}

// --- przenoszenie listy programów ---

pub fn export_text(programs: &[(String, Source, String)]) -> String {
    let list: Vec<Value> = programs
        .iter()
        .map(|(name, source, id)| json!({ "name": name, "source": source.label(), "id": id }))
        .collect();
    format!("{:#}\n", json!({ "lpm": 1, "programs": list }))
}

pub fn parse_export(text: &str) -> Result<Vec<(String, Source, String)>, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| format!("zły plik: {e}"))?;
    if value["lpm"].as_u64() != Some(1) {
        return Err("to nie jest lista programów z lpm export".into());
    }
    value["programs"]
        .as_array()
        .ok_or("brak listy programów")?
        .iter()
        .map(|p| {
            let field = |k: &str| p[k].as_str().ok_or_else(|| format!("wpis bez pola {k}"));
            let source = Source::from_label(field("source")?).ok_or("nieznane źródło")?;
            // AppImage i programy z Windows mają w polu id ścieżkę
            let name = printable(field("name")?).replace(['\n', '\t'], " ");
            Ok((name, source, field("id")?.to_string()))
        })
        .collect()
}

// --- uzupełnianie ---

const WORDS: &str = "search info install remove run list update refresh history undo export import \
clean hold unhold rollback aur setup migrate completions help";

pub fn completions(shell: &str) -> Result<String, String> {
    Ok(match shell {
        "bash" => format!(
            "_lpm() {{\n  local cur=${{COMP_WORDS[COMP_CWORD]}}\n  if ((COMP_CWORD == 1)); then\n    COMPREPLY=($(compgen -W \"{WORDS}\" -- \"$cur\"))\n  else\n    COMPREPLY=($(compgen -f -- \"$cur\"))\n  fi\n}}\ncomplete -F _lpm lpm\n"
        ),
        "zsh" => format!(
            "#compdef lpm\nif (( CURRENT == 2 )); then\n  compadd {WORDS}\nelse\n  _files\nfi\n"
        ),
        "fish" => format!("complete -c lpm -n __fish_use_subcommand -f -a '{WORDS}'\n"),
        _ => return Err("powłoka: bash, zsh albo fish".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_space_and_need() {
        let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/x 100 50 2048 50% /\n";
        assert_eq!(parse_df(df), Some(2048 * 1024));
        assert!(enough(FLOOR, None).is_ok());
        assert!(enough(FLOOR - 1, None).is_err());
        assert!(enough(1 << 30, Some(1 << 30)).is_err());
    }

    #[test]
    fn permissions_are_readable() {
        let meta = "[Application]\nname=x\n[Context]\nshared=network;ipc;\nfilesystems=home;!host;\n[Other]\ndevices=all;\n";
        assert_eq!(
            describe_permissions(meta),
            ["dostęp do sieci", "cały katalog domowy"]
        );
    }

    #[test]
    fn export_round_trip_and_holds() {
        let list = vec![("VLC".to_string(), Source::Flatpak, "org.videolan.VLC".to_string())];
        assert_eq!(parse_export(&export_text(&list)).unwrap(), list);
        assert!(parse_export("{}").is_err());
        assert_eq!(pacman_ignore(&[(Source::Flatpak, "a".into())]), None);
        assert_eq!(
            pacman_ignore(&[(Source::Arch, "a".into()), (Source::Aur, "b".into())]).unwrap(),
            "--ignore=a,b"
        );
        assert_eq!(printable("a\u{1b}[8mb"), "a�[8mb");
        assert!(completions("tcsh").is_err());
    }
}
