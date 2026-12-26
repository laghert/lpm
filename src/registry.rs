//! Jeden rejestr programów zainstalowanych przez `lpm` (oraz przeniesionych z Amethystem).
//!
//! Plik: `$XDG_STATE_HOME/lpm/apps.json` (domyślnie `~/.local/state/lpm/apps.json`).
//! Przy pierwszym odczycie automatycznie przenosi wpisy ze starego rejestru
//! `~/.local/share/amethyst/apps.json` oraz `~/.local/state/lpm/installed.tsv`.
//! Stare pliki nie są usuwane ani nadpisywane.

use crate::demo::Source;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// Wpis w wspólnym rejestrze.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// Stabilny identyfikator, np. `deb-alpha`, `appimage-Tool`, `flatpak-org.gnome.Clocks`.
    pub id: String,
    /// Nazwa wyświetlana użytkownikowi.
    pub name: String,
    /// Źródło/rodzaj (`system`, `flatpak`, `snap`, `ubuntu`/`deb`, `rpm`, `pacman`/`arch`, `aur`, `appimage`, `exe`/`windows`).
    pub source: Source,
    /// Nazwa pakietu w kontenerze/systemie albo pełna ścieżka pliku AppImage/instalatora.
    pub package: String,
    /// Wpisy `.desktop` (w kontenerze albo na hoście dla AppImage).
    pub desktop_files: Vec<String>,
    /// Programy terminalowe wyeksportowane z kontenera.
    pub bins: Vec<String>,
    /// Nazwa kontenera distrobox (np. `amethyst-deb`, `lpm-deb`), jeśli program żyje w kontenerze.
    pub container: Option<String>,
    /// Poprzedni identyfikator z rejestru Amethystem (np. `deb-alpha`), jeśli przeniesiony.
    pub legacy_id: Option<String>,
}

impl Record {
    /// Krótki opis poleceń terminalowych (do wyświetlenia przy braku wpisu w menu).
    pub fn commands(&self) -> String {
        self.bins
            .iter()
            .filter_map(|b| b.rsplit('/').next())
            .take(4)
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Nazwa wpisu w menu na hoście (`distrobox-export` poprzedza nazwę nazwą kontenera).
    pub fn launcher(&self) -> Option<String> {
        if self.source == Source::Flatpak {
            return Some(format!("{}.desktop", self.package));
        }
        let first = self.desktop_files.first()?;
        let name = Path::new(first).file_name()?.to_str()?;
        match self.container.as_deref() {
            Some(container) if !first.starts_with('/') || first.starts_with("/usr/") => {
                Some(format!("{container}-{name}"))
            }
            _ => Some(name.to_string()),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "source": self.source.label(),
            "kind": kind_label(self.source),
            "package": self.package,
            "desktop_files": self.desktop_files,
            "bins": self.bins,
            "container": self.container,
            "legacy_id": self.legacy_id,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        let id = v["id"].as_str()?.to_string();
        let name = v["name"].as_str().unwrap_or(&id).to_string();
        let source_str = v["source"]
            .as_str()
            .or_else(|| v["kind"].as_str())
            .unwrap_or("");
        let source = parse_source(source_str)?;
        let package = v["package"].as_str().unwrap_or(&id).to_string();
        let desktop_files = string_array(&v["desktop_files"]);
        let bins = string_array(&v["bins"]);
        let container = v["container"].as_str().map(str::to_string);
        let legacy_id = v["legacy_id"].as_str().map(str::to_string);
        Some(Record {
            id,
            name,
            source,
            package,
            desktop_files,
            bins,
            container,
            legacy_id,
        })
    }

    fn from_amethyst_json(v: &Value) -> Option<Self> {
        let legacy_id = v["id"].as_str()?.to_string();
        let name = v["name"].as_str().unwrap_or(&legacy_id).to_string();
        let kind = v["kind"].as_str()?;
        let source = parse_source(kind)?;
        let package = v["package"].as_str().unwrap_or(&name).to_string();
        let desktop_files = string_array(&v["desktop_files"]);
        let bins = string_array(&v["bins"]);
        // Zachowujemy oryginalne nazwy kontenerów Amethystem, żeby nie zepsuć skrótów w menu.
        let container = match kind {
            "deb" => Some("amethyst-deb".to_string()),
            "rpm" => Some("amethyst-rpm".to_string()),
            "arch" | "aur" => Some("amethyst-arch".to_string()),
            _ => None,
        };
        Some(Record {
            id: legacy_id.clone(),
            name,
            source,
            package,
            desktop_files,
            bins,
            container,
            legacy_id: Some(legacy_id),
        })
    }
}

fn string_array(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

pub fn kind_label(source: Source) -> &'static str {
    match source {
        Source::Deb => "deb",
        Source::Rpm => "rpm",
        Source::Arch => "arch",
        Source::Aur => "aur",
        Source::AppImage => "appimage",
        Source::Windows => "windows",
        Source::Flatpak => "flatpak",
        Source::Snap => "snap",
        Source::Ostree => "system",
    }
}

pub fn parse_source(label: &str) -> Option<Source> {
    match label {
        "deb" | "ubuntu" => Some(Source::Deb),
        "rpm" | "fedora" => Some(Source::Rpm),
        "arch" | "pacman" => Some(Source::Arch),
        "aur" => Some(Source::Aur),
        "appimage" => Some(Source::AppImage),
        "windows" | "exe" | "msi" => Some(Source::Windows),
        "flatpak" => Some(Source::Flatpak),
        "snap" => Some(Source::Snap),
        "system" | "ostree" => Some(Source::Ostree),
        _ => Source::from_label(label),
    }
}

/// Ścieżki danych użytkownika. Możliwe do podstawienia w testach.
#[derive(Debug, Clone)]
pub struct RegistryPaths {
    pub home: PathBuf,
    pub state_dir: PathBuf,
}

impl RegistryPaths {
    #[cfg(test)]
    pub fn under(home: &Path) -> Self {
        RegistryPaths {
            home: home.to_path_buf(),
            state_dir: home.join(".local/state/lpm"),
        }
    }

    pub fn current() -> Option<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let state_base = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".local/state"));
        Some(RegistryPaths {
            home,
            state_dir: state_base.join("lpm"),
        })
    }

    pub fn apps_json(&self) -> PathBuf {
        self.state_dir.join("apps.json")
    }

    pub fn legacy_tsv(&self) -> PathBuf {
        self.state_dir.join("installed.tsv")
    }

    pub fn amethyst_json(&self) -> PathBuf {
        self.home.join(".local/share/amethyst/apps.json")
    }

    pub fn staging(&self) -> PathBuf {
        self.home.join(".cache/lpm/staging")
    }

    pub fn applications(&self) -> PathBuf {
        self.home.join(".local/share/applications")
    }

    pub fn icons(&self) -> PathBuf {
        self.home.join(".local/share/lpm/icons")
    }
}

