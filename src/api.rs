//! Wyjście dla innych programów (LStore): JSON na standardowe wyjście.

use crate::backend::{self, Env};
use crate::demo::{Source, Variant};
use crate::search::{self, BACKENDS, Backend};
use crate::{history, system};
use serde_json::{Value, json};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

/// Czy da się to zainstalować z okna, bez terminala. `Err` mówi, dlaczego nie.
fn from_window(env: &Env, source: Source) -> Result<(), &'static str> {
    if source == Source::Aur {
        return Err("AUR instaluj w terminalu (lpm), żeby przejrzeć PKGBUILD");
    }
    env.usable(source)
}

/// Szuka we wszystkich źródłach naraz. Flatpaki pomija, gdy pytający ma je sam.
pub fn search(query: &str, skip_flatpak: bool) -> Value {
    let env = Env::detect();
    let (tx, rx) = channel();
    let backends: Vec<Backend> = BACKENDS
        .into_iter()
        .filter(|b| !(skip_flatpak && *b == Backend::Flatpak))
        .collect();
    for &backend in &backends {
        let (tx, query) = (tx.clone(), query.to_string());
        std::thread::spawn(move || {
            let _ = tx.send((backend, backend.search(&query)));
        });
    }
    drop(tx);
    // powolne źródło nie może trzymać okna w nieskończoność
    let deadline = Instant::now() + Duration::from_secs(25);
    let (mut packages, mut errors, mut answered) = (Vec::new(), Vec::new(), Vec::new());
    while let Ok((backend, result)) =
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        answered.push(backend);
        match result {
            Ok(hits) => search::merge(&mut packages, hits),
            Err(e) => errors.push(format!("{}: {e}", backend.label())),
        }
    }
    for backend in backends.iter().filter(|b| !answered.contains(b)) {
        errors.push(format!("{}: brak odpowiedzi", backend.label()));
    }

    let wanted = query.to_lowercase();
    packages.sort_by(|a, b| {
        let rank = |name: &str| {
            (
                name != wanted,
                !name.starts_with(&wanted),
                !name.contains(&wanted),
            )
        };
        rank(&a.name)
            .cmp(&rank(&b.name))
            .then(b.variants.len().cmp(&a.variants.len()))
            .then(b.popularity.total_cmp(&a.popularity))
            .then(a.name.cmp(&b.name))
    });
    let remembered = history::load();
    let list: Vec<Value> = packages
        .iter()
        .take(80)
        .map(|p| {
            let variants: Vec<Value> = p
                .variants
                .iter()
                .map(|v| {
                    let installed = remembered
                        .iter()
                        .any(|e| e.source == v.source && e.id == v.id)
                        && backend::still_installed(&env, v.source, &v.id) != Some(false);
                    let why = from_window(&env, v.source).err();
                    json!({
                        "source": v.source.label(), "id": v.id, "version": v.version,
                        "size_mb": v.size_mb, "installed": installed, "why_not": why,
                    })
                })
                .collect();
            json!({ "name": p.name, "summary": p.summary, "variants": variants })
        })
        .collect();
    json!({ "packages": list, "errors": errors })
}

/// To, co pamiętamy, bez programów usuniętych poza lpm.
pub fn list() -> Value {
    let env = Env::detect();
    let entries: Vec<Value> = history::load()
        .into_iter()
        .filter(|e| backend::still_installed(&env, e.source, &e.id) != Some(false))
        .map(|e| json!({ "name": e.name, "source": e.source.label(), "id": e.id }))
        .collect();
    json!({ "packages": entries })
}

/// Co zostałoby uruchomione: do pokazania przed potwierdzeniem.
pub fn plan(remove: bool, source: Source, id: &str) -> Result<Value, String> {
    let env = Env::detect();
    from_window(&env, source)?;
    let steps = if remove {
        backend::remove(&env, source, id)?
    } else {
        backend::install(&env, &Variant::new(source, id, "", 0))?
    };
    let warning = match source {
        Source::Ostree if remove => Some("Pakiet zniknie z systemu po restarcie."),
        Source::Ostree if system::updates_would_stop() => {
            Some("Po tej instalacji automatyczne aktualizacje CrystalOS przestaną działać.")
        }
        Source::Deb | Source::Rpm | Source::Arch if !env.arch || source != Source::Arch => {
            Some("Instaluje się w kontenerze; pierwszy raz pobiera cały obraz systemu.")
        }
        _ => None,
    };
    // okno pyta o hasło przez pkexec, więc to pokazujemy
    let commands: Vec<String> = steps
        .iter()
        .map(|s| {
            let mut line = s.join(" ");
            if let Some(rest) = line.strip_prefix("sudo ") {
                line = format!("pkexec {rest}");
            }
            line
        })
        .collect();
    Ok(json!({ "commands": commands, "warning": warning }))
}
