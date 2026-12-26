//! Komendy bez interfejsu: install, remove, run, list, update, refresh.

use crate::api;
use crate::backend::{self, Env, Step};
use crate::demo::{Source, Variant};
use crate::history;
use crate::scan::{self, Installed};
use crate::search::{self, Backend, Hit};
use crate::{index, system, ubuntu};
use std::io::{BufRead, IsTerminal, Write};

pub const HELP: &str = "lpm – laghert package manager

  lpm                        interfejs z wyszukiwaniem
  lpm NAZWA                  interfejs od razu z zapytaniem
  lpm install NAZWA…   -i    zainstaluj
  lpm remove NAZWA…    -r    usuń
  lpm run NAZWA [ARG…]       uruchom zainstalowany program
  lpm list [NAZWA]     -l    wszystko, co masz zainstalowane (◆ przez lpm)
  lpm list --all             także zależności
  lpm update           -u    zaktualizuj wszystko
  lpm refresh          -ref  odśwież listy pakietów
  lpm --ver                  wersja
  lpm --demo                 przykładowe dane, instalacje na niby

  --from ŹRÓDŁO              system, flatpak, snap, ubuntu, pacman albo aur
  --nc, --no-confirm         nie pytaj o potwierdzenie";

#[derive(Debug, PartialEq)]
pub enum Cmd {
    Tui {
        query: String,
        demo: bool,
    },
    Install(Vec<String>),
    Remove(Vec<String>),
    Run(String, Vec<String>),
    /// Filtr i to, czy pokazać też zależności.
    List(String, bool),
    Update,
    Refresh,
    Version,
    Help,
    /// `search NAZWA --json`
    SearchJson(String),
    ListJson,
    /// `plan install|remove ID --from ŹRÓDŁO`
    Plan {
        remove: bool,
        id: String,
    },
}

#[derive(Debug, PartialEq)]
pub struct Args {
    pub cmd: Cmd,
    pub no_confirm: bool,
    pub from: Option<Source>,
    /// Bez terminala: `pkexec` zamiast `sudo` i żadnych pytań.
    pub gui: bool,
    /// Pod jaką nazwą zapamiętać.
    pub alias: Option<String>,
    pub no_flatpak: bool,
}

pub fn parse(args: &[String]) -> Result<Args, String> {
    let (mut no_confirm, mut demo, mut from) = (false, false, None);
    let (mut json, mut gui, mut alias, mut no_flatpak) = (false, false, None, false);
    let mut all = false;
    let mut command: Option<&str> = None;
    let mut words = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        // po `run NAZWA` wszystko należy do uruchamianego programu
        if command == Some("run") && !words.is_empty() {
            if arg != "--" {
                words.push(arg.clone());
            }
            words.extend(rest.by_ref().cloned());
            break;
        }
        let found = match arg.as_str() {
            "--nc" | "--no-confirm" => {
                no_confirm = true;
                continue;
            }
            "--demo" => {
                demo = true;
                continue;
            }
            "--all" => {
                all = true;
                continue;
            }
            "--json" => {
                json = true;
                continue;
            }
            "--gui" => {
                gui = true;
                no_confirm = true;
                continue;
            }
            "--no-flatpak" => {
                no_flatpak = true;
                continue;
            }
            "--as" => {
                alias = Some(rest.next().ok_or("po --as podaj nazwę")?.clone());
                continue;
            }
            "--from" => {
                let label = rest.next().ok_or("po --from podaj źródło")?;
                from = Some(
                    Source::from_label(label).ok_or_else(|| format!("nieznane źródło: {label}"))?,
                );
                continue;
            }
            "-h" | "--help" => "help",
            "--ver" | "--version" | "-V" => "version",
            "-i" => "install",
            "-r" => "remove",
            "-l" => "list",
            "-u" => "update",
            "-ref" => "refresh",
            // literówka w przełączniku nie może po cichu zmienić znaczenia polecenia
            a if a.starts_with('-') => return Err(format!("nieznana opcja: {a}")),
            a @ ("install" | "remove" | "run" | "list" | "update" | "refresh" | "search"
            | "plan")
                if command.is_none() && words.is_empty() =>
            {
                a
            }
            a => {
                words.push(a.to_string());
                continue;
            }
        };
        if command.is_some_and(|c| c != found) {
            return Err("podaj jedno polecenie naraz".into());
        }
        command = Some(found);
    }
    let no_extra = |cmd: Cmd| {
        if words.is_empty() {
            Ok(cmd)
        } else {
            Err(format!("niepotrzebne argumenty: {}", words.join(" ")))
        }
    };
    let cmd = match command {
        Some("search") if json => Cmd::SearchJson(words.join(" ")),
        Some("list") if json => no_extra(Cmd::ListJson)?,
        Some("plan") => match words.as_slice() {
            [what, id] if what == "install" || what == "remove" => Cmd::Plan {
                remove: what == "remove",
                id: id.clone(),
            },
            _ => return Err("użycie: lpm plan install|remove ID --from ŹRÓDŁO".into()),
        },
        Some("help") => Cmd::Help,
        Some("version") => Cmd::Version,
        Some("list") => Cmd::List(words.join(" "), all),
        Some("update") => no_extra(Cmd::Update)?,
        Some("refresh") => no_extra(Cmd::Refresh)?,
        Some("run") => match words.split_first() {
            Some((name, extra)) => Cmd::Run(name.clone(), extra.to_vec()),
            None => return Err("co uruchomić? np. lpm run vlc".into()),
        },
        // samo „lpm install” otwiera interfejs, żeby było z czego wybrać
        Some("install") if !words.is_empty() => Cmd::Install(words.clone()),
        Some("remove") if !words.is_empty() => Cmd::Remove(words.clone()),
        Some("remove") => return Err("co usunąć? np. lpm remove vlc".into()),
        _ => Cmd::Tui {
            query: words.join(" "),
            demo,
        },
    };
    Ok(Args {
        cmd,
        no_confirm,
        from,
        gui,
        alias,
        no_flatpak,
    })
}

