//! Wyniki w zwykłym terminalu: `search`, `info`, `list` i pomoc.

use crate::api;
use crate::backend::{self, Env};
use crate::demo::{Package, Source};
use crate::pick;
use crate::registry::RegistryPaths;
use crate::scan::{self, Installed};
use crate::term::{self, paint};
use std::fs;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const PINK: &str = "1;38;2;255;143;208";
const GREEN: &str = "38;2;120;220;150";
const AMBER: &str = "38;2;245;196;81";
const DIM: &str = "38;2;128;120;156";
const BOLD: &str = "1";
/// Ile programów pokazuje `search` bez `--all`.
const SHOWN: usize = 8;
/// Jak długo numer z `search` można podać do `install`.
const NUMBERS_LAST: Duration = Duration::from_secs(3600);

fn width() -> usize {
    crossterm::terminal::size()
        .map(|(w, _)| w as usize)
        .ok()
        .filter(|w| *w > 0)
        .unwrap_or(80)
}

/// Najwyżej `n` znaków, z wielokropkiem.
fn clip(text: &str, n: usize) -> String {
    if text.chars().count() <= n {
        text.to_string()
    } else {
        let head: String = text.chars().take(n.saturating_sub(1)).collect();
        format!("{}…", head.trim_end())
    }
}

/// Dopełnia spacjami przed kolorowaniem, żeby kody nie psuły kolumn.
fn column(text: &str, n: usize) -> String {
    format!("{:<n$}", clip(text, n))
}

fn seconds(since: Instant) -> String {
    format!("{:.1} s", since.elapsed().as_secs_f32()).replace('.', ",")
}

/// Pozycja, którą można wskazać numerem.
#[derive(Debug, PartialEq)]
pub struct Numbered {
    pub source: Source,
    pub id: String,
    pub name: String,
}

fn numbers_file() -> Option<PathBuf> {
    RegistryPaths::current().map(|p| p.state_dir.join("last-search.tsv"))
}

fn remember(list: &[Numbered]) {
    let Some(file) = numbers_file() else { return };
    if let Some(dir) = file.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let text: String = list
        .iter()
        .map(|n| format!("{}\t{}\t{}\n", n.source.label(), n.id, n.name))
        .collect();
    let _ = fs::write(file, text);
}

fn from_numbers(text: &str, number: usize) -> Option<Numbered> {
    let mut c = text.lines().nth(number.checked_sub(1)?)?.splitn(3, '\t');
    Some(Numbered {
        source: Source::from_label(c.next()?)?,
        id: c.next()?.to_string(),
        name: c.next()?.to_string(),
    })
}

/// Pozycja numer `number` z ostatniego `lpm search`.
pub fn numbered(number: usize) -> Result<Numbered, String> {
    let file = numbers_file().ok_or("brak katalogu domowego")?;
    let fresh = fs::metadata(&file)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|age| age < NUMBERS_LAST));
    let text = if fresh {
        fs::read_to_string(file).unwrap_or_default()
    } else {
        String::new()
    };
    from_numbers(&text, number)
        .ok_or_else(|| format!("nie ma pozycji {number}; najpierw lpm search NAZWA"))
}

fn has(have: &[Installed], source: Source, id: &str) -> bool {
    have.iter()
        .any(|i| scan::family(i.source) == scan::family(source) && i.id == id)
}

/// Pyta źródła i pokazuje, że coś się dzieje.
fn collect(query: &str) -> api::Found {
    let live = std::io::stdout().is_terminal();
    let started = Instant::now();
    let job = {
        let query = query.to_string();
        std::thread::spawn(move || api::collect(&query, false))
    };
    while live && !job.is_finished() {
        let what = if crate::index::DOWNLOADING.load(std::sync::atomic::Ordering::Relaxed) {
            "pobieram listy pakietów (tylko za pierwszym razem)"
        } else {
            "szukam"
        };
        term::show(&format!(
            "\r\x1b[2K{} {what}",
            paint(PINK, term::spin(started))
        ));
        std::thread::sleep(Duration::from_millis(60));
    }
    if live {
        term::show("\r\x1b[2K");
    }
    job.join().unwrap_or_else(|_| api::Found {
        errors: vec!["wyszukiwanie przerwane".into()],
        ..Default::default()
    })
}

