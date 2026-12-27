//! Wyniki z wielu źródeł naraz: ranking i wybór strzałkami.

use crate::backend::Env;
use crate::demo::{Source, Variant};
use crate::search::{Backend, Hit};
use crate::term::{self, paint};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use std::io::{IsTerminal, Write};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

/// Ile pozycji mieści lista (tyle, ile klawiszy 1–9).
const SHOWN: usize = 9;
/// Ile niedokładnych trafień z jednego źródła, żeby jedno nie zapchało listy.
const PER_SOURCE: usize = 3;

/// Kolejność źródeł przy równie dobrym trafieniu. System (rpm-ostree) i AUR na końcu: pierwszy
/// może zablokować aktualizację, drugi to skrypty od obcych.
const PRIORITY: [Source; 7] = [
    Source::Flatpak,
    Source::Snap,
    Source::Arch,
    Source::Deb,
    Source::Rpm,
    Source::Ostree,
    Source::Aur,
];

pub struct Found {
    pub name: String,
    pub summary: String,
    pub variant: Variant,
    /// Dokładnie to, o co prosi zapytanie.
    pub exact: bool,
    popularity: f32,
}

/// Ile czekać na wolniejsze źródła, gdy już jest co pokazać.
const PATIENCE: Duration = Duration::from_millis(2500);

#[derive(Clone, Copy, PartialEq)]
pub enum Wait {
    /// Na wszystkie źródła.
    All,
    /// Krótko: człowiek patrzy i sam wybiera.
    Patience,
}

/// Nazwa źródła dla człowieka, nie nazwa narzędzia.
pub fn vendor(source: Source) -> &'static str {
    match source {
        Source::Flatpak => "Flathub",
        Source::Snap => "Snap",
        Source::Arch => "Arch",
        Source::Aur => "AUR",
        Source::Deb => "Ubuntu",
        Source::Rpm => "Fedora",
        Source::Ostree => "System",
        Source::AppImage => "AppImage",
        Source::Windows => "Windows",
    }
}

/// `--vendor:fedora` i podobne.
pub fn parse_vendor(name: &str) -> Option<Source> {
    Some(match name.to_lowercase().as_str() {
        "flathub" | "flatpak" => Source::Flatpak,
        "snap" => Source::Snap,
        "arch" | "pacman" | "cachyos" => Source::Arch,
        "aur" => Source::Aur,
        "ubuntu" | "debian" | "deb" => Source::Deb,
        "fedora" | "rpm" => Source::Rpm,
        "system" | "crystalos" => Source::Ostree,
        _ => return None,
    })
}

pub fn color(source: Source) -> &'static str {
    match source {
        Source::Flatpak => "38;2;80;215;200",
        Source::Snap => "38;2;240;120;90",
        Source::Arch => "38;2;100;200;240",
        Source::Aur => "38;2;245;196;81",
        Source::Deb => "38;2;240;150;60",
        Source::Rpm => "38;2;150;140;255",
        Source::Ostree => "38;2;90;170;255",
        Source::AppImage => "38;2;190;140;255",
        Source::Windows => "38;2;190;195;210",
    }
}

fn backend(source: Source) -> Option<Backend> {
    Some(match source {
        // pakiety Fedory i do systemu, i do kontenera szuka to samo
        Source::Ostree | Source::Rpm => Backend::Rpm,
        Source::Flatpak => Backend::Flatpak,
        Source::Snap => Backend::Snap,
        Source::Deb => Backend::Ubuntu,
        Source::Arch => Backend::Pacman,
        Source::Aur => Backend::Aur,
        Source::AppImage | Source::Windows => return None,
    })
}

/// Skąd szukać. Wskazane źródło albo wszystkie, z których da się tu instalować.
fn sources(env: &Env, from: Option<Source>) -> Result<Vec<Source>, String> {
    if let Some(wanted) = from {
        // na CrystalOS bez distroboxa „fedora” to po prostu system
        let wanted = if wanted == Source::Rpm && env.usable(wanted).is_err() && env.ostree {
            Source::Ostree
        } else {
            wanted
        };
        env.usable(wanted)?;
        return Ok(vec![wanted]);
    }
    Ok(PRIORITY
        .into_iter()
        .filter(|&s| env.usable(s).is_ok())
        // na systemie atomowym Fedora to „System”, druga pozycja tylko by się myliła
        .filter(|&s| !(s == Source::Rpm && env.ostree))
        .collect())
}

/// Czy wynik to dokładnie to, o co prosi nazwa. Nazwom flatpaków spoza Flathuba nie ufamy.
pub fn exact(hit: &Hit, name: &str) -> bool {
    let id = &hit.variant.id;
    // pełny identyfikator to jednoznaczna prośba, skądkolwiek jest
    if id == name || (hit.variant.source != Source::Flatpak && id.eq_ignore_ascii_case(name)) {
        return true;
    }
    hit.variant.source == Source::Flatpak
        && hit.variant.remote == "flathub"
        && (hit.name.eq_ignore_ascii_case(name)
            || id
                .rsplit('.')
                .next()
                .is_some_and(|last| last.eq_ignore_ascii_case(name)))
}

