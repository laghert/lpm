//! Dziennik instalacji i usunięć (`~/.local/state/lpm/journal.jsonl`), dla `history` i `undo`.

use crate::demo::Source;
use crate::registry::RegistryPaths;
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Ile ostatnich zdarzeń trzymamy.
const KEEP: usize = 500;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Install,
    Remove,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// Sekundy od 1970.
    pub time: u64,
    pub action: Action,
    pub source: Source,
    pub id: String,
    pub name: String,
}

/// Katalog stanu lpm (ten sam co rejestr).
pub fn state_dir() -> Result<PathBuf, String> {
    let paths = RegistryPaths::current().ok_or("brak katalogu domowego")?;
    paths
        .apps_json()
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "brak katalogu stanu".to_string())
}

fn to_line(e: &Event) -> String {
    let action = match e.action {
        Action::Install => "install",
        Action::Remove => "remove",
    };
    json!({
        "time": e.time, "action": action, "source": e.source.label(),
        "id": e.id, "name": e.name,
    })
    .to_string()
}

fn from_line(line: &str) -> Option<Event> {
    let v: Value = serde_json::from_str(line).ok()?;
    Some(Event {
        time: v["time"].as_u64()?,
        action: match v["action"].as_str()? {
            "install" => Action::Install,
            "remove" => Action::Remove,
            _ => return None,
        },
        source: Source::from_label(v["source"].as_str()?)?,
        id: v["id"].as_str()?.to_string(),
        name: v["name"].as_str()?.to_string(),
    })
}

fn read(path: &Path) -> Vec<Event> {
    std::fs::read_to_string(path)
        .map(|t| t.lines().filter_map(from_line).collect())
        .unwrap_or_default()
}

fn write(path: &Path, events: &[Event]) -> Result<(), String> {
    let skip = events.len().saturating_sub(KEEP);
    let mut text = String::new();
    for e in &events[skip..] {
        text.push_str(&to_line(e));
        text.push('\n');
    }
    let tmp = path.with_extension("tmp");
    std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| e.to_string())
}

fn file() -> Result<PathBuf, String> {
    let dir = state_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join("journal.jsonl"))
}

pub fn load() -> Vec<Event> {
    file().map(|f| read(&f)).unwrap_or_default()
}

/// Dopisuje zdarzenie. Błąd dziennika nie może przerwać instalacji.
pub fn log(action: Action, source: Source, id: &str, name: &str) {
    let Ok(path) = file() else { return };
    let mut events = read(&path);
    events.push(Event {
        time: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        action,
        source,
        id: id.to_string(),
        name: name.to_string(),
    });
    let _ = write(&path, &events);
}

/// Zostawia tylko pierwsze `keep` zdarzeń (po cofnięciu znika i oryginał, i cofnięcie).
pub fn truncate(keep: usize) -> Result<(), String> {
    let path = file()?;
    let mut events = read(&path);
    events.truncate(keep);
    write(&path, &events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_survive_the_round_trip() {
        let e = Event {
            time: 5,
            action: Action::Remove,
            source: Source::Flatpak,
            id: "org.a.B".into(),
            name: "b".into(),
        };
        assert_eq!(from_line(&to_line(&e)), Some(e));
        assert_eq!(from_line("śmieci"), None);
    }
}
