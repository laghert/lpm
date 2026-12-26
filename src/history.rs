//! Pamięć tego, co lpm zainstalował: `~/.local/state/lpm/installed.tsv`.

use crate::demo::Source;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Nazwa, pod którą użytkownik zna program.
    pub name: String,
    pub source: Source,
    /// Nazwa pakietu albo identyfikator flatpaka.
    pub id: String,
}

fn file() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("lpm/installed.tsv"))
}

fn read(path: &Path) -> Vec<Entry> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut c = line.split('\t');
            Some(Entry {
                name: c.next()?.to_string(),
                source: Source::from_label(c.next()?)?,
                id: c.next()?.to_string(),
            })
        })
        .collect()
}

fn write(path: &Path, entries: &[Entry]) -> Result<(), String> {
    let text: String = entries
        .iter()
        .map(|e| format!("{}\t{}\t{}\n", e.name, e.source.label(), e.id))
        .collect();
    let dir = path.parent().ok_or("zła ścieżka")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&tmp, text).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn put(entries: &mut Vec<Entry>, entry: Entry) {
    entries.retain(|e| !(e.source == entry.source && e.id == entry.id));
    // najnowsze na górze
    entries.insert(0, entry);
}

pub fn load() -> Vec<Entry> {
    file().map(|p| read(&p)).unwrap_or_default()
}

pub fn add(name: &str, source: Source, id: &str) -> Result<(), String> {
    let path = file().ok_or("brak katalogu domowego")?;
    let mut entries = read(&path);
    let name = name.replace(['\t', '\n'], " ");
    put(
        &mut entries,
        Entry {
            name,
            source,
            id: id.to_string(),
        },
    );
    write(&path, &entries)
}

pub fn forget(source: Source, id: &str) -> Result<(), String> {
    let path = file().ok_or("brak katalogu domowego")?;
    let mut entries = read(&path);
    entries.retain(|e| !(e.source == source && e.id == id));
    write(&path, &entries)
}

/// Wpisy pasujące do nazwy wpisanej przez człowieka.
pub fn matching<'a>(entries: &'a [Entry], name: &str) -> Vec<&'a Entry> {
    entries
        .iter()
        .filter(|e| {
            e.id == name
                || e.name.eq_ignore_ascii_case(name)
                || e.id
                    .rsplit('.')
                    .next()
                    .is_some_and(|last| last.eq_ignore_ascii_case(name))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_and_finds() {
        let path =
            std::env::temp_dir().join(format!("lpm-test-{}/installed.tsv", std::process::id()));
        let entry = |name: &str, id: &str| Entry {
            name: name.into(),
            source: Source::Flatpak,
            id: id.into(),
        };
        let mut entries = Vec::new();
        put(&mut entries, entry("vlc", "org.videolan.VLC"));
        put(&mut entries, entry("firefox", "org.mozilla.firefox"));
        put(&mut entries, entry("vlc", "org.videolan.VLC"));
        write(&path, &entries).unwrap();
        let back = read(&path);
        assert_eq!(back, entries);
        assert_eq!(back.len(), 2);
        assert_eq!(matching(&back, "VLC")[0].id, "org.videolan.VLC");
        assert_eq!(matching(&back, "Firefox").len(), 1);
        assert!(matching(&back, "gimp").is_empty());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
