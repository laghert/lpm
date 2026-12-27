//! Lista pakietów Fedory i RPM Fusion w pamięci podręcznej, dla komputerów bez `dnf`.
//! Pobierana z dl.fedoraproject.org (ok. 21 MB), odświeżana po tygodniu.

use crate::net;
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const FEDORA: &str = "45";
const FEDORA_MIRROR: &str = "https://dl.fedoraproject.org/pub/fedora/linux";
const FUSION_MIRROR: &str = "https://download1.rpmfusion.org";
/// Aktualizacje po wydaniu, żeby nowsze wersje nadpisały starsze. RPM Fusion: m.in. Steam i kodeki.
const REPOS: [(&str, &str); 6] = [
    (FEDORA_MIRROR, "releases/45/Everything/x86_64/os"),
    (FEDORA_MIRROR, "updates/45/Everything/x86_64"),
    (
        FUSION_MIRROR,
        "free/fedora/releases/45/Everything/x86_64/os",
    ),
    (FUSION_MIRROR, "free/fedora/updates/45/x86_64"),
    (
        FUSION_MIRROR,
        "nonfree/fedora/releases/45/Everything/x86_64/os",
    ),
    (FUSION_MIRROR, "nonfree/fedora/updates/45/x86_64"),
];
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

/// Czy właśnie trwa pobieranie (do komunikatu w interfejsie).
pub static DOWNLOADING: AtomicBool = AtomicBool::new(false);

static LOADED: Mutex<Option<Arc<Vec<Entry>>>> = Mutex::new(None);

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub version: String,
    pub size_mb: u32,
    pub summary: String,
}

pub fn cache_dir() -> Result<PathBuf, String> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .ok_or("brak katalogu domowego")?;
    Ok(base.join("lpm"))
}

fn fresh(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < MAX_AGE))
}

/// Wczytuje indeks, a gdy go nie ma, najpierw pobiera. Stary odświeża w tle.
/// Blokada sprawia, że kilka wyszukiwań naraz pobiera tylko raz.
pub fn load() -> Result<Arc<Vec<Entry>>, String> {
    let mut loaded = LOADED.lock().map_err(|_| "indeks uszkodzony")?;
    if let Some(entries) = loaded.as_ref() {
        return Ok(entries.clone());
    }
    let dir = cache_dir()?;
    let file = dir.join(format!("fedora-{FEDORA}-fusion.tsv"));
    if !file.exists() {
        DOWNLOADING.store(true, Ordering::Relaxed);
        let result = download(&dir, &file);
        DOWNLOADING.store(false, Ordering::Relaxed);
        result?;
    } else if !fresh(&file) {
        refresh_later();
    }
    let text = fs::read_to_string(&file).map_err(|e| e.to_string())?;
    let entries = Arc::new(text.lines().filter_map(from_line).collect::<Vec<_>>());
    *loaded = Some(entries.clone());
    Ok(entries)
}

/// Ukryte polecenie, którym lpm odświeża listy po cichu w osobnym procesie.
pub const BACKGROUND: &str = "__odswiez-listy";

/// Uruchamia odświeżanie, które przeżyje ten proces. Najwyżej jedno na raz.
fn refresh_later() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if cfg!(test) || STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let Ok(dir) = cache_dir() else { return };
    let lock = dir.join("refresh.lock");
    // blokada po przerwanym procesie przestaje się liczyć po kwadransie
    let stale = fs::metadata(&lock)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > Duration::from_secs(900)));
    if stale {
        let _ = fs::remove_file(&lock);
    }
    if fs::File::create_new(&lock).is_err() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else { return };
    let _ = Command::new(exe)
        .arg(BACKGROUND)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // osobna grupa: Ctrl+C w terminalu go nie przerwie
        .process_group(0)
        .spawn();
}

/// Praca tamtego procesu: tylko listy, które już są i się zestarzały.
pub fn refresh_stale() {
    let Ok(dir) = cache_dir() else { return };
    let fedora = dir.join(format!("fedora-{FEDORA}-fusion.tsv"));
    if fedora.exists() && !fresh(&fedora) {
        let _ = download(&dir, &fedora);
    }
    crate::ubuntu::refresh_stale(&dir);
    crate::net::prune_lists();
    let _ = fs::remove_file(dir.join("refresh.lock"));
}

pub fn is_fresh(path: &Path) -> bool {
    fresh(path)
}