/// Wynik jednorazowej migracji z Amethystem i starego `installed.tsv`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub migrated_amethyst: usize,
    pub migrated_tsv: usize,
    pub warnings: Vec<String>,
}

/// Stan wspólnego rejestru.
#[derive(Debug, Default, Clone)]
pub struct Registry {
    pub apps: Vec<Record>,
    /// Wpisy ze starych rejestrów, które już przeniesiono: usunięty program nie może wrócić.
    pub seen: BTreeSet<String>,
}

impl Registry {
    /// Wczytuje rejestr bez migracji. Uszkodzony plik zwraca błąd i nie jest nadpisywany.
    pub fn load_raw(path: &Path) -> Result<Self, String> {
        let text = match fs::read_to_string(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("{}: {e}", path.display())),
            Ok(s) => s,
        };
        let value: Value = serde_json::from_str(&text)
            .map_err(|e| format!("uszkodzony rejestr {}: {e}", path.display()))?;
        let apps = value["apps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Record::from_json)
            .collect();
        Ok(Registry {
            apps,
            seen: string_array(&value["seen"]).into_iter().collect(),
        })
    }

    /// Zapisuje rejestr atomowo (plik tymczasowy + `rename`).
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let dir = path.parent().ok_or("rejestr bez katalogu")?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let payload = json!({
            "version": 1,
            "seen": self.seen,
            "apps": self.apps.iter().map(Record::to_json).collect::<Vec<_>>(),
        });
        let text = serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())?;
        let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
        fs::write(&tmp, text)
            .and_then(|()| fs::rename(&tmp, path))
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn put(&mut self, rec: Record) {
        self.apps.retain(|a| {
            !(a.id == rec.id || (a.source == rec.source && a.package == rec.package))
        });
        // Najnowsze wpisy na początku, tak jak w dotychczasowym `history.rs`.
        self.apps.insert(0, rec);
    }

    #[cfg(test)]
    pub fn find(&self, id_or_pkg: &str) -> Option<&Record> {
        self.apps.iter().find(|a| {
            a.id == id_or_pkg
                || a.legacy_id.as_deref() == Some(id_or_pkg)
                || a.package == id_or_pkg
        })
    }

    pub fn used_containers(&self) -> Vec<String> {
        let mut names = Vec::new();
        for a in &self.apps {
            if let Some(c) = &a.container
                && !names.contains(c)
            {
                names.push(c.clone());
            }
        }
        names
    }
}

