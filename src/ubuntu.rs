//! Lista pakietów Ubuntu 26.04 (main i universe) z archive.ubuntu.com, ok. 22 MB.
//! Pobierana przy pierwszym wyszukiwaniu, odświeżana po tygodniu.

use crate::index::{self, Entry};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

const MIRROR: &str = "https://archive.ubuntu.com/ubuntu/dists";
/// Aktualizacje po wydaniu, żeby nowsze wersje nadpisały starsze.
const SUITES: [&str; 2] = ["resolute", "resolute-updates"];
const PARTS: [&str; 2] = ["main", "universe"];

static LOADED: Mutex<Option<Arc<Vec<Entry>>>> = Mutex::new(None);

pub fn load() -> Result<Arc<Vec<Entry>>, String> {
    let mut loaded = LOADED.lock().map_err(|_| "indeks uszkodzony")?;
    if let Some(entries) = loaded.as_ref() {
        return Ok(entries.clone());
    }
    let dir = index::cache_dir()?;
    let entries = Arc::new(index::cached(&dir.join("ubuntu-26.04.tsv"), || {
        download(&dir)
    })?);
    *loaded = Some(entries.clone());
    Ok(entries)
}

/// Po `lpm refresh`: pobiera od nowa, jeśli listy już kiedyś używano.
pub fn refresh() -> Result<(), String> {
    let file = index::cache_dir()?.join("ubuntu-26.04.tsv");
    if file.exists() {
        fs::remove_file(&file).map_err(|e| e.to_string())?;
        *LOADED.lock().map_err(|_| "indeks uszkodzony")? = None;
        load()?;
    }
    Ok(())
}

/// Suma SHA-256 pliku z `Release`.
fn checksum<'a>(release: &'a str, path: &str) -> Option<&'a str> {
    release
        .split("\nSHA256:")
        .nth(1)?
        .lines()
        .skip(1)
        .take_while(|l| l.starts_with(' '))
        .find_map(|line| {
            let mut c = line.split_whitespace();
            let (sum, _size, name) = (c.next()?, c.next()?, c.next()?);
            (name == path).then_some(sum)
        })
}

fn download(dir: &Path) -> Result<Vec<Entry>, String> {
    let mut packages = BTreeMap::new();
    for suite in SUITES {
        let release = index::output(index::curl().arg(format!("{MIRROR}/{suite}/Release")))?;
        let release = String::from_utf8_lossy(&release);
        for part in PARTS {
            let path = format!("{part}/binary-amd64/Packages.gz");
            let sum = checksum(&release, &path).ok_or("nieznany format pliku Release")?;
            let file = dir.join(format!("ubuntu-{}.part", std::process::id()));
            let result = fetch(
                &format!("{MIRROR}/{suite}/{path}"),
                sum,
                &file,
                &mut packages,
            );
            let _ = fs::remove_file(&file);
            result?;
        }
    }
    Ok(packages.into_values().collect())
}

fn fetch(
    url: &str,
    sum: &str,
    file: &Path,
    packages: &mut BTreeMap<String, Entry>,
) -> Result<(), String> {
    index::output(index::curl().arg("--output").arg(file).arg(url))?;
    let actual = index::output(Command::new("sha256sum").arg(file))?;
    if !String::from_utf8_lossy(&actual).starts_with(sum) {
        return Err("suma kontrolna listy pakietów się nie zgadza".into());
    }
    let mut child = Command::new("gzip")
        .args(["-dcq", "--"])
        .arg(file)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("gzip: {e}"))?;
    parse(
        BufReader::new(child.stdout.take().ok_or("brak wyjścia z gzip")?),
        packages,
    );
    if !child.wait().map_err(|e| e.to_string())?.success() {
        return Err("nie udało się rozpakować listy".into());
    }
    Ok(())
}

fn parse(reader: impl BufRead, packages: &mut BTreeMap<String, Entry>) {
    let empty = || Entry {
        name: String::new(),
        version: String::new(),
        size_mb: 0,
        summary: String::new(),
    };
    let mut entry = empty();
    // pusty wiersz kończy pakiet; dokładamy go na końcu, gdyby go zabrakło
    for line in reader.lines().map_while(Result::ok).chain([String::new()]) {
        if let Some(v) = line.strip_prefix("Package: ") {
            entry.name = v.to_string();
        } else if let Some(v) = line.strip_prefix("Version: ") {
            entry.version = v.replace('\t', " ");
        } else if let Some(v) = line.strip_prefix("Installed-Size: ") {
            entry.size_mb = v.parse::<u64>().map_or(0, |kb| kb.div_ceil(1024) as u32);
        } else if let Some(v) = line.strip_prefix("Description: ") {
            entry.summary = v.replace('\t', " ");
        } else if line.is_empty() {
            let done = std::mem::replace(&mut entry, empty());
            if crate::backend::safe(&done.name) {
                packages.insert(done.name.clone(), done);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_packages_and_release() {
        let mut packages = BTreeMap::new();
        let text = "Package: htop\nVersion: 3.4\nInstalled-Size: 2048\nDescription: viewer\n more\n\nPackage: -x\n\nPackage: vim\nVersion: 9";
        parse(text.as_bytes(), &mut packages);
        assert_eq!(packages.keys().collect::<Vec<_>>(), ["htop", "vim"]);
        assert_eq!(packages["htop"].size_mb, 2);
        let release = "Origin: Ubuntu\nMD5Sum:\n aa 1 main/binary-amd64/Packages.gz\nSHA256:\n bb 1 main/binary-amd64/Packages.gz\nSHA512:\n cc 1 main/binary-amd64/Packages.gz\n";
        assert_eq!(
            checksum(release, "main/binary-amd64/Packages.gz"),
            Some("bb")
        );
    }
}
