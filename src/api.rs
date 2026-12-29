//! Wyjście dla innych programów (LStore, Amethyst, Quartz): JSON i NDJSON na standardowe wyjście.

use crate::backend::{self, Env};
use crate::demo::{Package, Source, Variant};
use crate::pkgfile::{self, FileKind};
use crate::registry::{self, RegistryPaths};
use crate::search::{self, BACKENDS, Backend};
use crate::scan::{self, Installed};
use crate::system;
use serde_json::{Value, json};
use std::io::Write;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

/// Wypisuje jedno zdarzenie NDJSON i natychmiast opróżnia bufor stdout.
pub fn emit(event: Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{event}");
    let _ = out.flush();
}

/// Czy da się to zainstalować z okna, bez terminala. `Err` mówi, dlaczego nie.
fn from_window(env: &Env, source: Source) -> Result<(), &'static str> {
    if source == Source::Aur {
        return Err("AUR instaluj w terminalu (lpm), żeby przejrzeć PKGBUILD");
    }
    env.usable(source)
}

/// Szuka we wszystkich źródłach naraz. Flatpaki pomija, gdy pytający ma je sam.
/// Wyniki ze wszystkich źródeł, ułożone, razem z tym, co już jest zainstalowane.
#[derive(Default)]
pub struct Found {
    pub packages: Vec<Package>,
    pub errors: Vec<String>,
    pub have: Vec<Installed>,
}

pub fn collect(query: &str, skip_flatpak: bool) -> Found {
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
    // zainstalowane sprawdzamy w tym czasie, a nie dopiero po wynikach
    let scanning = {
        let env = env.clone();
        std::thread::spawn(move || scan::scan(&env))
    };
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
    Found {
        packages,
        errors,
        have: scanning.join().unwrap_or_default(),
    }
}

pub fn search(query: &str, skip_flatpak: bool) -> Value {
    let env = Env::detect();
    let Found {
        packages,
        errors,
        have,
    } = collect(query, skip_flatpak);
    let list: Vec<Value> = packages
        .iter()
        .take(80)
        .map(|p| {
            let variants: Vec<Value> = p
                .variants
                .iter()
                .map(|v| {
                    let installed = have
                        .iter()
                        .any(|i| scan::family(i.source) == scan::family(v.source) && i.id == v.id);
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

/// Jeden program: pierwsze dokładne trafienie z wyszukiwania.
pub fn info(query: &str) -> Result<Value, String> {
    let all = search(query, false);
    let wanted = query.to_lowercase();
    let same = |v: &Value| v.as_str().is_some_and(|s| s.to_lowercase() == wanted);
    all["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| {
            same(&p["name"])
                || p["variants"]
                    .as_array()
                    .is_some_and(|v| v.iter().any(|v| same(&v["id"])))
        })
        .cloned()
        .ok_or_else(|| format!("nie ma dokładnie „{query}”"))
}

/// Wspólna lista zainstalowanych (migracja z Amethystem + `installed.tsv`), bez programów usuniętych poza lpm.
pub fn list() -> Value {
    let env = Env::detect();
    let reg = registry::load_default().unwrap_or_default();
    let entries: Vec<Value> = reg
        .apps
        .into_iter()
        .filter(|r| backend::still_installed(&env, r.source, &r.package) != Some(false))
        .map(|r| {
            let desktop = r.launcher();
            let commands = r.commands();
            json!({
                "name": r.name,
                "source": r.source.label(),
                "id": r.package,
                "kind": registry::kind_label(r.source),
                "registry_id": r.id,
                "legacy_id": r.legacy_id,
                "desktop": desktop,
                "desktop_files": r.desktop_files,
                "commands": commands,
                "container": r.container,
            })
        })
        .collect();
    json!({ "packages": entries })
}

/// Plan instalacji z pliku (`.deb`, `.rpm`, `.pkg.tar.zst`, `.AppImage`, `.exe`/`.msi`, `.flatpakref`).
pub fn plan_file(path: &str) -> Result<Value, String> {
    let kind = FileKind::from_path(path).ok_or_else(|| format!("nieobsługiwany plik: {path}"))?;
    let paths = RegistryPaths::current().ok_or("brak katalogu domowego")?;
    let resolved = pkgfile::resolve_container(kind, pkgfile::container_exists);
    let container_name = resolved.as_ref().map(|(n, _)| n.clone());
    let mut description = pkgfile::describe(kind, path);
    let (mut icon, mut replaces) = (None, None);
    if kind == FileKind::AppImage {
        let source = std::path::Path::new(path);
        let peek = crate::squash::peek(source, &paths.home.join(".cache/lpm/appimage"));
        icon = peek.icon.map(|p| p.display().to_string());
        description = peek.name.or(description);
        if let Some(stem) = source.file_stem().and_then(|s| s.to_str()) {
            replaces = crate::appimage::older(&paths.home.join("Applications"), stem).pop();
        }
    }
    let tasks = if std::path::Path::new(path).is_file() {
        pkgfile::layout(&paths, kind, path, resolved)
            .map(|p| p.tasks)
            .unwrap_or_default()
    } else {
        pkgfile::setup(kind)
    };
    let warning = match kind {
        FileKind::AppImage => {
            Some("Instalacja uruchamia plik AppImage, żeby odczytać nazwę i ikonę. Instaluj tylko zaufane.")
        }
        FileKind::Windows => {
            Some("Programy Windows działają przez Bottles (Wine). Pierwszy raz pobierane jest środowisko Bottles.")
        }
        FileKind::Deb | FileKind::Rpm | FileKind::Arch => {
            Some("Instaluje się w kontenerze distrobox; pierwszy raz pobiera obraz systemu.")
        }
        FileKind::Aur => {
            Some("AUR to skrypty budowane w kontenerze Archa. Instaluj tylko zaufane pakiety.")
        }
        FileKind::Flatpak => None,
    };
    let commands: Vec<String> = tasks.iter().map(|t| t.argv.join(" ")).collect();
    Ok(json!({
        "kind": kind.short_id(),
        "label": kind.label(),
        "description": description,
        "icon": icon,
        "replaces": replaces,
        "container": container_name,
        "commands": commands,
        "warning": warning,
    }))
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
        Source::Ostree => Some(system::layering_warning()),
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