/// Przenosi dane z `~/.local/share/amethyst/apps.json` i `installed.tsv` do `apps.json`.
/// Bezpieczne do wielokrotnego wywoływania: nie duplikuje wpisów i nie kasuje źródeł.
pub fn migrate(paths: &RegistryPaths) -> Result<MigrationReport, String> {
    migrate_on(paths, crate::backend::Env::detect().arch)
}

/// `arch_host`: na Archu pakiety pacmana z `installed.tsv` są w systemie, nie w kontenerze.
fn migrate_on(paths: &RegistryPaths, arch_host: bool) -> Result<MigrationReport, String> {
    let target = paths.apps_json();
    let mut reg = Registry::load_raw(&target)?;
    let mut report = MigrationReport::default();
    let mut changed = false;

    // 1. Rejestr Amethystem.
    let amethyst_path = paths.amethyst_json();
    if amethyst_path.is_file() {
        match fs::read_to_string(&amethyst_path) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(val) => {
                    let mut present = BTreeSet::new();
                    for item in val["apps"].as_array().into_iter().flatten() {
                        let Some(rec) = Record::from_amethyst_json(item) else {
                            continue;
                        };
                        let key = format!("amethyst:{}", rec.id);
                        present.insert(key.clone());
                        if !reg.seen.insert(key) {
                            continue;
                        }
                        changed = true;
                        let already = reg.apps.iter().any(|a| {
                            a.legacy_id.as_deref() == Some(&rec.id)
                                || a.id == rec.id
                                || (a.source == rec.source && a.package == rec.package)
                        });
                        if !already {
                            reg.apps.push(rec);
                            report.migrated_amethyst += 1;
                        }
                    }
                    // Co Amethyst sam usunął, może potem dodać od nowa.
                    let before = reg.seen.len();
                    reg.seen
                        .retain(|k| !k.starts_with("amethyst:") || present.contains(k));
                    changed |= reg.seen.len() != before;
                }
                Err(e) => report
                    .warnings
                    .push(format!("uszkodzony {}: {e}", amethyst_path.display())),
            },
            Err(e) => report
                .warnings
                .push(format!("{}: {e}", amethyst_path.display())),
        }
    }

    // 2. Stary plik `installed.tsv` z `lpm`.
    let tsv_path = paths.legacy_tsv();
    if tsv_path.is_file()
        && let Ok(text) = fs::read_to_string(&tsv_path)
    {
        for line in text.lines() {
            let mut c = line.split('\t');
            let (Some(name), Some(src), Some(id)) = (c.next(), c.next(), c.next()) else {
                continue;
            };
            let Some(source) = parse_source(src) else {
                continue;
            };
            if !reg.seen.insert(format!("tsv:{}:{id}", kind_label(source))) {
                continue;
            }
            changed = true;
            let already = reg
                .apps
                .iter()
                .any(|a| a.source == source && a.package == id);
            if !already {
                let record_id = format!("{}-{id}", kind_label(source));
                let container = match source {
                    Source::Deb => Some("lpm-ubuntu".to_string()),
                    Source::Rpm => Some("lpm-fedora".to_string()),
                    Source::Arch if !arch_host => Some("lpm-arch".to_string()),
                    _ => None,
                };
                reg.apps.push(Record {
                    id: record_id,
                    name: name.to_string(),
                    source,
                    package: id.to_string(),
                    desktop_files: Vec::new(),
                    bins: Vec::new(),
                    container,
                    legacy_id: None,
                });
                report.migrated_tsv += 1;
            }
        }
    }

    if changed {
        reg.save(&target)?;
    }
    Ok(report)
}

