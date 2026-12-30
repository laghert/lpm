//! Prawdziwe wyszukiwanie, tylko do odczytu: Flatpak, rpm i AUR.
//! Każde źródło działa w osobnym wątku i odsyła wyniki, gdy je ma.

use crate::demo::{Package, Source, Variant};
use crate::flathub;
use crate::index;
use crate::net;
use crate::ubuntu;
use std::process::Command;
use std::sync::mpsc::Sender;

/// Krótsze zapytania pasują do prawie wszystkiego, a AUR je odrzuca.
pub const MIN_QUERY: usize = 2;
const LIMIT: usize = 50;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Backend {
    Rpm,
    Flatpak,
    Snap,
    Ubuntu,
    Pacman,
    Aur,
}

pub const BACKENDS: [Backend; 6] = [
    Backend::Rpm,
    Backend::Flatpak,
    Backend::Snap,
    Backend::Ubuntu,
    Backend::Pacman,
    Backend::Aur,
];

impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Backend::Rpm => "rpm",
            Backend::Flatpak => "flatpak",
            Backend::Snap => "snap",
            Backend::Ubuntu => "ubuntu",
            Backend::Pacman => "pacman",
            Backend::Aur => "aur",
        }
    }

    pub fn search(self, query: &str) -> Result<Vec<Hit>, String> {
        match self {
            Backend::Rpm => rpm(query),
            Backend::Flatpak => flatpak(query),
            Backend::Snap => snap(query),
            Backend::Ubuntu => ubuntu_search(query),
            Backend::Pacman => pacman(query),
            Backend::Aur => aur(query),
        }
    }
}

/// Jeden pakiet z jednego źródła.
#[derive(Debug, PartialEq)]
pub struct Hit {
    pub name: String,
    pub summary: String,
    pub popularity: f32,
    pub variant: Variant,
}

pub struct Reply {
    pub generation: u64,
    pub backend: Backend,
    pub result: Result<Vec<Hit>, String>,
}

pub fn spawn(query: &str, generation: u64, tx: &Sender<Reply>) {
    for backend in BACKENDS {
        let (query, tx) = (query.to_string(), tx.clone());
        std::thread::spawn(move || {
            let result = backend.search(&query);
            // odbiorca mógł już się zamknąć
            let _ = tx.send(Reply {
                generation,
                backend,
                result,
            });
        });
    }
}

/// Uruchamia program bez powłoki, więc zapytanie nie może nic „dopisać” do polecenia.
fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| match e.kind() {
            // PermissionDenied: tak też wygląda brak programu, gdy w PATH jest katalog bez dostępu
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => {
                format!("brak programu {program}")
            }
            _ => e.to_string(),
        })?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.lines().next().unwrap_or("błąd").to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn flatpak(query: &str) -> Result<Vec<Hit>, String> {
    // własny indeks jest wielokrotnie szybszy; `flatpak search` zostaje na wypadek braku katalogów
    if let Ok(apps) = flathub::load()
        && !apps.is_empty()
    {
        return Ok(flathub::search(&apps, query, LIMIT)
            .into_iter()
            .map(|a| {
                let mut variant = Variant::new(Source::Flatpak, &a.id, &a.version, 0);
                variant.remote = a.remote.clone();
                Hit {
                    name: a.name.clone(),
                    summary: a.summary.clone(),
                    popularity: 0.0,
                    variant,
                }
            })
            .collect());
    }
    let out = run(
        "flatpak",
        &[
            "search",
            "--columns=name,description,application,version,remotes",
            "--",
            query,
        ],
    )?;
    Ok(parse_flatpak(&out))
}

fn parse_flatpak(out: &str) -> Vec<Hit> {
    out.lines()
        .filter_map(|line| {
            let mut c = line.split('\t');
            let (name, summary, id, version, remotes) =
                (c.next()?, c.next()?, c.next()?, c.next()?, c.next()?);
            let remote = remotes
                .split(',')
                .find(|r| *r == "flathub")
                .or_else(|| remotes.split(',').next())?;
            let mut variant = Variant::new(Source::Flatpak, id, version, 0);
            variant.remote = remote.to_string();
            Some(Hit {
                name: name.to_string(),
                summary: summary.to_string(),
                popularity: 0.0,
                variant,
            })
        })
        .take(LIMIT)
        .collect()
}

fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn curl(url: &str) -> Result<String, String> {
    fetch(url, &[])
}

/// Odpowiedź wyszukiwarki; to samo pytanie przez kilka minut nie idzie drugi raz do sieci.
fn fetch(url: &str, headers: &[&str]) -> Result<String, String> {
    net::cached(&net::responses()?, url, || {
        let mut args = vec![
            "--silent",
            "--show-error",
            "--compressed",
            "--max-time",
            "10",
            "--proto",
            "=https",
        ];
        headers.iter().for_each(|h| args.extend(["-H", *h]));
        args.push(url);
        run("curl", &args)
    })
}

pub fn aur(query: &str) -> Result<Vec<Hit>, String> {
    parse_aur(&curl(&format!(
        "https://aur.archlinux.org/rpc/v5/search/{}?by=name",
        percent_encode(query)
    ))?)
}

fn parse_aur(json: &str) -> Result<Vec<Hit>, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|_| "zła odpowiedź serwera".to_string())?;
    if let Some(error) = value["error"].as_str() {
        return Err(error.to_string());
    }
    let results = value["results"].as_array().ok_or("zła odpowiedź serwera")?;
    let mut hits: Vec<Hit> = results
        .iter()
        .filter_map(|r| {
            let name = r["Name"].as_str()?;
            Some(Hit {
                name: name.to_string(),
                summary: r["Description"].as_str().unwrap_or("").to_string(),
                popularity: r["Popularity"].as_f64().unwrap_or(0.0) as f32,
                variant: Variant::new(Source::Aur, name, r["Version"].as_str().unwrap_or(""), 0),
            })
        })
        .collect();
    // po popularności; dokładną nazwę i tak stawia na górze ocena wyników
    hits.sort_by(|a, b| b.popularity.total_cmp(&a.popularity));
    hits.truncate(LIMIT);
    Ok(hits)
}

/// Lokalny `dnf` (tak jest na CrystalOS), a bez niego pobrana lista pakietów Fedory.
pub fn rpm(query: &str) -> Result<Vec<Hit>, String> {
    // znaki wzorców dnf nie mogą przejść z pola wyszukiwania
    let plain: String = query
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-_.+".contains(*c))
        .collect();
    if plain.len() < MIN_QUERY {
        return Ok(Vec::new());
    }
    let pattern = format!("*{plain}*");
    match run(
        "dnf",
        &[
            "-q",
            "repoquery",
            "--latest-limit=1",
            "--arch=x86_64,noarch",
            "--qf",
            "%{name}\t%{evr}\t%{installsize}\t%{summary}\n",
            &pattern,
        ],
    ) {
        Ok(out) => Ok(parse_dnf(&out, &plain)),
        Err(e) if e == "brak programu dnf" => from_index(&plain),
        Err(e) => Err(e),
    }
}

fn parse_dnf(out: &str, query: &str) -> Vec<Hit> {
    let mut hits: Vec<Hit> = out
        .lines()
        .filter_map(|line| {
            let mut c = line.splitn(4, '\t');
            let (name, version, size, summary) = (c.next()?, c.next()?, c.next()?, c.next()?);
            let mb = size
                .parse::<u64>()
                .map_or(0, |b| b.div_ceil(1 << 20) as u32);
            Some(Hit {
                name: name.to_string(),
                summary: summary.to_string(),
                popularity: 0.0,
                variant: Variant::new(Source::Ostree, name, version, mb),
            })
        })
        .collect();
    hits.sort_by_key(|h| (h.name != query, !h.name.starts_with(query), h.name.len()));
    hits.truncate(LIMIT);
    hits
}

fn from_index(query: &str) -> Result<Vec<Hit>, String> {
    let entries = index::load()?;
    Ok(index::search(&entries, query, LIMIT)
        .into_iter()
        .map(|e| Hit {
            name: e.name.clone(),
            summary: e.summary.clone(),
            popularity: 0.0,
            variant: Variant::new(Source::Ostree, &e.name, &e.version, e.size_mb),
        })
        .collect())
}