fn paint(code: &str, text: &str) -> String {
    if std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

fn step(text: &str) {
    println!("{} {}", paint("1;38;2;255;143;208", "◆"), paint("1", text));
}

fn note(text: &str) {
    println!("  {}", paint("38;2;128;120;156", text));
}

fn ask(question: &str) -> Result<String, String> {
    if !std::io::stdin().is_terminal() {
        return Err("nie ma kogo zapytać; dodaj --no-confirm".into());
    }
    print!("{} {question} ", paint("1;38;2;255;143;208", "?"));
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut answer = String::new();
    let read = std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    // koniec wejścia (Ctrl+D) to nie zgoda
    if read == 0 {
        return Err("przerwano".into());
    }
    Ok(answer.trim().to_lowercase())
}

fn confirm(steps: &[Step], no_confirm: bool) -> Result<(), String> {
    for s in steps {
        println!(
            "{}",
            paint("38;2;166;74;203", &format!("$ {}", s.join(" ")))
        );
    }
    if no_confirm
        || matches!(
            ask("Kontynuować? [T/n]")?.as_str(),
            "" | "t" | "tak" | "y" | "yes"
        )
    {
        Ok(())
    } else {
        Err("anulowano".into())
    }
}

/// Wyłącza pytania programu, który uruchamiamy.
fn assume_yes(mut step: Step) -> Step {
    let program = step
        .iter()
        .find(|w| {
            matches!(
                w.as_str(),
                "flatpak" | "pacman" | "paru" | "yay" | "apt-get" | "dnf"
            )
        })
        .cloned();
    match program.as_deref() {
        Some("flatpak") => {
            step.retain(|w| w != "--noninteractive");
            step.push("--assumeyes".into());
        }
        Some("pacman" | "paru" | "yay") => step.push("--noconfirm".into()),
        Some("apt-get" | "dnf") => step.push("-y".into()),
        _ => {}
    }
    step
}

fn prepared(steps: Vec<Step>, no_confirm: bool) -> Vec<Step> {
    steps
        .into_iter()
        .map(|s| {
            // flatpak nie pyta: zgodę już mamy, a tak pokazuje sam postęp
            if no_confirm || s.first().is_some_and(|p| p == "flatpak") {
                assume_yes(s)
            } else {
                s
            }
        })
        .collect()
}

/// Czy wynik to dokładnie to, o co prosi nazwa. Nazwom flatpaków spoza Flathuba nie ufamy.
fn exact(hit: &Hit, name: &str) -> bool {
    let id = &hit.variant.id;
    if id == name {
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

fn backend_for(source: Source) -> Option<Backend> {
    Some(match source {
        Source::Ostree => Backend::Rpm,
        Source::Flatpak => Backend::Flatpak,
        Source::Snap => Backend::Snap,
        Source::Deb => Backend::Ubuntu,
        Source::Arch => Backend::Pacman,
        Source::Aur => Backend::Aur,
        Source::Rpm | Source::Windows => return None,
    })
}

/// Dokładne trafienia we wszystkich źródłach, z których da się tu instalować, w kolejności priorytetu.
fn candidates(env: &Env, name: &str, from: Option<Source>) -> Vec<Variant> {
    use Source::*;
    let mut found = Vec::new();
    for source in [Ostree, Flatpak, Snap, Arch, Deb, Aur] {
        if from.is_some_and(|f| f != source) {
            continue;
        }
        if let Err(why) = env.usable(source) {
            if from.is_some() {
                note(why);
            }
            continue;
        }
        let Some(backend) = backend_for(source) else {
            continue;
        };
        // AUR pytamy tylko, gdy nigdzie indziej tego nie ma albo ktoś o niego prosi
        if source == Aur && from.is_none() && !found.is_empty() {
            continue;
        }
        match backend.search(name) {
            Ok(hits) => found.extend(
                hits.into_iter()
                    .filter(|h| h.variant.source == source && exact(h, name))
                    .map(|h| h.variant),
            ),
            Err(e) => note(&format!("{}: {e}", backend.label())),
        }
        // nie pobieramy listy Ubuntu, gdy program jest już gdzie indziej
        if source == Arch && from.is_none() && !found.is_empty() {
            break;
        }
    }
    found
}

fn suggest(name: &str) {
    let mut names = Vec::new();
    for backend in [
        Backend::Flatpak,
        Backend::Pacman,
        Backend::Snap,
        Backend::Aur,
    ] {
        for hit in backend.search(name).unwrap_or_default().into_iter().take(3) {
            names.push(format!(
                "{:<8} {}",
                hit.variant.source.label(),
                hit.variant.id
            ));
        }
    }
    if !names.is_empty() {
        note("Podobne:");
        names.iter().for_each(|n| note(&format!("  {n}")));
    }
}

fn choose<T>(mut options: Vec<T>, labels: &[String], first: bool) -> Result<T, String> {
    let mut pick = 0;
    if options.len() > 1 {
        for (i, label) in labels.iter().enumerate() {
            println!(
                "  {} {label}",
                paint("1;38;2;255;143;208", &format!("{})", i + 1))
            );
        }
        if !first {
            let answer = ask(&format!("Które? [1-{}, Enter = 1]", options.len()))?;
            if !answer.is_empty() {
                pick = answer
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=options.len()).contains(n))
                    .ok_or("nie ma takiego numeru")?
                    - 1;
            }
        }
    }
    Ok(options.swap_remove(pick))
}

/// Jak wykonać polecenie.
struct How {
    from: Option<Source>,
    no_confirm: bool,
    gui: bool,
    alias: Option<String>,
}

impl How {
    /// Z okna nie ma gdzie wpisać hasła w terminalu, więc pyta okienko systemowe.
    fn adapt(&self, mut steps: Vec<Step>, source: Source) -> Result<Vec<Step>, String> {
        if !self.gui {
            return Ok(steps);
        }
        if source == Source::Aur {
            return Err("AUR instaluj w terminalu, żeby przejrzeć PKGBUILD".into());
        }
        // `sudo` w kontenerze nie pyta o hasło, więc zmieniamy tylko pierwsze słowo
        for step in &mut steps {
            if let Some(first) = step.first_mut()
                && first == "sudo"
            {
                *first = "pkexec".into();
            }
        }
        Ok(steps)
    }
}

fn install_one(env: &Env, name: &str, how: &How) -> Result<(), String> {
    let (from, no_confirm) = (how.from, how.no_confirm);
    let have = installed(env, name, from);
    if let Some(i) = have.first() {
        step(&format!(
            "{} jest już zainstalowany ({}: {})",
            i.name,
            i.source.label(),
            i.id
        ));
        note(&format!("uruchom: lpm run {name}"));
        return Ok(());
    }
    step(&format!("Szukam: {name}"));
    let found = candidates(env, name, from);
    if found.is_empty() {
        suggest(name);
        return Err(format!("nie znalazłem „{name}” do zainstalowania"));
    }
    // skryptów z AUR nie wybieramy za nikogo
    if no_confirm && from.is_none() && found[0].source == Source::Aur {
        return Err(format!(
            "„{name}” jest tylko w AUR; bez pytania zainstaluję go z --from aur"
        ));
    }
    let labels: Vec<String> = found
        .iter()
        .map(|v| format!("{:<8} {} {}", v.source.label(), v.id, v.version))
        .collect();
    if found.len() == 1 {
        note(&labels[0]);
    }
    let variant = choose(found, &labels, no_confirm)?;
    let steps = how.adapt(
        prepared(backend::install(env, &variant)?, no_confirm),
        variant.source,
    )?;
    if variant.source == Source::Ostree && system::updates_would_stop() {
        note(
            "Uwaga: po tym automatyczne aktualizacje CrystalOS (bootc upgrade) przestaną działać.",
        );
    }
    confirm(&steps, no_confirm)?;
    backend::execute(&steps)?;
    step(&format!("Zainstalowano: {name}"));
    if let Err(e) = history::add(
        how.alias.as_deref().unwrap_or(name),
        variant.source,
        &variant.id,
    ) {
        note(&format!("nie zapisałem w pamięci: {e}"));
    }
    Ok(())
}

/// Zainstalowane programy o tej nazwie, obojętne kto je zainstalował.
fn installed(env: &Env, name: &str, from: Option<Source>) -> Vec<Installed> {
    let all = scan::scan(env);
    scan::matching(&all, name)
        .into_iter()
        .filter(|i| from.is_none_or(|f| scan::family(f) == scan::family(i.source)))
        .cloned()
        .collect()
}

fn one_installed(
    env: &Env,
    name: &str,
    from: Option<Source>,
    first: bool,
) -> Result<Installed, String> {
    let found = installed(env, name, from);
    if found.is_empty() {
        return Err(format!("„{name}” nie jest zainstalowany"));
    }
    let labels: Vec<String> = found
        .iter()
        .map(|e| format!("{:<8} {}", e.source.label(), e.id))
        .collect();
    choose(found, &labels, first)
}

fn remove_one(env: &Env, name: &str, how: &How) -> Result<(), String> {
    let (from, no_confirm) = (how.from, how.no_confirm);
    // przy usuwaniu bez pytania nie zgadujemy, który z kilku
    if no_confirm && installed(env, name, from).len() > 1 {
        return Err(format!(
            "„{name}” pochodzi z kilku źródeł, wskaż jedno przez --from"
        ));
    }
    let entry = one_installed(env, name, from, false)?;
    let steps = how.adapt(
        prepared(backend::remove(env, entry.source, &entry.id)?, no_confirm),
        entry.source,
    )?;
    step(&format!("Usuwam: {name} ({})", entry.source.label()));
    confirm(&steps, no_confirm)?;
    backend::execute(&steps)?;
    step(if entry.source == Source::Ostree {
        "Usunięto, zniknie po restarcie."
    } else {
        "Usunięto."
    });
    history::forget(entry.source, &entry.id)
}

fn run_one(env: &Env, name: &str, extra: &[String], from: Option<Source>) -> Result<(), String> {
    let all = scan::scan(env);
    let wanted = |i: &&Installed| from.is_none_or(|f| scan::family(f) == scan::family(i.source));
    // uruchomienie nie wymaga pytania: bierzemy pierwsze pasujące
    let entry = match scan::matching(&all, name).into_iter().find(wanted) {
        Some(entry) => entry,
        None => {
            let close: Vec<&Installed> =
                scan::loose(&all, name).into_iter().filter(wanted).collect();
            match close.as_slice() {
                [] => {
                    return Err(format!(
                        "„{name}” nie jest zainstalowany; spróbuj lpm install {name}"
                    ));
                }
                [only] => *only,
                many => {
                    let ids: Vec<&str> = many.iter().take(8).map(|i| i.id.as_str()).collect();
                    return Err(format!("pasuje kilka: {}", ids.join(", ")));
                }
            }
        }
    };
    let (command, _) = backend::run(env, entry.source, &entry.id, extra)?;
    let (program, args) = command.split_first().ok_or("puste polecenie")?;
    note(&format!("{} ({})", entry.name, entry.source.label()));
    let status = std::process::Command::new(program)
        .args(args)
        .status()
        .map_err(|e| format!("{program}: {e}"))?;
    std::process::exit(status.code().unwrap_or(1));
}

fn list(env: &Env, filter: &str, all: bool) -> Result<(), String> {
    let filter = filter.to_lowercase();
    let shown: Vec<Installed> = scan::scan(env)
        .into_iter()
        .filter(|i| all || i.explicit)
        .filter(|i| {
            i.id.to_lowercase().contains(&filter) || i.name.to_lowercase().contains(&filter)
        })
        .collect();
    if shown.is_empty() {
        note("Nic takiego nie jest zainstalowane.");
        return Ok(());
    }
    let mut out = std::io::stdout().lock();
    let mut source = None;
    for i in &shown {
        let line = if source == Some(i.source) {
            String::new()
        } else {
            source = Some(i.source);
            let count = shown.iter().filter(|x| x.source == i.source).count();
            format!(
                "{} {}\n",
                paint("1;38;2;255;143;208", i.source.label()),
                paint("38;2;128;120;156", &format!("({count})"))
            )
        };
        let mark = if i.ours {
            paint("38;2;255;143;208", "◆")
        } else {
            paint("38;2;120;220;150", "✓")
        };
        let id = if i.id == i.name { "" } else { &i.id };
        // zamknięty potok (np. `lpm list | head`) kończy wypisywanie bez błędu
        if writeln!(out, "{line}  {mark} {:<34} {:<18} {id}", i.name, i.version).is_err() {
            return Ok(());
        }
    }
    let _ = writeln!(out, "\nrazem: {}", shown.len());
    Ok(())
}

fn words(s: &[&str]) -> Step {
    s.iter().map(|w| w.to_string()).collect()
}

fn update(env: &Env, no_confirm: bool) -> Result<(), String> {
    let mut steps = vec![words(&["flatpak", "update"])];
    if env.ostree {
        steps.push(words(&["sudo", "rpm-ostree", "upgrade"]));
    }
    if env.arch {
        steps.push(words(&["sudo", "pacman", "-Syu"]));
    }
    if env.snap {
        steps.push(words(&["sudo", "snap", "refresh"]));
    }
    // tylko kontenery, których już używasz
    let used = |source| history::load().iter().any(|e| e.source == source);
    if env.distrobox && used(Source::Deb) {
        steps.push(words(&[
            "distrobox",
            "enter",
            "lpm-ubuntu",
            "--",
            "sudo",
            "apt-get",
            "update",
        ]));
        steps.push(words(&[
            "distrobox",
            "enter",
            "lpm-ubuntu",
            "--",
            "sudo",
            "apt-get",
            "upgrade",
        ]));
    }
    if env.distrobox && !env.arch && used(Source::Arch) {
        steps.push(words(&[
            "distrobox",
            "enter",
            "lpm-arch",
            "--",
            "sudo",
            "pacman",
            "-Syu",
        ]));
    }
    let steps = prepared(steps, no_confirm);
    step("Aktualizacja wszystkiego");
    confirm(&steps, no_confirm)?;
    // błąd jednego źródła nie zatrzymuje pozostałych
    let mut failed = Vec::new();
    for s in &steps {
        if let Err(e) = backend::execute(std::slice::from_ref(s)) {
            failed.push(e);
        }
    }
    if !failed.is_empty() {
        return Err(failed.join("; "));
    }
    step("Aktualne.");
    Ok(())
}

fn refresh(env: &Env) -> Result<(), String> {
    step("Odświeżam listy pakietów");
    let flatpak = backend::execute(&[words(&["flatpak", "update", "--appstream"])]);
    let rpm = if env.ostree {
        backend::execute(&[words(&["rpm-ostree", "refresh-md"])])
    } else if search::has_dnf() {
        backend::execute(&[words(&["dnf", "makecache", "--refresh"])])
    } else {
        note("pobieram listę Fedory i RPM Fusion (ok. 22 MB)…");
        index::refresh().map(|count| note(&format!("pakietów: {count}")))
    };
    let deb = ubuntu::refresh();
    flatpak.and(rpm).and(deb)?;
    step("Gotowe.");
    Ok(())
}

pub fn run(args: Args) -> Result<(), String> {
    let Args {
        cmd,
        no_confirm,
        from,
        gui,
        alias,
        no_flatpak,
    } = args;
    let how = How {
        from,
        no_confirm,
        gui,
        alias,
    };
    match cmd {
        Cmd::SearchJson(query) => {
            println!("{}", api::search(query.trim(), no_flatpak));
            Ok(())
        }
        Cmd::ListJson => {
            println!("{}", api::list());
            Ok(())
        }
        Cmd::Plan { remove, id } => {
            let source = from.ok_or("podaj --from")?;
            println!("{}", api::plan(remove, source, &id)?);
            Ok(())
        }
        Cmd::Install(names) => {
            let env = Env::detect();
            names.iter().try_for_each(|n| install_one(&env, n, &how))
        }
        Cmd::Remove(names) => {
            let env = Env::detect();
            names.iter().try_for_each(|n| remove_one(&env, n, &how))
        }
        Cmd::Run(name, extra) => run_one(&Env::detect(), &name, &extra, from),
        Cmd::List(filter, all) => list(&Env::detect(), &filter, all),
        Cmd::Update => update(&Env::detect(), no_confirm),
        Cmd::Refresh => refresh(&Env::detect()),
        Cmd::Version => {
            println!("lpm {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Cmd::Help => {
            println!("{HELP}");
            Ok(())
        }
        Cmd::Tui { .. } => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(line: &str) -> Result<Args, String> {
        parse(
            &line
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn long_and_short_forms() {
        for line in ["install vlc htop", "-i vlc htop"] {
            assert_eq!(
                p(line).unwrap().cmd,
                Cmd::Install(vec!["vlc".into(), "htop".into()])
            );
        }
        assert_eq!(p("-r vlc").unwrap().cmd, Cmd::Remove(vec!["vlc".into()]));
        assert_eq!(p("-u").unwrap().cmd, Cmd::Update);
        assert_eq!(p("-ref").unwrap().cmd, Cmd::Refresh);
        assert_eq!(p("--ver").unwrap().cmd, Cmd::Version);
        assert_eq!(p("list").unwrap().cmd, Cmd::List(String::new(), false));
        assert_eq!(
            p("list vlc --all").unwrap().cmd,
            Cmd::List("vlc".into(), true)
        );
        assert!(p("install --nc vlc").unwrap().no_confirm);
        assert_eq!(p("-i htop --from pacman").unwrap().from, Some(Source::Arch));
    }

    #[test]
    fn run_passes_options_to_the_program() {
        let parsed = p("run htop -d 5 --nc").unwrap();
        assert_eq!(
            parsed.cmd,
            Cmd::Run("htop".into(), vec!["-d".into(), "5".into(), "--nc".into()])
        );
        assert!(!parsed.no_confirm);
        assert_eq!(
            p("run vlc -- a.mp4").unwrap().cmd,
            Cmd::Run("vlc".into(), vec!["a.mp4".into()])
        );
        assert!(p("run").is_err());
    }

    #[test]
    fn bare_install_and_search_open_the_interface() {
        assert_eq!(
            p("install").unwrap().cmd,
            Cmd::Tui {
                query: String::new(),
                demo: false
            }
        );
        assert_eq!(
            p("steam").unwrap().cmd,
            Cmd::Tui {
                query: "steam".into(),
                demo: false
            }
        );
    }

    #[test]
    fn mistakes_are_errors() {
        assert!(p("install vlc --no-confrim").is_err());
        assert!(p("-i -r vlc").is_err());
        assert!(p("update vlc").is_err());
        assert!(p("remove").is_err());
        assert!(p("-i vlc --from brew").is_err());
    }

    #[test]
    fn names_are_trusted_only_from_flathub() {
        let mut hit = Hit {
            name: "Firefox".into(),
            summary: String::new(),
            popularity: 0.0,
            variant: Variant::new(Source::Flatpak, "org.mozilla.firefox", "1", 0),
        };
        assert!(exact(&hit, "firefox"));
        hit.variant.remote = "other".into();
        assert!(!exact(&hit, "firefox"));
        assert!(exact(&hit, "org.mozilla.firefox"));
    }

    #[test]
    fn no_confirm_reaches_the_tools() {
        assert_eq!(
            assume_yes(words(&["sudo", "pacman", "-S", "htop"]))
                .last()
                .unwrap(),
            "--noconfirm"
        );
        assert_eq!(
            assume_yes(words(&["sudo", "snap", "install", "htop"])).len(),
            4
        );
    }
}
