//! Duchy: wpisy w rejestrze o programach, których w kontenerze już nie ma (kontener skasowany
//! albo odtworzony, pakiet usunięty ręcznie). Rejestr to tylko pamięć `lpm`; prawdę zna kontener.

use crate::demo::Source;
use crate::registry::{Record, Registry, RegistryPaths};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Command, Stdio};

/// Skrypt w kontenerze: argumenty to pary `rodzaj pakiet`. Gdy nie da się sprawdzić (brak
/// menedżera pakietów), nie wypisuje nic, więc wpis zostaje.
const PROBE: &str = r#"while [ $# -ge 2 ]; do
  kind=$1; p=$2; shift 2
  case $kind in
    deb) command -v dpkg-query >/dev/null || continue
         dpkg-query -W -f '${Status}' -- "$p" 2>/dev/null | grep -q 'ok installed' ;;
    rpm) command -v rpm >/dev/null || continue
         rpm -q -- "$p" >/dev/null 2>&1 || rpm -q --whatprovides -- "$p" >/dev/null 2>&1 ;;
    *) command -v pacman >/dev/null || continue
       pacman -Qq -- "$p" >/dev/null 2>&1 || pacman -T "$p" >/dev/null 2>&1 ;;
  esac && echo "LPM_YES $p" || echo "LPM_NO $p"
done"#;

fn kind(source: Source) -> Option<&'static str> {
    match source {
        Source::Deb => Some("deb"),
        Source::Rpm => Some("rpm"),
        Source::Arch | Source::Aur => Some("arch"),
        _ => None,
    }
}

fn podman(args: &[&str]) -> Option<std::process::Output> {
    Command::new("podman")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
}

/// Pakiety z `LPM_NO`. Brak odpowiedzi to nie to samo co brak pakietu.
fn parse_absent(out: &str) -> Vec<&str> {
    out.lines()
        .filter_map(|l| l.strip_prefix("LPM_NO "))
        .collect()
}

/// Które z wpisów (wszystkie z jednego kontenera) na pewno są nieaktualne. `wake`: wolno
/// uruchomić zatrzymany kontener; bez tego pytamy tylko działający.
fn absent(container: &str, records: &[&Record], wake: bool) -> Vec<Record> {
    let all = || records.iter().map(|r| (*r).clone()).collect();
    // kod 1 to „nie ma takiego kontenera”; inny błąd albo brak podmana niczego nie dowodzi
    match podman(&["container", "exists", container]).and_then(|o| o.status.code()) {
        Some(0) => {}
        Some(1) => return all(),
        _ => return Vec::new(),
    }
    let mut command = if wake {
        let mut c = Command::new("distrobox");
        c.args(["enter", "--no-tty", container, "--"]);
        c
    } else {
        let running = podman(&["inspect", "--format", "{{.State.Running}}", container])
            .is_some_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "true");
        if !running {
            return Vec::new();
        }
        let mut c = Command::new("podman");
        c.args(["exec", container]);
        c
    };
    command.args(["sh", "-c", PROBE, "sh"]);
    for r in records {
        if let Some(kind) = kind(r.source) {
            command.args([kind, r.package.as_str()]);
        }
    }
    let Ok(out) = command.stdin(Stdio::null()).stderr(Stdio::null()).output() else {
        return Vec::new();
    };
    let out = String::from_utf8_lossy(&out.stdout);
    let gone = parse_absent(&out);
    records
        .iter()
        .filter(|r| gone.contains(&r.package.as_str()))
        .map(|r| (*r).clone())
        .collect()
}

/// Nieaktualne wpisy spośród podanych.
pub fn find<'a>(records: impl IntoIterator<Item = &'a Record>, wake: bool) -> Vec<Record> {
    let mut by_container: BTreeMap<&str, Vec<&Record>> = BTreeMap::new();
    for r in records {
        if let Some(c) = r.container.as_deref()
            && kind(r.source).is_some()
        {
            by_container.entry(c).or_default().push(r);
        }
    }
    by_container
        .into_iter()
        .flat_map(|(container, records)| absent(container, &records, wake))
        .collect()
}

