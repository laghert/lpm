//! Pamięć tego, co lpm zainstalował — cienka warstwa nad wspólnym rejestrem `registry.rs`
//! (`~/.local/state/lpm/apps.json`).

use crate::demo::Source;
use crate::journal;
use crate::registry::{self, Record, Registry, RegistryPaths};

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Nazwa, pod którą użytkownik zna program.
    pub name: String,
    pub source: Source,
    /// Nazwa pakietu albo identyfikator flatpaka.
    pub id: String,
}

impl From<Record> for Entry {
    fn from(r: Record) -> Self {
        Entry {
            name: r.name,
            source: r.source,
            id: r.package,
        }
    }
}

pub fn load() -> Vec<Entry> {
    registry::load_default()
        .map(|r| r.apps.into_iter().map(Entry::from).collect())
        .unwrap_or_default()
}

pub fn add(name: &str, source: Source, id: &str) -> Result<(), String> {
    let paths = RegistryPaths::current().ok_or("brak katalogu domowego")?;
    let _ = registry::migrate(&paths);
    let mut reg = Registry::load_raw(&paths.apps_json())?;
    let clean_name = name.replace(['\t', '\n'], " ");
    let rec = Record {
        id: format!("{}-{id}", registry::kind_label(source)),
        name: clean_name,
        source,
        package: id.to_string(),
        desktop_files: Vec::new(),
        bins: Vec::new(),
        container: match source {
            Source::Deb => Some(
                crate::pkgfile::resolve_container(
                    crate::pkgfile::FileKind::Deb,
                    crate::pkgfile::container_exists,
                )
                .map_or_else(|| "lpm-deb".into(), |(n, _)| n),
            ),
            Source::Rpm => Some(
                crate::pkgfile::resolve_container(
                    crate::pkgfile::FileKind::Rpm,
                    crate::pkgfile::container_exists,
                )
                .map_or_else(|| "lpm-rpm".into(), |(n, _)| n),
            ),
            Source::Arch if !crate::backend::Env::detect().arch => Some(
                crate::pkgfile::resolve_container(
                    crate::pkgfile::FileKind::Arch,
                    crate::pkgfile::container_exists,
                )
                .map_or_else(|| "lpm-arch".into(), |(n, _)| n),
            ),
            _ => None,
        },
        legacy_id: None,
    };
    reg.put(rec);
    reg.save(&paths.apps_json())?;
    journal::log(journal::Action::Install, source, id, name);
    Ok(())
}

pub fn forget(source: Source, id: &str) -> Result<(), String> {
    let paths = RegistryPaths::current().ok_or("brak katalogu domowego")?;
    let _ = registry::migrate(&paths);
    let mut reg = Registry::load_raw(&paths.apps_json())?;
    let name = reg
        .apps
        .iter()
        .find(|e| e.source == source && (e.package == id || e.id == id))
        .map_or_else(|| id.to_string(), |e| e.name.clone());
    reg.apps
        .retain(|e| !(e.source == source && (e.package == id || e.id == id)));
    reg.save(&paths.apps_json())?;
    journal::log(journal::Action::Remove, source, id, &name);
    Ok(())
}