/// Pobiera listę od nowa, także gdy jest świeża. Zwraca liczbę pakietów.
pub fn refresh() -> Result<usize, String> {
    let dir = cache_dir()?;
    download(&dir, &dir.join(format!("fedora-{FEDORA}-fusion.tsv")))?;
    *LOADED.lock().map_err(|_| "indeks uszkodzony")? = None;
    Ok(load()?.len())
}

/// Czyta listę z pliku, a gdy go nie ma, najpierw ją pobiera. Starą odświeża w tle.
pub fn cached(
    file: &Path,
    download: impl FnOnce() -> Result<Vec<Entry>, String>,
) -> Result<Vec<Entry>, String> {
    if !file.exists() {
        DOWNLOADING.store(true, Ordering::Relaxed);
        let result = download().and_then(|entries| save(file, &entries));
        DOWNLOADING.store(false, Ordering::Relaxed);
        result?;
    } else if !fresh(file) {
        refresh_later();
    }
    let text = fs::read_to_string(file).map_err(|e| e.to_string())?;
    Ok(text.lines().filter_map(from_line).collect())
}

pub fn save(target: &Path, entries: &[Entry]) -> Result<(), String> {
    if let Some(dir) = target.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = target.with_extension(format!("tmp-{}", std::process::id()));
    let mut out = BufWriter::new(fs::File::create(&tmp).map_err(|e| e.to_string())?);
    for e in entries {
        writeln!(
            out,
            "{}\t{}\t{}\t{}",
            e.name, e.version, e.size_mb, e.summary
        )
        .map_err(|e| e.to_string())?;
    }
    out.flush().map_err(|e| e.to_string())?;
    fs::rename(&tmp, target).map_err(|e| e.to_string())
}

fn from_line(line: &str) -> Option<Entry> {
    let mut c = line.splitn(4, '\t');
    Some(Entry {
        name: c.next()?.to_string(),
        version: c.next()?.to_string(),
        size_mb: c.next()?.parse().ok()?,
        summary: c.next()?.to_string(),
    })
}

pub fn output(command: &mut Command) -> Result<Vec<u8>, String> {
    let out = command
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{:?}: {e}", command.get_program()))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr)
            .lines()
            .next()
            .unwrap_or("błąd")
            .to_string());
    }
    Ok(out.stdout)
}

pub fn curl() -> Command {
    let mut c = Command::new("curl");
    c.args([
        "--silent",
        "--show-error",
        "--fail",
        "--location",
        "--proto",
        "=https",
        "--max-time",
        "600",
    ]);
    c
}

