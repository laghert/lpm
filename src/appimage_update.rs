//! Aktualizacje AppImage z `~/Applications`.
//!
//! Skąd wiadomo, gdzie szukać nowej wersji (w tej kolejności):
//! 1. źródło wskazane przez użytkownika (`lpm appimage source NAZWA autor/repo`),
//! 2. informacja zapisana w samym pliku (sekcja ELF `.upd_info`, standard AppImage),
//! 3. spis programów projektu AM (<https://github.com/ivan-hc/AM>). Czytamy z niego tylko adres
//!    repozytorium, ich skryptów nie uruchamiamy, a plik z wydania musi pasować nazwą do naszego.
//!
//! Podmieniamy plik pod tą samą ścieżką (skróty w menu i w docku działają dalej), a poprzednią
//! wersję zostawiamy do cofnięcia.

use crate::appimage::{self, Paths};
use serde_json::{Map, Value, json};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Gdzie szukać nowej wersji.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// Wydania na GitHubie: repozytorium, znacznik (`latest`) i wzór nazwy pliku z `*`.
    GitHub {
        repo: String,
        tag: String,
        pattern: String,
    },
    /// Plik `.zsync` pod stałym adresem.
    Zsync(String),
}

/// Jeden AppImage i to, co o nim wiemy po sprawdzeniu.
#[derive(Debug, Clone)]
pub struct Status {
    pub id: String,
    pub name: String,
    pub origin: Option<Origin>,
    pub current: String,
    /// Nazwa nowszego pliku, gdy jest.
    pub available: Option<String>,
    pub size: u64,
    url: String,
    checksum: Option<(&'static str, String)>,
    /// Źródło zgadnięte po nazwie: potrzebne potwierdzenie użytkownika.
    pub unsure: bool,
    pub error: Option<String>,
}

impl Status {
    pub fn to_json(&self) -> Value {
        let source = match &self.origin {
            Some(Origin::GitHub { repo, .. }) => Some(format!("github.com/{repo}")),
            Some(Origin::Zsync(url)) => Some(url.clone()),
            None => None,
        };
        json!({
            "id": self.id,
            "name": self.name,
            "source": source,
            "current": self.current,
            "available": self.available,
            "size": self.size,
            "update": self.available.is_some(),
            "unsure": self.unsure,
            "error": self.error,
        })
    }
}

/// Czyta napis z sekcji `.upd_info` pliku ELF (64-bit, little-endian).
pub fn embedded_info(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut read = |offset: u64, len: usize| -> Option<Vec<u8>> {
        let mut buf = vec![0; len];
        file.seek(SeekFrom::Start(offset)).ok()?;
        file.read_exact(&mut buf).ok()?;
        Some(buf)
    };
    let header = read(0, 64)?;
    if header[..6] != *b"\x7fELF\x02\x01" {
        return None;
    }
    let num = |b: &[u8]| b.iter().rev().fold(0u64, |a, &x| (a << 8) | u64::from(x));
    let table = num(&header[40..48]);
    let entry = num(&header[58..60]) as usize;
    let count = num(&header[60..62]) as usize;
    let names_index = num(&header[62..64]) as usize;
    if entry < 64 || count > 4096 || names_index >= count {
        return None;
    }
    let sections = read(table, entry * count)?;
    let section = |i: usize| {
        let s = &sections[i * entry..(i + 1) * entry];
        (num(&s[0..4]) as usize, num(&s[24..32]), num(&s[32..40]))
    };
    let (_, names_at, names_len) = section(names_index);
    let names = read(names_at, usize::try_from(names_len).ok()?.min(1 << 16))?;
    (0..count).find_map(|i| {
        let (name, offset, size) = section(i);
        if !names.get(name..)?.starts_with(b".upd_info\0") {
            return None;
        }
        let data = read(offset, usize::try_from(size).ok()?.min(4096))?;
        let text = data.split(|&b| b == 0).next()?;
        let text = std::str::from_utf8(text).ok()?.trim().to_string();
        (!text.is_empty()).then_some(text)
    })
}

/// `gh-releases-zsync|autor|repo|znacznik|Nazwa-*.AppImage.zsync` albo `zsync|adres`.
pub fn parse_info(info: &str) -> Option<Origin> {
    let parts: Vec<&str> = info.split('|').collect();
    match parts.as_slice() {
        ["gh-releases-zsync", owner, repo, tag, pattern] => {
            let repo = valid_repo(&format!("{owner}/{repo}"))?;
            Some(Origin::GitHub {
                repo,
                tag: (*tag).to_string(),
                pattern: pattern.trim_end_matches(".zsync").to_string(),
            })
        }
        ["zsync", url] if url.starts_with("https://") => Some(Origin::Zsync((*url).to_string())),
        _ => None,
    }
}

/// `autor/repo` z dozwolonych znaków, także z pełnego adresu GitHuba.
pub fn valid_repo(text: &str) -> Option<String> {
    let text = text
        .trim_start_matches("https://github.com/")
        .trim_end_matches('/');
    let (owner, repo) = text.split_once('/')?;
    let ok = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    (ok(owner) && ok(repo)).then(|| format!("{owner}/{repo}"))
}

/// Dopasowanie nazwy do wzoru z `*`.
pub fn matches(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = name.strip_prefix(parts.next().unwrap_or_default()) else {
        return false;
    };
    let mut tail: Vec<&str> = parts.collect();
    let Some(last) = tail.pop() else {
        return rest.is_empty();
    };
    for part in tail {
        match rest.find(part) {
            Some(i) => rest = &rest[i + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// Nazwa bez numerów wersji i znaków: `Chatpane_3.6.0_lin_x64` → `chatpanelinx64`.
fn skeleton(name: &str) -> String {
    let stem = name
        .strip_suffix(".AppImage")
        .or_else(|| name.strip_suffix(".appimage"))
        .unwrap_or(name);
    stem.to_ascii_lowercase()
        .replace("x86_64", "")
        .split(['-', '_', ' '])
        .filter(|w| {
            let arch = ["x64", "amd64", "linux", "linux64", "lin", "anylinux"].contains(w);
            let w = w.trim_start_matches('v');
            let version = w.starts_with(|c: char| c.is_ascii_digit()) && w.contains('.');
            let hash = w.len() >= 7 && w.chars().all(|c| c.is_ascii_hexdigit());
            !(arch || version || hash || w.chars().all(|c| c.is_ascii_digit()))
        })
        .collect::<String>()
}

/// Pierwszy numer wersji w nazwie (`1.4.4`, `v0.0.43`), liczbami.
fn version_of(name: &str) -> Vec<u64> {
    name.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .map(|t| t.trim_matches('.'))
        .find(|t| t.contains('.'))
        .map(|t| t.split('.').filter_map(|n| n.parse().ok()).collect())
        .unwrap_or_default()
}

/// Czy `remote` to coś nowszego niż `local`. Bez numerów wersji decyduje suma kontrolna,
/// którą sprawdza się wcześniej.
fn not_older(local: &str, remote: &str) -> bool {
    let (l, r) = (version_of(local), version_of(remote));
    l.is_empty() || r.is_empty() || r >= l
}

/// Repozytorium ze skryptu instalacyjnego AM: pierwszy adres wydań na GitHubie.
pub fn repo_in_script(script: &str) -> Option<String> {
    let after = |marker: &str| {
        script.split(marker).skip(1).find_map(|rest| {
            let path: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || "-_./".contains(*c))
                .collect();
            let mut parts = path.split('/');
            let (owner, repo, third) = (parts.next()?, parts.next()?, parts.next()?);
            (third == "releases" && !owner.eq_ignore_ascii_case("ivan-hc"))
                .then(|| valid_repo(&format!("{owner}/{repo}")))
                .flatten()
        })
    };
    after("api.github.com/repos/").or_else(|| after("github.com/"))
}

fn fetch(url: &str) -> Result<String, String> {
    let out = Command::new("curl")
        .args(["-fsSL", "--proto", "=https", "--max-time", "25", url])
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err(if String::from_utf8_lossy(&out.stderr).contains("403") {
            "GitHub chwilowo odmawia (limit zapytań), spróbuj za godzinę".into()
        } else {
            "nie udało się połączyć".into()
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn cached(url: &str) -> Result<String, String> {
    crate::net::cached(&crate::net::responses()?, url, || fetch(url))
}

fn state_file(home: &Path) -> PathBuf {
    home.join(".local/state/lpm/appimage.json")
}

fn load_state(home: &Path) -> Map<String, Value> {
    fs::read_to_string(state_file(home))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn remember(home: &Path, id: &str, key: &str, value: &str) -> Result<(), String> {
    let mut state = load_state(home);
    let entry = state.entry(id).or_insert_with(|| json!({}));
    entry[key] = Value::from(value);
    let file = state_file(home);
    fs::create_dir_all(file.parent().ok_or("zła ścieżka")?).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(&state).map_err(|e| e.to_string())?;
    fs::write(file, text).map_err(|e| e.to_string())
}

fn hash_of(path: &Path, tool: &str) -> Option<String> {
    let out = Command::new(tool).arg(path).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    Some(text.split_whitespace().next()?.to_ascii_lowercase())
}

/// Plik z wydania pasujący do wzoru; bez wzoru (spis AM, źródło ręczne) do naszej nazwy.
fn pick<'a>(assets: &'a [Value], pattern: &str, current: &str) -> Option<&'a Value> {
    let wanted = skeleton(current);
    let mut found: Vec<&Value> = assets
        .iter()
        .filter(|a| {
            let name = a["name"].as_str().unwrap_or_default();
            if !name.to_ascii_lowercase().ends_with(".appimage") {
                return false;
            }
            if pattern.is_empty() {
                skeleton(name) == wanted
            } else {
                matches(pattern, name)
            }
        })
        .collect();
    found.sort_by_key(|a| {
        let name = a["name"].as_str().unwrap_or_default();
        (skeleton(name) != wanted, std::cmp::Reverse(version_of(name)))
    });
    found.first().copied()
}

fn check_one(paths: &Paths, home: &Path, id: &str) -> Status {
    let file = paths.file(id);
    let state = load_state(home);
    let saved = |key: &str| state.get(id).and_then(|e| e[key].as_str());
    // Nazwa pliku z wydania, który mamy; na początku to nazwa, pod jaką go zainstalowano.
    let current = saved("asset").map_or_else(|| format!("{id}.AppImage"), str::to_string);
    let mut status = Status {
        id: id.to_string(),
        name: appimage::short_name(id),
        origin: None,
        current: current.clone(),
        available: None,
        size: 0,
        url: String::new(),
        checksum: None,
        unsure: false,
        error: None,
    };
    let chosen = saved("repo").and_then(valid_repo).map(|repo| Origin::GitHub {
        repo,
        tag: "latest".into(),
        pattern: String::new(),
    });
    status.origin = chosen.or_else(|| embedded_info(&file).and_then(|i| parse_info(&i)));
    // Ze spisu AM tylko zgadujemy (po nazwie), więc takiemu źródłu ufamy mniej.
    let guessed = status.origin.is_none();
    if guessed {
        status.origin = (|| {
            let script = fetch(&format!(
                "https://raw.githubusercontent.com/ivan-hc/AM/main/programs/x86_64/{}",
                status.name
            ))
            .ok()?;
            repo_in_script(&script).map(|repo| Origin::GitHub {
                repo,
                tag: "latest".into(),
                pattern: String::new(),
            })
        })();
    }
    let result = match status.origin.clone() {
        None => Ok(()),
        Some(Origin::GitHub { repo, tag, pattern }) => {
            github(&mut status, &file, &repo, &tag, &pattern)
        }
        Some(Origin::Zsync(url)) => zsync(&mut status, &file, &url),
    };
    match (guessed, result) {
        // Zgadnięte repozytorium bez pasującego pliku to po prostu brak źródła.
        (true, Err(_)) => status.origin = None,
        // Bez numeru wersji nie da się sprawdzić, czy to ten sam program.
        (true, Ok(()))
            if status.available.is_some() && version_of(&status.current).is_empty() =>
        {
            status.available = None;
            status.unsure = true;
        }
        (_, result) => status.error = result.err(),
    }
    status
}

fn github(
    status: &mut Status,
    file: &Path,
    repo: &str,
    tag: &str,
    pattern: &str,
) -> Result<(), String> {
    let api = format!("https://api.github.com/repos/{repo}/releases");
    let url = if tag == "latest" || tag.is_empty() {
        format!("{api}/latest")
    } else {
        format!("{api}/tags/{tag}")
    };
    let release: Value =
        serde_json::from_str(&cached(&url)?).map_err(|_| "zła odpowiedź GitHuba")?;
    let assets = release["assets"].as_array().ok_or("wydanie bez plików")?;
    let asset = pick(assets, pattern, &status.current)
        .ok_or("w najnowszym wydaniu nie ma pasującego pliku AppImage")?;
    let name = asset["name"].as_str().unwrap_or_default().to_string();
    let sha = asset["digest"]
        .as_str()
        .and_then(|d| d.strip_prefix("sha256:"))
        .map(str::to_ascii_lowercase);
    let same = match &sha {
        Some(sha) => hash_of(file, "sha256sum").as_ref() == Some(sha),
        None => name == status.current,
    };
    if !same && not_older(&status.current, &name) {
        status.size = asset["size"].as_u64().unwrap_or(0);
        status.url = asset["browser_download_url"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        status.checksum = sha.map(|s| ("sha256sum", s));
        status.available = Some(name);
    }
    Ok(())
}

fn zsync(status: &mut Status, file: &Path, url: &str) -> Result<(), String> {
    // Nagłówek pliku .zsync to tekst zakończony pustym wierszem; dalej są dane binarne.
    let body = fetch(url)?;
    let header = body.split("\n\n").next().unwrap_or_default();
    let value = |key: &str| {
        header
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .map(str::trim)
    };
    let sha = value("SHA-1:")
        .ok_or("zły plik zsync")?
        .to_ascii_lowercase();
    let target = value("URL:").ok_or("zły plik zsync")?;
    if hash_of(file, "sha1sum").as_ref() == Some(&sha) {
        return Ok(());
    }
    status.url = if target.starts_with("https://") {
        target.to_string()
    } else {
        let base = url.rsplit_once('/').map_or(url, |(base, _)| base);
        format!("{base}/{target}")
    };
    status.size = value("Length:").and_then(|l| l.parse().ok()).unwrap_or(0);
    status.checksum = Some(("sha1sum", sha));
    status.available = Some(value("Filename:").unwrap_or(target).to_string());
    Ok(())
}

/// Sprawdza wszystkie AppImage z `~/Applications`.
pub fn check(home: &Path) -> Vec<Status> {
    let mut ids = appimage::installed();
    ids.sort_by_key(|i| i.to_lowercase());
    let jobs: Vec<_> = ids
        .into_iter()
        .map(|id| {
            let home = home.to_path_buf();
            std::thread::spawn(move || check_one(&Paths::under(&home), &home, &id))
        })
        .collect();
    jobs.into_iter().filter_map(|j| j.join().ok()).collect()
}

fn previous(home: &Path, id: &str) -> PathBuf {
    home.join(".local/share/lpm/appimage-old")
        .join(format!("{id}.AppImage"))
}

/// Pobiera nową wersję, sprawdza ją i podmienia plik. Poprzednia zostaje do cofnięcia.
pub fn apply(home: &Path, status: &Status) -> Result<(), String> {
    let new = status.available.as_deref().ok_or("nie ma nowej wersji")?;
    let paths = Paths::under(home);
    let target = paths.file(&status.id);
    let part = paths.apps.join(format!(".{}.pobieranie", status.id));
    let done = Command::new("curl")
        .args(["-fsSL", "--proto", "=https", "--retry", "2", "-o"])
        .arg(&part)
        .arg(&status.url)
        .status()
        .map_err(|e| format!("curl: {e}"))?;
    let verify = || -> Result<(), String> {
        if !done.success() {
            return Err("nie udało się pobrać".into());
        }
        if let Some((tool, sum)) = &status.checksum
            && hash_of(&part, tool).as_ref() != Some(sum)
        {
            return Err("zła suma kontrolna pobranego pliku".into());
        }
        let mut magic = [0u8; 4];
        fs::File::open(&part)
            .and_then(|mut f| f.read_exact(&mut magic))
            .map_err(|e| e.to_string())?;
        if magic != *b"\x7fELF" {
            return Err("pobrany plik to nie AppImage".into());
        }
        Ok(())
    };
    if let Err(e) = verify() {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    let old = previous(home, &status.id);
    fs::create_dir_all(old.parent().ok_or("zła ścieżka")?).map_err(|e| e.to_string())?;
    fs::set_permissions(&part, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    fs::copy(&target, &old).map_err(|e| format!("kopia poprzedniej wersji: {e}"))?;
    // `rename` podmienia plik jednym ruchem; uruchomiony program działa dalej na starym.
    fs::rename(&part, &target).map_err(|e| e.to_string())?;
    remember(home, &status.id, "previous", &status.current)?;
    remember(home, &status.id, "asset", new)
}

/// Przywraca poprzednią wersję.
pub fn rollback(home: &Path, id: &str) -> Result<(), String> {
    let old = previous(home, id);
    if !old.is_file() {
        return Err(format!("nie ma poprzedniej wersji „{id}”"));
    }
    let target = Paths::under(home).file(id);
    fs::rename(&old, &target).map_err(|e| e.to_string())?;
    let was = load_state(home)
        .get(id)
        .and_then(|e| e["previous"].as_str().map(str::to_string));
    match was {
        Some(asset) => remember(home, id, "asset", &asset),
        None => Ok(()),
    }
}

/// Zapamiętuje repozytorium wskazane przez użytkownika.
pub fn set_source(home: &Path, id: &str, repo: &str) -> Result<(), String> {
    let repo = valid_repo(repo).ok_or("podaj repozytorium jako autor/nazwa")?;
    remember(home, id, "repo", &repo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_update_information() {
        assert_eq!(
            parse_info("gh-releases-zsync|probonopd|FreeCAD|latest|FreeCAD*x86_64.AppImage.zsync"),
            Some(Origin::GitHub {
                repo: "probonopd/FreeCAD".into(),
                tag: "latest".into(),
                pattern: "FreeCAD*x86_64.AppImage".into()
            })
        );
        assert_eq!(parse_info("zsync|http://example.com/a.zsync"), None);
        assert_eq!(parse_info("gh-releases-zsync|a/..|b|latest|x"), None);
    }

    #[test]
    fn finds_the_section_in_an_elf_file() {
        let info = b"zsync|https://example.com/a.zsync\0";
        let names = b"\0.upd_info\0.shstrtab\0";
        let mut elf = vec![0u8; 64];
        elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
        let info_at = elf.len() as u64;
        elf.extend_from_slice(info);
        let names_at = elf.len() as u64;
        elf.extend_from_slice(names);
        let table = elf.len() as u64;
        for (name, offset, size) in [
            (0u32, 0u64, 0u64),
            (1, info_at, info.len() as u64),
            (11, names_at, names.len() as u64),
        ] {
            let mut section = [0u8; 64];
            section[..4].copy_from_slice(&name.to_le_bytes());
            section[24..32].copy_from_slice(&offset.to_le_bytes());
            section[32..40].copy_from_slice(&size.to_le_bytes());
            elf.extend_from_slice(&section);
        }
        elf[40..48].copy_from_slice(&table.to_le_bytes());
        elf[58..60].copy_from_slice(&64u16.to_le_bytes());
        elf[60..62].copy_from_slice(&3u16.to_le_bytes());
        elf[62..64].copy_from_slice(&2u16.to_le_bytes());
        let file = std::env::temp_dir().join(format!("lpm-elf-{}", std::process::id()));
        fs::write(&file, elf).unwrap();
        assert_eq!(
            embedded_info(&file).as_deref(),
            Some("zsync|https://example.com/a.zsync")
        );
        fs::remove_file(file).unwrap();
    }

    #[test]
    fn picks_only_a_matching_newer_file() {
        let asset = |n: &str| json!({ "name": n });
        let assets = [
            asset("Chatpane_3.7.0_lin_arm64.AppImage"),
            asset("Chatpane_3.7.0_lin_x64.AppImage"),
            asset("Chatpane_3.7.0.deb"),
        ];
        let found = pick(&assets, "", "Chatpane_3.6.0_lin_x64.AppImage").unwrap();
        assert_eq!(found["name"], "Chatpane_3.7.0_lin_x64.AppImage");
        // Inny program o podobnej nazwie nie przejdzie.
        assert!(pick(&assets, "", "Chat-1.0.AppImage").is_none());
        assert_eq!(
            skeleton("Antigravity-2.41.1-anylinux-x86_64.AppImage"),
            skeleton("Antigravity.AppImage")
        );
        assert_ne!(
            skeleton("Antigravity-2.41.1-anylinux-aarch64.AppImage"),
            skeleton("Antigravity.AppImage")
        );
        assert!(matches("omp-*.AppImage", "omp-1.5.0.AppImage"));
        assert!(!matches("omp-*-arm.AppImage", "omp-1.5.0.AppImage"));
        assert!(not_older("omp-1.4.4", "omp-1.10.0"));
        assert!(!not_older("omp-2.0.0", "omp-1.10.0"));
    }

    #[test]
    fn takes_the_repository_from_an_install_script() {
        let script = "#!/bin/sh\n# https://github.com/ivan-hc/AM\n\
            version=$(curl -Ls https://api.github.com/repos/RPCS3/rpcs3-binaries-linux/releases)\n";
        assert_eq!(
            repo_in_script(script).as_deref(),
            Some("RPCS3/rpcs3-binaries-linux")
        );
        assert_eq!(repo_in_script("echo nic"), None);
    }
}