/// Zostawia tylko źródła, o które chodzi. Zwraca, ile wariantów schowano jako niedostępne.
fn filter(env: &Env, found: &mut api::Found, from: Option<Source>, all: bool) -> usize {
    let mut hidden = 0;
    let have = &found.have;
    for package in &mut found.packages {
        package.variants.retain(|v| {
            if from.is_some_and(|f| scan::family(f) != scan::family(v.source)) {
                return false;
            }
            let keep = all || env.usable(v.source).is_ok() || has(have, v.source, &v.id);
            hidden += usize::from(!keep);
            keep
        });
    }
    found.packages.retain(|p| !p.variants.is_empty());
    hidden
}

fn variant_line(
    env: &Env,
    have: &[Installed],
    package: &Package,
    index: usize,
    numbers: &mut Vec<Numbered>,
) -> String {
    let v = &package.variants[index];
    let installed = has(have, v.source, &v.id);
    let usable = env.usable(v.source);
    let number = if usable.is_ok() {
        numbers.push(Numbered {
            source: v.source,
            id: v.id.clone(),
            name: package.name.clone(),
        });
        format!("{:>3}", numbers.len())
    } else {
        "  -".into()
    };
    let note = if installed {
        paint(GREEN, "✓ zainstalowany")
    } else if v.source == Source::Aur {
        paint(AMBER, "! od społeczności")
    } else if let Err(why) = usable {
        paint(DIM, why)
    } else {
        String::new()
    };
    format!(
        "  {}  {} {} {note}",
        paint(PINK, &number),
        paint(pick::color(v.source), &column(pick::vendor(v.source), 9)),
        paint(DIM, &column(&v.version, 20)),
    )
}

pub fn search(env: &Env, query: &str, from: Option<Source>, all: bool) -> Result<(), String> {
    if query.chars().count() < crate::search::MIN_QUERY {
        return Err("wpisz przynajmniej dwa znaki".into());
    }
    let started = Instant::now();
    let mut found = collect(query);
    let hidden = filter(env, &mut found, from, all);
    let total = found.packages.len();
    let shown = if all { total } else { total.min(SHOWN) };
    let mut numbers = Vec::new();
    let summary_width = width().saturating_sub(30).max(20);
    for package in &found.packages[..shown] {
        term::out(&format!(
            "\n{} {}",
            paint(BOLD, &column(&package.name, 26)),
            paint(DIM, &clip(&package.summary, summary_width))
        ));
        for index in 0..package.variants.len() {
            term::out(&variant_line(
                env,
                &found.have,
                package,
                index,
                &mut numbers,
            ));
        }
    }
    for e in &found.errors {
        term::warn(e);
    }
    if total == 0 {
        return Err(format!("nic nie znalazłem dla „{query}”"));
    }
    remember(&numbers);
    let mut footer = vec![format!("wyniki: {shown} z {total}"), seconds(started)];
    if hidden > 0 {
        footer.push(format!("niedostępne tutaj: {hidden}"));
    }
    if shown < total || hidden > 0 {
        footer.push("wszystko: --all".into());
    }
    term::out(&format!("\n{}", paint(DIM, &footer.join(" · "))));
    if !numbers.is_empty() {
        term::out(&paint(
            DIM,
            "zainstaluj: lpm install NUMER   szczegóły: lpm info NUMER",
        ));
    }
    Ok(())
}