pub fn has_dnf() -> bool {
    run("dnf", &["--version"]).is_ok()
}

/// Bez `dnf` pobiera i wczytuje listę od razu po starcie, zanim ktoś coś wpisze.
pub fn warm_up() {
    std::thread::spawn(|| {
        if !has_dnf() {
            // błąd pokaże pierwsze wyszukiwanie
            let _ = index::load();
        }
    });
}

fn snap(query: &str) -> Result<Vec<Hit>, String> {
    let url = format!(
        "https://api.snapcraft.io/v2/snaps/find?q={}&fields=title,summary,version,confinement",
        percent_encode(query)
    );
    let body = fetch(&url, &["Snap-Device-Series: 16"])?;
    parse_snap(&body)
}

fn parse_snap(json: &str) -> Result<Vec<Hit>, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|_| "zła odpowiedź serwera".to_string())?;
    let results = value["results"].as_array().ok_or("zła odpowiedź serwera")?;
    Ok(results
        .iter()
        .filter_map(|r| {
            let name = r["name"].as_str()?;
            let version = r["revision"]["version"].as_str().unwrap_or("");
            let mut variant = Variant::new(Source::Snap, name, version, 0);
            variant.classic = r["revision"]["confinement"].as_str() == Some("classic");
            Some(Hit {
                name: name.to_string(),
                summary: r["snap"]["summary"].as_str().unwrap_or("").to_string(),
                popularity: 0.0,
                variant,
            })
        })
        .take(LIMIT)
        .collect())
}

fn indexed(entries: &[index::Entry], query: &str, source: Source) -> Vec<Hit> {
    index::search(entries, query, LIMIT)
        .into_iter()
        .map(|e| Hit {
            name: e.name.clone(),
            summary: e.summary.clone(),
            popularity: 0.0,
            variant: Variant::new(source, &e.name, &e.version, e.size_mb),
        })
        .collect()
}

fn ubuntu_search(query: &str) -> Result<Vec<Hit>, String> {
    Ok(indexed(&ubuntu::load()?, query, Source::Deb))
}

/// Na Archu własna baza pacmana, gdzie indziej wyszukiwarka archlinux.org.
fn pacman(query: &str) -> Result<Vec<Hit>, String> {
    // pacman -Ss przyjmuje wyrażenia regularne, więc tylko zwykłe znaki
    let plain: String = query
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "-_".contains(*c))
        .collect();
    if plain.len() < MIN_QUERY || plain.starts_with('-') {
        return Ok(Vec::new());
    }
    let mut hits = if crate::backend::Env::detect().arch {
        // kod 1 i brak tekstu błędu to po prostu brak wyników
        match run("pacman", &["-Ss", "--", &plain]) {
            Ok(out) => parse_pacman(&out),
            Err(e) if e == "błąd" => Vec::new(),
            Err(e) => return Err(e),
        }
    } else {
        parse_arch_web(&curl(&format!(
            "https://archlinux.org/packages/search/json/?q={}",
            percent_encode(&plain)
        ))?)?
    };
    hits.sort_by_key(|h| (h.name != plain, !h.name.starts_with(&plain), h.name.len()));
    hits.dedup_by(|a, b| a.name == b.name);
    hits.truncate(LIMIT);
    Ok(hits)
}

fn parse_pacman(out: &str) -> Vec<Hit> {
    let mut hits: Vec<Hit> = Vec::new();
    let mut lines = out.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((_, rest)) = line.split_once('/') else {
            continue;
        };
        let mut c = rest.split_whitespace();
        let (Some(name), Some(version)) = (c.next(), c.next()) else {
            continue;
        };
        let summary = lines.next_if(|l| l.starts_with(' ')).map_or("", str::trim);
        // to samo z dwóch repozytoriów: zostaje pierwsze, czyli to, które wybrałby pacman
        if hits.iter().all(|h| h.name != name) {
            hits.push(Hit {
                name: name.to_string(),
                summary: summary.to_string(),
                popularity: 0.0,
                variant: Variant::new(Source::Arch, name, version, 0),
            });
        }
    }
    hits
}