/// Z repomd.xml: ścieżka i suma SHA-256 pliku `primary`.
fn primary(repomd: &str) -> Option<(&str, &str)> {
    let block = repomd
        .split(r#"<data type="primary">"#)
        .nth(1)?
        .split("</data>")
        .next()?;
    let sum = block
        .split(r#"<checksum type="sha256">"#)
        .nth(1)?
        .split('<')
        .next()?;
    let href = block
        .split(r#"<location href=""#)
        .nth(1)?
        .split('"')
        .next()?;
    Some((href, sum))
}

fn download(dir: &Path, target: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    type Job = Box<dyn FnOnce() -> Result<(PathBuf, &'static str), String> + Send>;
    let jobs: Vec<Job> = REPOS
        .iter()
        .map(|&(mirror, repo)| Box::new(move || fetch_repo(mirror, repo)) as Job)
        .collect();
    let mut packages = BTreeMap::new();
    // rozpakowujemy po kolei, żeby aktualizacje nadpisały wydanie
    for (file, unpack) in net::together(jobs)? {
        read_packed(&file, unpack, &mut packages)?;
    }
    save(target, &packages.into_values().collect::<Vec<_>>())
}

/// Lista jednego repozytorium i program, którym ją rozpakować.
fn fetch_repo(mirror: &str, repo: &str) -> Result<(PathBuf, &'static str), String> {
    let repomd = output(curl().arg(format!("{mirror}/{repo}/repodata/repomd.xml")))?;
    let repomd = String::from_utf8_lossy(&repomd);
    let (href, sum) = primary(&repomd).ok_or("nieznany format repomd.xml")?;
    // Fedora pakuje listy zstd, RPM Fusion gzipem
    let unpack = if href.ends_with(".zst") {
        "zstd"
    } else if href.ends_with(".gz") {
        "gzip"
    } else {
        return Err(format!("nieobsługiwana kompresja: {href}"));
    };
    let file = net::fetch_checked(&format!("{mirror}/{repo}/{href}"), sum)?;
    Ok((file, unpack))
}

fn read_packed(
    file: &Path,
    unpack: &str,
    packages: &mut BTreeMap<String, Entry>,
) -> Result<(), String> {
    let mut child = Command::new(unpack)
        .args(["-dcq", "--"])
        .arg(file)
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{unpack}: {e}"))?;
    let stdout = child.stdout.take().ok_or("brak wyjścia z rozpakowywania")?;
    parse(BufReader::new(stdout), packages);
    if !child.wait().map_err(|e| e.to_string())?.success() {
        return Err("nie udało się rozpakować listy".into());
    }
    Ok(())
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
        .replace('\t', " ")
}

fn attr<'a>(line: &'a str, key: &str) -> &'a str {
    line.split(&format!(r#" {key}=""#))
        .nth(1)
        .and_then(|r| r.split('"').next())
        .unwrap_or("")
}

fn text(line: &str) -> &str {
    line.split_once('>')
        .and_then(|(_, rest)| rest.split_once('<'))
        .map_or("", |(t, _)| t)
}

/// createrepo pisze po jednym elemencie w wierszu, więc nie trzeba parsera XML.
fn parse(reader: impl BufRead, packages: &mut BTreeMap<String, Entry>) {
    let mut entry = Entry {
        name: String::new(),
        version: String::new(),
        size_mb: 0,
        summary: String::new(),
    };
    let mut arch = String::new();
    for line in reader.lines().map_while(Result::ok) {
        let line = line.trim_start();
        if line.starts_with("<name>") {
            entry.name = text(line).to_string();
        } else if line.starts_with("<arch>") {
            arch = text(line).to_string();
        } else if line.starts_with("<version ") {
            entry.version = format!("{}-{}", attr(line, "ver"), attr(line, "rel"));
        } else if line.starts_with("<summary>") {
            entry.summary = unescape(text(line));
        } else if line.starts_with("<size ") {
            entry.size_mb = attr(line, "installed")
                .parse::<u64>()
                .map_or(0, |b| b.div_ceil(1 << 20) as u32);
        } else if line.starts_with("</package>") {
            // nazwa trafia potem do polecenia, więc tylko znaki dozwolone w RPM
            let safe = !entry.name.is_empty()
                && !entry.name.starts_with('-')
                && entry
                    .name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c));
            if safe && (arch == "x86_64" || arch == "noarch") {
                packages.insert(entry.name.clone(), entry.clone());
            }
        }
    }
}

/// Fragment nazwy; najpierw dokładna, potem zaczynające się od zapytania, potem krótsze.
pub fn search<'a>(entries: &'a [Entry], query: &str, limit: usize) -> Vec<&'a Entry> {
    let q = query.to_lowercase();
    let mut found: Vec<(&Entry, String)> = entries
        .iter()
        .map(|e| (e, e.name.to_lowercase()))
        .filter(|(_, name)| name.contains(&q))
        .collect();
    found.sort_by_cached_key(|(_, name)| {
        (*name != q, !name.starts_with(&q), name.len(), name.clone())
    });
    found.into_iter().take(limit).map(|(e, _)| e).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<package type="rpm">
  <name>htop</name>
  <arch>x86_64</arch>
  <version epoch="0" ver="3.5.0" rel="1.fc45"/>
  <summary>Process &amp; viewer</summary>
  <size package="1" installed="2097152" archive="2"/>
    <rpm:entry name="ignored"/>
</package>
<package type="rpm">
  <name>htop32</name>
  <arch>i686</arch>
</package>
"#;

    #[test]
    fn parses_packages_and_skips_other_arches() {
        let mut packages = BTreeMap::new();
        parse(XML.as_bytes(), &mut packages);
        assert_eq!(packages.len(), 1);
        let htop = &packages["htop"];
        assert_eq!(
            (htop.version.as_str(), htop.size_mb, htop.summary.as_str()),
            ("3.5.0-1.fc45", 2, "Process & viewer")
        );
    }

    #[test]
    fn exact_then_prefix_then_inside() {
        let e = |name: &str| Entry {
            name: name.into(),
            version: "1".into(),
            size_mb: 0,
            summary: String::new(),
        };
        let all = [e("bashtop"), e("htop-doc"), e("htop")];
        let names: Vec<_> = search(&all, "htop", 10)
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(names, ["htop", "htop-doc", "bashtop"]);
        assert_eq!(search(&all, "top", 2).len(), 2);
    }

    #[test]
    fn repomd_primary() {
        let xml = r#"<data type="primary"><checksum type="sha256">abc</checksum><location href="repodata/abc-primary.xml.zst"/></data>"#;
        assert_eq!(primary(xml), Some(("repodata/abc-primary.xml.zst", "abc")));
    }
}