/// `lpm which NAZWA`: gdzie trafił program i jak go usunąć. Niczego nie pobiera z sieci.
pub fn which(env: &Env, name: &str) -> Result<(), String> {
    let all = scan::scan(env);
    let found = scan::matching(&all, name);
    let registry = crate::registry::load_default().unwrap_or_default();
    let row = |label: &str, value: &str| {
        term::out(&format!("  {} {value}", paint(DIM, &column(label, 12))));
    };
    for i in &found {
        term::out(&format!("\n{}", paint(PINK, &i.name)));
        let record = registry.apps.iter().find(|r| {
            r.package.eq_ignore_ascii_case(&i.id)
                && scan::family(r.source) == scan::family(i.source)
                || r.id.eq_ignore_ascii_case(&format!("appimage-{}", i.id))
        });
        let container = record.and_then(|r| r.container.as_deref());
        let place = match (i.source, container) {
            (_, Some(c)) => format!("kontener {c}"),
            (Source::Flatpak, _) => "Flatpak (Sklep)".to_string(),
            (Source::AppImage, _) => "plik AppImage w ~/Applications".to_string(),
            (Source::Ostree, _) => "warstwa systemu (rpm-ostree)".to_string(),
            (Source::Snap, _) => "Snap".to_string(),
            (Source::Deb, _) => "kontener lpm-deb".to_string(),
            (Source::Rpm, _) => "kontener lpm-rpm".to_string(),
            (Source::Arch | Source::Aur, _) if !env.arch => "kontener lpm-arch".to_string(),
            _ => "system".to_string(),
        };
        row("gdzie", &place);
        row("pakiet", &i.id);
        if !i.version.is_empty() {
            row("wersja", &i.version);
        }
        if let Some(r) = record {
            for file in &r.desktop_files {
                row("w menu", file);
            }
            if !r.bins.is_empty() {
                row("polecenia", &r.commands());
            }
        }
        row("usuwanie", &format!("lpm remove {}", i.id));
    }
    // Nie z żadnego menedżera: może to program wbudowany w system.
    if found.is_empty() {
        let path = std::env::var_os("PATH")
            .and_then(|p| {
                std::env::split_paths(&p)
                    .map(|d| d.join(name))
                    .find(|f| f.is_file())
            })
            .ok_or_else(|| {
                format!("nie ma zainstalowanego „{name}” (szukanie: lpm search {name})")
            })?;
        term::out(&format!("\n{}", paint(PINK, name)));
        let place = if path.starts_with("/usr") {
            "wbudowany w system (aktualizuje się razem z nim)"
        } else {
            "plik w Twoim katalogu"
        };
        row("gdzie", place);
        row("plik", &path.display().to_string());
    }
    Ok(())
}

pub fn info(env: &Env, query: &str, from: Option<Source>) -> Result<(), String> {
    let (query, from) = match query.parse::<usize>() {
        Ok(n) => {
            let picked = numbered(n)?;
            (picked.id, Some(picked.source))
        }
        Err(_) => (query.to_string(), from),
    };
    let mut found = collect(&query);
    filter(env, &mut found, from, true);
    let wanted = query.to_lowercase();
    let exact = found
        .packages
        .iter()
        .position(|p| p.name == wanted || p.variants.iter().any(|v| v.id.to_lowercase() == wanted));
    let Some(package) = found.packages.get(exact.unwrap_or(0)) else {
        return Err(format!("nic nie znalazłem dla „{query}”"));
    };
    if exact.is_none() {
        term::warn(&format!("nie ma dokładnie „{query}”, to najbliższy wynik"));
    }
    term::out(&format!("\n{}", paint(PINK, &package.name)));
    term::out(&package.summary);
    let mut variants: Vec<_> = package.variants.iter().collect();
    variants.sort_by_key(|v| {
        (
            !has(&found.have, v.source, &v.id),
            env.usable(v.source).is_err(),
        )
    });
    for v in variants {
        term::out(&format!(
            "\n{}",
            paint(pick::color(v.source), pick::vendor(v.source))
        ));
        let row = |name: &str, value: &str| {
            term::out(&format!("  {} {value}", paint(DIM, &column(name, 12))));
        };
        row("pakiet", &v.id);
        if !v.version.is_empty() {
            row("wersja", &v.version);
        }
        if v.size_mb > 0 {
            row("rozmiar", &format!("{} MB po instalacji", v.size_mb));
        }
        if has(&found.have, v.source, &v.id) {
            row("stan", &paint(GREEN, "✓ zainstalowany"));
        } else {
            match env.usable(v.source) {
                Ok(()) => {
                    if let Some((count, bytes)) = backend::download_size(env, v.source, &v.id) {
                        row(
                            "do pobrania",
                            &format!("{} MB, składników: {count}", bytes.div_ceil(1_048_576)),
                        );
                    }
                    let vendor = pick::vendor(v.source).to_lowercase();
                    row(
                        "instalacja",
                        &format!("lpm install {} --vendor:{vendor}", v.id),
                    );
                }
                Err(why) => row("tutaj", why),
            }
        }
    }
    Ok(())
}

