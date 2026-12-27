//! Lista pakietów Ubuntu 26.04 (main i universe) z archive.ubuntu.com, ok. 22 MB.
//! Pobierana przy pierwszym wyszukiwaniu, odświeżana po tygodniu.

use crate::index::{self, Entry};
use crate::net;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

const MIRROR: &str = "https://archive.ubuntu.com/ubuntu/dists";
/// Aktualizacje po wydaniu, żeby nowsze wersje nadpisały starsze.
const SUITES: [&str; 2] = ["resolute", "resolute-updates"];
const PARTS: [&str; 2] = ["main", "universe"];
const FILE: &str = "ubuntu-26.04.tsv";

static LOADED: Mutex<Option<Arc<Vec<Entry>>>> = Mutex::new(None);

pub fn load() -> Result<Arc<Vec<Entry>>, String> {
    let mut loaded = LOADED.lock().map_err(|_| "indeks uszkodzony")?;
    if let Some(entries) = loaded.as_ref() {
        return Ok(entries.clone());
    }
    let dir = index::cache_dir()?;
    let entries = Arc::new(index::cached(&dir.join(FILE), download)?);
    *loaded = Some(entries.clone());
    Ok(entries)
}

/// Po `lpm refresh`: pobiera od nowa, jeśli listy już kiedyś używano.
pub fn refresh() -> Result<(), String> {
    let file = index::cache_dir()?.join(FILE);
    if file.exists() {
        index::save(&file, &download()?)?;
        *LOADED.lock().map_err(|_| "indeks uszkodzony")? = None;
    }
    Ok(())
}

/// W tle: tylko gdy lista jest i się zestarzała.
pub fn refresh_stale(dir: &Path) {
    let file = dir.join(FILE);
    if file.exists()
        && !index::is_fresh(&file)
        && let Ok(entries) = download()
    {
        let _ = index::save(&file, &entries);
    }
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

fn download() -> Result<Vec<Entry>, String> {
    type Job = Box<dyn FnOnce() -> Result<Vec<std::path::PathBuf>, String> + Send>;
    let jobs: Vec<Job> = SUITES
        .iter()
        .map(|&suite| {
            Box::new(move || {
                let release = index::output(index::curl().arg(format!("{MIRROR}/{suite}/Release")))?;
                let release = String::from_utf8_lossy(&release);
                type Part = Box<dyn FnOnce() -> Result<std::path::PathBuf, String> + Send>;
                let parts: Vec<Part> = PARTS
                    .iter()
                    .map(|part| {
                        let path = format!("{part}/binary-amd64/Packages.gz");
                        let sum = checksum(&release, &path).map(str::to_string);
                        Box::new(move || {
                            let sum = sum.ok_or("nieznany format pliku Release")?;
                            net::fetch_checked(&format!("{MIRROR}/{suite}/{path}"), &sum)
                        }) as Part
                    })
                    .collect();
                net::together(parts)
            }) as Job
        })
        .collect();
    let mut packages = BTreeMap::new();
    // w kolejności z `SUITES`: późniejsze nadpisują wcześniejsze
    for file in net::together(jobs)?.into_iter().flatten() {
        read_packed(&file, &mut packages)?;
    }
    Ok(packages.into_values().collect())
}

fn read_packed(file: &Path, packages: &mut BTreeMap<String, Entry>) -> Result<(), String> {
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