/// Skróty, które `distrobox-export` zostawił w katalogu domowym. Kasujemy tylko te, które
/// naprawdę prowadzą do tego kontenera.
fn launchers(paths: &RegistryPaths, rec: &Record) {
    let Some(container) = rec.container.as_deref() else {
        return;
    };
    let name = |file: &String| Path::new(file).file_name().and_then(|n| n.to_str()).map(str::to_string);
    let desktops = rec
        .desktop_files
        .iter()
        .filter_map(name)
        .map(|n| paths.applications().join(format!("{container}-{n}")));
    let bins = rec
        .bins
        .iter()
        .filter_map(name)
        .map(|n| paths.home.join(".local/bin").join(n));
    for file in desktops.chain(bins) {
        if std::fs::read_to_string(&file).is_ok_and(|text| text.contains(container)) {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// Usuwa wpisy z rejestru razem z ich skrótami.
pub fn purge(paths: &RegistryPaths, gone: &[Record]) -> Result<(), String> {
    if gone.is_empty() {
        return Ok(());
    }
    let mut reg = Registry::load_raw(&paths.apps_json())?;
    reg.apps.retain(|a| !gone.iter().any(|g| g.id == a.id));
    reg.save(&paths.apps_json())?;
    for rec in gone {
        launchers(paths, rec);
    }
    Ok(())
}

/// Przed instalacją i usuwaniem: sprawdza w kontenerach wpisy o tej nazwie (uruchamiając je,
/// jeśli trzeba) i zapomina te, których programu już nie ma. Zwraca zapomniane.
pub fn forget(name: &str, from: Option<Source>) -> Result<Vec<Record>, String> {
    let paths = RegistryPaths::current().ok_or("brak katalogu domowego")?;
    let reg = crate::registry::load_default()?;
    let candidates = reg.apps.iter().filter(|r| {
        from.is_none_or(|f| crate::scan::family(f) == crate::scan::family(r.source))
            && (r.id == name
                || r.legacy_id.as_deref() == Some(name)
                || crate::scan::answers_to(r.source, &r.package, &r.name, name))
    });
    let gone = find(candidates, true);
    purge(&paths, &gone)?;
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_is_not_absence() {
        assert_eq!(parse_absent("LPM_YES a\nLPM_NO b\nszum\n"), ["b"]);
        assert!(parse_absent("").is_empty());
    }

    #[test]
    fn purge_removes_only_our_launchers() {
        let home = std::env::temp_dir().join(format!("lpm-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let paths = RegistryPaths::under(&home);
        std::fs::create_dir_all(paths.applications()).unwrap();
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        let desktop = paths.applications().join("lpm-arch-x.desktop");
        std::fs::write(&desktop, "Exec=distrobox enter -n lpm-arch -- x").unwrap();
        let own = home.join(".local/bin/x");
        std::fs::write(&own, "#!/bin/sh\necho mój własny skrypt").unwrap();
        let rec = Record {
            id: "arch-x".into(),
            name: "x".into(),
            source: Source::Arch,
            package: "x".into(),
            desktop_files: vec!["/usr/share/applications/x.desktop".into()],
            bins: vec!["/usr/bin/x".into()],
            container: Some("lpm-arch".into()),
            legacy_id: None,
        };
        let mut reg = Registry::default();
        reg.put(rec.clone());
        reg.save(&paths.apps_json()).unwrap();

        purge(&paths, &[rec]).unwrap();
        assert!(Registry::load_raw(&paths.apps_json()).unwrap().apps.is_empty());
        assert!(!desktop.exists());
        assert!(own.exists());
        let _ = std::fs::remove_dir_all(&home);
    }
}