fn hidden_entry(text: &str) -> bool {
    text.lines()
        .skip_while(|l| l.trim() != "[Desktop Entry]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .any(|l| l.trim() == "NoDisplay=true")
}

/// Pakiety pacmana, które mają wpis w menu programów.
fn pacman_apps() -> std::collections::HashSet<String> {
    let files: Vec<String> = fs::read_dir("/usr/share/applications")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.path().to_str().map(str::to_string))
        .filter(|p| p.ends_with(".desktop"))
        // ukryte w menu (moduły ustawień, pomocnicze) to nie programy
        .filter(|p| fs::read_to_string(p).is_ok_and(|text| !hidden_entry(&text)))
        .collect();
    // kod błędu, gdy któryś plik nie ma właściciela; resztę i tak wypisuje
    std::process::Command::new("pacman")
        .arg("-Qoq")
        .args(&files)
        .stderr(std::process::Stdio::null())
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub fn list(env: &Env, filter: &str, all: bool) -> Result<(), String> {
    let filter = filter.to_lowercase();
    let apps = (env.arch && filter.is_empty() && !all).then(|| std::thread::spawn(pacman_apps));
    let found = scan::scan(env);
    let apps = apps.and_then(|j| j.join().ok());
    let mut rest = 0;
    let shown: Vec<Installed> = found
        .into_iter()
        .filter(|i| all || i.explicit)
        .filter(|i| {
            i.id.to_lowercase().contains(&filter) || i.name.to_lowercase().contains(&filter)
        })
        .filter(|i| {
            // bez filtra z pakietów systemu zostają tylko programy
            let program = !matches!(i.source, Source::Arch | Source::Aur)
                || i.ours
                || apps.as_ref().is_none_or(|a| a.contains(&i.id));
            rest += usize::from(!program);
            program
        })
        .collect();
    if shown.is_empty() {
        term::note("Nic takiego nie jest zainstalowane.");
        return Ok(());
    }
    let mut groups: Vec<(Source, Vec<&Installed>)> = Vec::new();
    for i in &shown {
        match groups.iter_mut().find(|(source, _)| *source == i.source) {
            Some((_, members)) => members.push(i),
            None => groups.push((i.source, vec![i])),
        }
    }
    // do potoku jedna kolumna, żeby dało się to przeszukiwać
    let columns = if std::io::stdout().is_terminal() {
        (width() / 48).clamp(1, 3)
    } else {
        1
    };
    for (source, members) in &groups {
        term::out(&format!(
            "\n{} {}",
            paint(pick::color(*source), pick::vendor(*source)),
            paint(DIM, &members.len().to_string())
        ));
        for row in members.chunks(columns) {
            let line: String = row
                .iter()
                .map(|i| {
                    let mark = if i.ours {
                        paint(PINK, "◆")
                    } else {
                        paint(GREEN, "✓")
                    };
                    let version = paint(DIM, &column(&i.version, 14));
                    let mut name = i.name.clone();
                    if term::debug() && i.id != i.name {
                        name = format!("{name} ({})", i.id);
                    }
                    format!("  {mark} {} {version}", column(&name, 28))
                })
                .collect();
            term::out(line.trim_end());
        }
    }
    let ours = shown.iter().filter(|i| i.ours).count();
    let mut footer = format!("razem: {}", shown.len());
    if ours > 0 {
        footer.push_str(&format!(" · ◆ przez lpm: {ours}"));
    }
    if rest > 0 {
        footer.push_str(&format!(" · bez wpisu w menu: {rest} (lpm list --all)"));
    }
    term::out(&format!("\n{}", paint(DIM, &footer)));
    Ok(())
}

const HELP: [(&str, &[(&str, &str)]); 4] = [
    (
        "Szukanie",
        &[
            ("lpm", "interfejs z wyszukiwaniem (lpm NAZWA od razu szuka)"),
            (
                "lpm search NAZWA",
                "wyniki z numerami; --all pokazuje wszystkie",
            ),
            (
                "lpm info NAZWA|NUMER",
                "wersje, rozmiar i skąd można zainstalować",
            ),
            (
                "lpm list [NAZWA]",
                "co masz zainstalowane; --all także reszta",
            ),
            ("lpm which NAZWA", "gdzie trafił program i jak go usunąć"),
            (
                "lpm appimage check",
                "nowsze wersje AppImage; update, rollback, source",
            ),
        ],
    ),
    (
        "Programy",
        &[
            (
                "lpm install NAZWA|NUMER…",
                "nazwa, numer z search albo plik (.deb .rpm .AppImage …)",
            ),
            ("lpm remove NAZWA…", "usuń"),
            ("lpm run NAZWA [ARG…]", "uruchom"),
            ("lpm aur NAZWA", "z AUR w kontenerze"),
            (
                "lpm update",
                "zaktualizuj wszystko; --containers bez systemu",
            ),
        ],
    ),
    (
        "Obsługa",
        &[
            (
                "lpm setup RODZAJ",
                "środowisko: deb | rpm | arch | aur | windows",
            ),
            ("lpm refresh", "odśwież listy pakietów"),
            (
                "lpm plan install|remove X",
                "pokaż polecenia (--from ŹRÓDŁO albo plik)",
            ),
            ("lpm migrate", "przenieś rejestr z Amethysta"),
            ("lpm --ver", "wersja"),
            ("lpm --demo", "przykładowe dane, wszystko na niby"),
        ],
    ),
    (
        "Opcje",
        &[
            (
                "--vendor:ŹRÓDŁO",
                "flathub fedora ubuntu arch aur snap system",
            ),
            ("--nc", "nie pytaj o potwierdzenie"),
            ("--debug", "pokaż polecenia i pełne wyjście narzędzi"),
            ("--json, --gui", "dla okien i skryptów"),
        ],
    ),
];

pub fn help() {
    term::out(&format!(
        "{} {}",
        paint(PINK, "◆ lpm"),
        paint(DIM, "laghert package manager")
    ));
    for (title, rows) in HELP {
        term::out(&format!("\n{}", paint(BOLD, title)));
        for (command, what) in rows {
            term::out(&format!(
                "  {} {}",
                paint(PINK, &column(command, 27)),
                paint(DIM, what)
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_point_at_saved_results() {
        let text = "flatpak\torg.videolan.VLC\tvlc\npacman\tvlc\tvlc\n";
        assert_eq!(from_numbers(text, 2).unwrap().source, Source::Arch);
        assert_eq!(from_numbers(text, 1).unwrap().id, "org.videolan.VLC");
        assert!(from_numbers(text, 0).is_none());
        assert!(from_numbers(text, 3).is_none());
    }

    #[test]
    fn long_text_is_clipped() {
        assert!(hidden_entry("[Desktop Entry]\nName=a\nNoDisplay=true\n"));
        assert!(!hidden_entry(
            "[Desktop Entry]\nName=a\n[Desktop Action x]\nNoDisplay=true\n"
        ));
        assert_eq!(clip("abcdef", 4), "abc…");
        assert_eq!(column("ab", 4), "ab  ");
    }
}