/// Wczytuje wspólny rejestr, wykonując wcześniej migrację (jeśli to potrzebne).
pub fn load_default() -> Result<Registry, String> {
    let Some(paths) = RegistryPaths::current() else {
        return Ok(Registry::default());
    };
    let _ = migrate(&paths);
    Registry::load_raw(&paths.apps_json())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> RegistryPaths {
        let home = std::env::temp_dir().join(format!("lpm-reg-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        RegistryPaths::under(&home)
    }

    #[test]
    fn migrates_amethyst_and_tsv_without_losing_sources() {
        let p = temp("migrate");
        let am_dir = p.amethyst_json().parent().unwrap().to_path_buf();
        fs::create_dir_all(&am_dir).unwrap();
        fs::write(
            p.amethyst_json(),
            r#"{"apps":[
                {"id":"deb-alpha","name":"alpha","kind":"deb","package":"alpha","desktop_files":["/usr/share/applications/alpha.desktop"],"bins":[]},
                {"id":"appimage-Tool","name":"Tool","kind":"appimage","package":"/home/u/Applications/Tool.AppImage","desktop_files":["/home/u/.local/share/applications/amethyst-appimage-Tool.desktop"],"bins":[]}
            ]}"#,
        )
        .unwrap();
        fs::create_dir_all(&p.state_dir).unwrap();
        fs::write(p.legacy_tsv(), "vlc\tflatpak\torg.videolan.VLC\n").unwrap();

        let report = migrate(&p).unwrap();
        assert_eq!(report.migrated_amethyst, 2);
        assert_eq!(report.migrated_tsv, 1);

        // Powtórna migracja nie duplikuje wpisów.
        let again = migrate(&p).unwrap();
        assert_eq!(again.migrated_amethyst, 0);
        assert_eq!(again.migrated_tsv, 0);

        let reg = Registry::load_raw(&p.apps_json()).unwrap();
        assert_eq!(reg.apps.len(), 3);
        let alpha = reg.find("deb-alpha").unwrap();
        assert_eq!(alpha.container.as_deref(), Some("amethyst-deb"));
        assert_eq!(alpha.launcher().as_deref(), Some("amethyst-deb-alpha.desktop"));
        assert!(p.amethyst_json().exists(), "oryginalny plik Amethystem zostaje");
        assert!(p.legacy_tsv().exists(), "oryginalny installed.tsv zostaje");

        let _ = fs::remove_dir_all(&p.home);
    }

    #[test]
    fn removed_program_does_not_come_back() {
        let p = temp("removed");
        fs::create_dir_all(p.amethyst_json().parent().unwrap()).unwrap();
        let amethyst = r#"{"apps":[{"id":"deb-alpha","kind":"deb","package":"alpha"}]}"#;
        fs::write(p.amethyst_json(), amethyst).unwrap();
        fs::create_dir_all(&p.state_dir).unwrap();
        fs::write(p.legacy_tsv(), "vlc\tflatpak\torg.videolan.VLC\n").unwrap();
        migrate(&p).unwrap();

        let mut reg = Registry::load_raw(&p.apps_json()).unwrap();
        reg.apps.clear();
        reg.save(&p.apps_json()).unwrap();
        migrate(&p).unwrap();
        assert!(Registry::load_raw(&p.apps_json()).unwrap().apps.is_empty());

        // Amethyst usunął, a potem zainstalował od nowa: wpis wraca.
        fs::write(p.amethyst_json(), r#"{"apps":[]}"#).unwrap();
        migrate(&p).unwrap();
        fs::write(p.amethyst_json(), amethyst).unwrap();
        assert_eq!(migrate(&p).unwrap().migrated_amethyst, 1);
        let _ = fs::remove_dir_all(&p.home);
    }

    #[test]
    fn native_pacman_entry_gets_no_container_on_arch() {
        for (arch_host, expected) in [(true, None), (false, Some("lpm-arch"))] {
            let p = temp(&format!("tsv-arch-{arch_host}"));
            fs::create_dir_all(&p.state_dir).unwrap();
            fs::write(p.legacy_tsv(), "htop\tpacman\thtop\n").unwrap();
            migrate_on(&p, arch_host).unwrap();
            let reg = Registry::load_raw(&p.apps_json()).unwrap();
            assert_eq!(reg.apps[0].container.as_deref(), expected);
            let _ = fs::remove_dir_all(&p.home);
        }
    }

    #[test]
    fn corrupt_registry_is_not_overwritten() {
        let p = temp("corrupt");
        fs::create_dir_all(&p.state_dir).unwrap();
        fs::write(p.apps_json(), "{zepsute").unwrap();
        assert!(Registry::load_raw(&p.apps_json()).is_err());
        assert_eq!(fs::read_to_string(p.apps_json()).unwrap(), "{zepsute");
        let _ = fs::remove_dir_all(&p.home);
    }

    #[test]
    fn used_containers_are_unique() {
        let mut reg = Registry::default();
        let rec = |id: &str, c: Option<&str>| Record {
            id: id.into(),
            name: id.into(),
            source: Source::Deb,
            package: id.into(),
            desktop_files: Vec::new(),
            bins: Vec::new(),
            container: c.map(str::to_string),
            legacy_id: None,
        };
        reg.put(rec("a", Some("amethyst-deb")));
        reg.put(rec("b", Some("amethyst-deb")));
        reg.put(rec("c", Some("lpm-rpm")));
        reg.put(rec("d", None));
        let mut c = reg.used_containers();
        c.sort();
        assert_eq!(c, vec!["amethyst-deb", "lpm-rpm"]);
    }
}