/// Pakiety pomocnicze, których nikt nie szuka po nazwie programu.
fn noise(id: &str, query: &str) -> bool {
    const TAILS: [&str; 10] = [
        "-debuginfo",
        "-debugsource",
        "-debug",
        "-dbg",
        "-devel",
        "-dev",
        "-doc",
        "-docs",
        "-langpack",
        "-l10n",
    ];
    TAILS
        .iter()
        .any(|t| id.ends_with(t) && !query.ends_with(t))
        || id.contains("-langpack-")
        || id.contains("-l10n-")
}

fn closeness(found: &Found, query: &str) -> u8 {
    if found.exact {
        return 0;
    }
    let name = found.name.to_lowercase();
    let id = found.variant.id.to_lowercase();
    if name.starts_with(query) || id.starts_with(query) {
        1
    } else if name.contains(query) || id.contains(query) {
        2
    } else {
        3
    }
}

/// Układa trafienia: najpierw dokładne, potem zaczynające się od zapytania; dalej wg źródła.
pub fn rank(hits: Vec<Hit>, query: &str, limit: usize) -> Vec<Found> {
    let q = query.to_lowercase();
    let mut all: Vec<Found> = hits
        .into_iter()
        .map(|h| Found {
            exact: exact(&h, query),
            name: h.name,
            summary: h.summary,
            popularity: h.popularity,
            variant: h.variant,
        })
        .filter(|f| f.exact || !noise(&f.variant.id, &q))
        .collect();
    // trafienia tylko po opisie pokazujemy dopiero, gdy żadne nie pasuje nazwą
    if all.iter().any(|f| closeness(f, &q) < 3) {
        all.retain(|f| closeness(f, &q) < 3);
    }
    let order = |s: Source| PRIORITY.iter().position(|&p| p == s).unwrap_or(PRIORITY.len());
    all.sort_by(|a, b| {
        closeness(a, &q)
            .cmp(&closeness(b, &q))
            .then(order(a.variant.source).cmp(&order(b.variant.source)))
            .then(b.popularity.total_cmp(&a.popularity))
            .then(a.name.len().cmp(&b.name.len()))
    });
    let mut taken: Vec<Source> = Vec::new();
    let mut shown: Vec<Found> = Vec::new();
    for found in all {
        let source = found.variant.source;
        if shown
            .iter()
            .any(|s| s.variant.source == source && s.variant.id == found.variant.id)
        {
            continue;
        }
        if !found.exact && taken.iter().filter(|&&s| s == source).count() >= PER_SOURCE {
            continue;
        }
        taken.push(source);
        shown.push(found);
        if shown.len() == limit {
            break;
        }
    }
    shown
}