fn parse_arch_web(json: &str) -> Result<Vec<Hit>, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|_| "zła odpowiedź serwera".to_string())?;
    let results = value["results"].as_array().ok_or("zła odpowiedź serwera")?;
    Ok(results
        .iter()
        .filter_map(|r| {
            let name = r["pkgname"].as_str()?;
            let version = format!(
                "{}-{}",
                r["pkgver"].as_str().unwrap_or(""),
                r["pkgrel"].as_str().unwrap_or("")
            );
            let mb = r["installed_size"]
                .as_u64()
                .map_or(0, |b| b.div_ceil(1 << 20) as u32);
            Some(Hit {
                name: name.to_string(),
                summary: r["pkgdesc"].as_str().unwrap_or("").to_string(),
                popularity: 0.0,
                variant: Variant::new(Source::Arch, name, &version, mb),
            })
        })
        .collect())
}

/// Łączy trafienia z różnych źródeł w programy o wspólnej nazwie.
pub fn merge(packages: &mut Vec<Package>, hits: Vec<Hit>) {
    for hit in hits {
        let key = hit.name.to_lowercase().replace(' ', "-");
        // dwa różne flatpaki o tej samej nazwie zostają osobno
        let found = packages
            .iter_mut()
            .find(|p| p.name == key && !p.variants.iter().any(|v| v.source == hit.variant.source));
        match found {
            Some(p) => {
                p.popularity = p.popularity.max(hit.popularity);
                p.variants.push(hit.variant);
                p.variants.sort_by_key(|v| v.source);
            }
            None => packages.push(Package {
                name: key,
                summary: hit.summary,
                variants: vec![hit.variant],
                installed: None,
                update: None,
                popularity: hit.popularity,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flatpak_lines() {
        let hits =
            parse_flatpak("VLC\tPlayer\torg.videolan.VLC\t3.0.24\tcordial,flathub\nbroken line\n");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].variant.id, "org.videolan.VLC");
        assert_eq!(hits[0].variant.remote, "flathub");
    }

    #[test]
    fn aur_results_and_errors() {
        let json = r#"{"results":[{"Name":"a","Version":"1","Popularity":0.1,"Description":null},{"Name":"b","Version":"2","Popularity":3.0}]}"#;
        let hits = parse_aur(json).unwrap();
        assert_eq!(hits[0].name, "b");
        assert_eq!(
            parse_aur(r#"{"error":"Too many package results.","results":[]}"#).unwrap_err(),
            "Too many package results."
        );
        assert!(parse_aur("<html>").is_err());
    }

    #[test]
    fn dnf_lines_put_exact_name_first() {
        let hits = parse_dnf(
            "htop-doc\t1-1\t10\tDocs\nhtop\t3.5-1\t2097152\tViewer\n",
            "htop",
        );
        assert_eq!(hits[0].name, "htop");
        assert_eq!(hits[0].variant.size_mb, 2);
    }

    #[test]
    fn same_name_merges_with_flatpak_first() {
        let mut packages = Vec::new();
        let hit = |source| Hit {
            name: "VLC".into(),
            summary: String::new(),
            popularity: 0.0,
            variant: Variant::new(source, "vlc", "1", 0),
        };
        merge(&mut packages, vec![hit(Source::Ostree)]);
        merge(&mut packages, vec![hit(Source::Flatpak)]);
        assert_eq!(packages.len(), 1);
        assert_eq!(packages[0].variants[0].source, Source::Flatpak);
    }

    #[test]
    fn pacman_and_snap_output() {
        let hits = parse_pacman(
            "cachyos/htop 3.5-1.1 [installed]\n    Viewer\nextra/htop 3.5-1\n    Viewer\n",
        );
        assert_eq!(hits.len(), 1);
        assert_eq!(
            (hits[0].variant.version.as_str(), hits[0].summary.as_str()),
            ("3.5-1.1", "Viewer")
        );
        let snap = r#"{"results":[{"name":"code","revision":{"confinement":"classic","version":"1"},"snap":{"summary":"Editor"}}]}"#;
        assert!(parse_snap(snap).unwrap()[0].variant.classic);
    }

    #[test]
    fn query_cannot_add_url_parts() {
        assert_eq!(percent_encode("a b?by=x/"), "a%20b%3Fby%3Dx%2F");
    }
}
