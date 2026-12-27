//! Pobieranie z sieci: krótka pamięć odpowiedzi wyszukiwarek i pliki list sprawdzane sumą.

use crate::index::{cache_dir, curl, output};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Jak długo odpowiedź wyszukiwarki jest jeszcze aktualna.
const TTL: Duration = Duration::from_secs(10 * 60);

fn younger(path: &Path, age: Duration) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|e| e < age))
}

/// Odpowiedź JSON spod `key`: z pamięci, jeśli świeża, inaczej z `fetch`.
pub fn cached(
    dir: &Path,
    key: &str,
    fetch: impl FnOnce() -> Result<String, String>,
) -> Result<String, String> {
    let mut hash = DefaultHasher::new();
    key.hash(&mut hash);
    let file = dir.join(format!("{:016x}.json", hash.finish()));
    // pierwszy wiersz to klucz, żeby zbieg skrótów nie podał cudzej odpowiedzi
    if younger(&file, TTL)
        && let Ok(text) = fs::read_to_string(&file)
        && let Some((head, body)) = text.split_once('\n')
        && head == key
    {
        return Ok(body.to_string());
    }
    let body = fetch()?;
    // strony z błędem serwera nie zapamiętujemy
    if body.trim_start().starts_with('{') && fs::create_dir_all(dir).is_ok() {
        let tmp = file.with_extension(format!("tmp-{}", std::process::id()));
        if fs::write(&tmp, format!("{key}\n{body}")).is_ok() {
            let _ = fs::rename(&tmp, &file);
        }
        forget_old(dir);
    }
    Ok(body)
}

fn forget_old(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if !younger(&entry.path(), TTL * 6) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Katalog pamięci odpowiedzi.
pub fn responses() -> Result<PathBuf, String> {
    Ok(cache_dir()?.join("http"))
}

fn matches(file: &Path, sum: &str) -> bool {
    output(Command::new("sha256sum").arg(file))
        .is_ok_and(|o| String::from_utf8_lossy(&o).starts_with(sum))
}

/// Plik listy o znanej sumie. Gdy już go mamy, nic nie pobieramy.
pub fn fetch_checked(url: &str, sum: &str) -> Result<PathBuf, String> {
    if sum.len() != 64 || !sum.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("zła suma kontrolna na liście pakietów".into());
    }
    let dir = cache_dir()?.join("lists");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(sum);
    if file.is_file() && matches(&file, sum) {
        // nadal potrzebny, więc nie pod nóż `prune_lists`
        if let Ok(f) = fs::File::options().write(true).open(&file) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
        return Ok(file);
    }
    let part = dir.join(format!("{sum}.part-{}", std::process::id()));
    let result = output(curl().arg("--output").arg(&part).arg(url)).and_then(|_| {
        if !matches(&part, sum) {
            return Err("suma kontrolna listy pakietów się nie zgadza".into());
        }
        fs::rename(&part, &file).map_err(|e| e.to_string())
    });
    let _ = fs::remove_file(&part);
    result.map(|()| file)
}

/// Usuwa listy, których nikt już nie wskazuje (nieużywane od miesiąca).
pub fn prune_lists() {
    let Ok(dir) = cache_dir().map(|d| d.join("lists")) else {
        return;
    };
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if !younger(&entry.path(), Duration::from_secs(30 * 24 * 3600)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Wszystkie zadania naraz; wyniki w kolejności zadań.
pub fn together<T: Send>(
    jobs: Vec<Box<dyn FnOnce() -> Result<T, String> + Send>>,
) -> Result<Vec<T>, String> {
    std::thread::scope(|scope| {
        let running: Vec<_> = jobs.into_iter().map(|job| scope.spawn(job)).collect();
        running
            .into_iter()
            .map(|t| t.join().map_err(|_| "przerwane pobieranie".to_string())?)
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_remembered_and_errors_are_not() {
        let dir = std::env::temp_dir().join(format!("lpm-net-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert!(cached(&dir, "a", || Err("brak sieci".into())).is_err());
        assert_eq!(cached(&dir, "a", || Ok("<html>".into())).unwrap(), "<html>");
        assert_eq!(cached(&dir, "a", || Ok("{1}".into())).unwrap(), "{1}");
        assert_eq!(
            cached(&dir, "a", || Err("brak sieci".into())).unwrap(),
            "{1}"
        );
        assert!(cached(&dir, "b", || Err("brak sieci".into())).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