/// Pyta wszystkie źródła równolegle; z `show` kręci przy tym wskaźnik.
pub fn find(
    env: &Env,
    query: &str,
    from: Option<Source>,
    show: bool,
    wait: Wait,
) -> Result<Vec<Found>, String> {
    let sources = sources(env, from)?;
    let asked = sources.iter().filter(|&&s| backend(s).is_some()).count();
    let mut answered = 0;
    let (tx, rx) = channel();
    for &source in &sources {
        let Some(backend) = backend(source) else {
            continue;
        };
        let (tx, query) = (tx.clone(), query.to_string());
        std::thread::spawn(move || {
            let _ = tx.send((source, backend, backend.search(&query)));
        });
    }
    drop(tx);
    let live = show && std::io::stdout().is_terminal();
    let started = Instant::now();
    let mut hits = Vec::new();
    let mut failed = Vec::new();
    loop {
        match rx.recv_timeout(Duration::from_millis(80)) {
            Ok((source, _, Ok(mut got))) => {
                answered += 1;
                got.iter_mut().for_each(|h| h.variant.source = source);
                hits.append(&mut got);
            }
            Ok((_, backend, Err(e))) => {
                answered += 1;
                failed.push(format!("{}: {e}", backend.label()));
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        // pierwsze pobranie list potrafi potrwać, ale nie w nieskończoność
        if started.elapsed() > Duration::from_secs(90) {
            break;
        }
        // przed ekranem z wyborem nie czekamy w nieskończoność na wolną sieć; bez pytania
        // (`show == false` albo nie-terminal) czekamy na wszystkich, żeby wybór był powtarzalny
        if wait == Wait::Patience && !hits.is_empty() && started.elapsed() > PATIENCE {
            if answered < asked {
                failed.push(format!("bez odpowiedzi w porę: {}", asked - answered));
            }
            break;
        }
        if live {
            let what = if crate::index::DOWNLOADING.load(std::sync::atomic::Ordering::Relaxed) {
                "pobieram listy pakietów"
            } else {
                "szukam"
            };
            print!(
                "\r\x1b[2K{} {what}: {query}",
                paint("1;38;2;255;143;208", term::spin(started))
            );
            let _ = std::io::stdout().flush();
        }
    }
    if live {
        print!("\r\x1b[2K");
    }
    if show && !failed.is_empty() {
        if term::debug() {
            failed.iter().for_each(|f| term::note(f));
        } else {
            term::warn("nie wszystkie źródła odpowiedziały (szczegóły: --debug)");
        }
    }
    if show && from.is_none() && !env.distrobox {
        term::note("Ubuntu i Fedorę zobaczysz po doinstalowaniu distrobox i podman");
    }
    Ok(rank(hits, query, SHOWN))
}

fn cut(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        format!("{text:<width$}")
    } else {
        let head: String = text.chars().take(width.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

fn row(found: &Found, number: usize, selected: bool, width: usize) -> String {
    let source = found.variant.source;
    // flatpaki mają ładne nazwy, reszta jest znana pod nazwą pakietu
    let name = if source == Source::Flatpak {
        &found.name
    } else {
        &found.variant.id
    };
    let label = if term::debug() {
        source.label()
    } else {
        vendor(source)
    };
    let pointer = if selected {
        paint("1;38;2;255;143;208", "❯")
    } else {
        " ".into()
    };
    let title = cut(name, 26);
    let title = if selected {
        paint("1;38;2;255;255;255", &title)
    } else {
        paint("1", &title)
    };
    let room = width.saturating_sub(58);
    let summary = if room > 10 {
        cut(&found.summary, room)
    } else {
        String::new()
    };
    format!(
        "{pointer} {} {title} {} {} {}",
        paint("38;2;128;120;156", &number.to_string()),
        paint(color(source), &cut(label, 8)),
        paint("38;2;128;120;156", &cut(&found.variant.version, 12)),
        paint("38;2;128;120;156", &summary),
    )
}

/// Wybór strzałkami albo cyfrą. `None`: użytkownik zrezygnował.
pub fn choose(found: &[Found]) -> Result<Option<usize>, String> {
    let mut out = std::io::stdout();
    let io = |e: std::io::Error| e.to_string();
    println!(
        "  {}",
        paint("38;2;128;120;156", "↑↓ wybór · Enter zainstaluj · Esc anuluj")
    );
    crossterm::terminal::enable_raw_mode().map_err(io)?;
    // bez zawijania, żeby długi wiersz nie rozsypał przerysowywania
    let _ = write!(out, "\x1b[?7l\x1b[?25l");
    let mut selected = 0;
    let mut drawn = false;
    let result = loop {
        let width = crossterm::terminal::size().map_or(80, |(w, _)| w as usize);
        if drawn {
            let _ = write!(out, "\x1b[{}A", found.len());
        }
        drawn = true;
        for (i, f) in found.iter().enumerate() {
            let _ = write!(out, "\r\x1b[2K{}\r\n", row(f, i + 1, i == selected, width));
        }
        let _ = out.flush();
        let key = match crossterm::event::read() {
            Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => key,
            Ok(_) => continue,
            Err(e) => break Err(e.to_string()),
        };
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                selected = (selected + found.len() - 1) % found.len();
            }
            KeyCode::Down | KeyCode::Char('j') => selected = (selected + 1) % found.len(),
            KeyCode::Enter => break Ok(Some(selected)),
            KeyCode::Esc | KeyCode::Char('q') => break Ok(None),
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break Ok(None),
            KeyCode::Char(c) => {
                if let Some(n) = c.to_digit(10).map(|n| n as usize)
                    && (1..=found.len()).contains(&n)
                {
                    break Ok(Some(n - 1));
                }
            }
            _ => {}
        }
    };
    let _ = write!(out, "\x1b[?7h\x1b[?25h");
    let _ = out.flush();
    crossterm::terminal::disable_raw_mode().map_err(io)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(source: Source, id: &str) -> Hit {
        Hit {
            name: id.into(),
            summary: String::new(),
            popularity: 0.0,
            variant: Variant::new(source, id, "1", 0),
        }
    }

    #[test]
    fn exact_first_noise_out_sources_mixed() {
        let mut hits = vec![
            hit(Source::Aur, "htop-git"),
            hit(Source::Arch, "htop-debug"),
            hit(Source::Aur, "htop"),
            hit(Source::Arch, "htop"),
        ];
        hits.extend((0..9).map(|i| hit(Source::Arch, &format!("htop-extra{i}"))));
        let found = rank(hits, "htop", 9);
        let ids: Vec<(&str, Source)> = found
            .iter()
            .map(|f| (f.variant.id.as_str(), f.variant.source))
            .collect();
        assert_eq!(ids[0], ("htop", Source::Arch));
        assert_eq!(ids[1], ("htop", Source::Aur));
        assert!(!ids.iter().any(|(id, _)| *id == "htop-debug"));
        assert!(ids.contains(&("htop-git", Source::Aur)));
        assert_eq!(ids.iter().filter(|(_, s)| *s == Source::Arch).count(), 3);
    }

    #[test]
    fn vendor_names() {
        assert_eq!(parse_vendor("Fedora"), Some(Source::Rpm));
        assert_eq!(parse_vendor("flathub"), Some(Source::Flatpak));
        assert_eq!(parse_vendor("debian"), Some(Source::Deb));
        assert_eq!(parse_vendor("x"), None);
    }
}
