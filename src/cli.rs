//! Komendy bez interfejsu: install, remove, run, list, update, refresh.

use crate::api;
use crate::appimage;
use crate::backend::{self, Env, Step};
use crate::demo::Source;
use crate::pkgfile::{self, FileKind};
use crate::registry::{self, Registry, RegistryPaths};
use crate::scan::{self, Installed};
use crate::search;
use crate::show;
use crate::term::{self, note, paint, step};
use crate::pick;
use crate::{extra, history, index, journal, system, ubuntu, windows};
use serde_json::json;
use std::io::{BufRead, IsTerminal, Write};

#[derive(Debug, PartialEq)]
pub enum Cmd {
    Tui {
        query: String,
        demo: bool,
    },
    Install(Vec<String>),
    Aur(String),
    Setup(FileKind),
    Remove(Vec<String>),
    Run(String, Vec<String>),
    /// Filtr i to, czy pokazać też zależności.
    List(String, bool),
    Update,
    Refresh,
    Migrate,
    Version,
    Help,
    /// `search NAZWA --json`
    SearchJson(String),
    /// Nazwa i czy pokazać wszystko.
    Search(String, bool),
    Info(String),
    ListJson,
    InfoJson(String),
    History,
    Undo,
    Export(Option<String>),
    Import(String),
    Clean,
    /// Bez nazwy: pokaż wstrzymane.
    Hold(Option<String>),
    Unhold(String),
    Rollback,
    Completions(String),
    /// `plan install|remove ID_OR_FILE [--from ŹRÓDŁO]`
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
    /// Tryb maszynowy JSON / NDJSON.
    pub json: bool,
    /// Pokaż, co dzieje się pod spodem.
    pub debug: bool,
    /// Pod jaką nazwą zapamiętać.
    pub alias: Option<String>,
    pub no_flatpak: bool,
    /// `update --containers`: bez aktualizacji systemu (dla okna Amethyst).
    pub containers: bool,
}

const COMMANDS: [&str; 22] = [
    "install", "remove", "run", "list", "update", "refresh", "search", "plan", "aur", "setup",
    "migrate", "info", "help", "history", "undo", "export", "import", "clean", "hold", "unhold",
    "rollback", "completions",
];
const OPTIONS: [&str; 10] = [
    "--no-confirm",
    "--demo",
    "--all",
    "--containers",
    "--debug",
    "--json",
    "--gui",
    "--vendor",
    "--help",
    "--version",
];

/// Ile liter trzeba zmienić; zamiana sąsiednich liczy się za jedną.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut d = vec![vec![0; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

/// Literówka w poleceniu. Samo jedno słowo to zwykle nazwa programu, więc tam ostrożniej.
fn meant(word: &str, alone: bool) -> Option<&'static str> {
    let (least, most) = if alone { (5, 1) } else { (3, 2) };
    if word.chars().count() < least {
        return None;
    }
    COMMANDS
        .into_iter()
        .map(|c| (distance(word, c), c))
        .filter(|&(d, _)| d > 0 && d <= most && d < word.chars().count() / 2)
        .min_by_key(|&(d, _)| d)
        .map(|(_, c)| c)
}

fn unknown_option(option: &str) -> String {
    let close = OPTIONS
        .into_iter()
        .map(|o| (distance(option, o), o))
        .filter(|&(d, _)| d <= 2)
        .min_by_key(|&(d, _)| d);
    match close {
        Some((_, o)) => format!("nieznana opcja: {option}; czy chodziło o {o}?"),
        None => format!("nieznana opcja: {option} (lista: lpm --help)"),
    }
}

fn vendor_arg(name: &str) -> Result<Source, String> {
    pick::parse_vendor(name).ok_or_else(|| {
        format!("nie znam źródła „{name}” (flathub, fedora, ubuntu, arch, aur, snap, system)")
    })
}

pub fn parse(args: &[String]) -> Result<Args, String> {
    let (mut no_confirm, mut demo, mut from) = (false, false, None);
    let (mut json, mut gui, mut alias, mut no_flatpak) = (false, false, None, false);
    let mut all = false;
    let mut debug = false;
    let mut containers = false;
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
            "--containers" => {
                containers = true;
                continue;
            }
            "--debug" => {
                debug = true;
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
            "--vendor" => {
                let name = rest.next().ok_or("po --vendor podaj źródło")?;
                from = Some(vendor_arg(name)?);
                continue;
            }
            a if a.starts_with("--vendor:") || a.starts_with("--vendor=") => {
                from = Some(vendor_arg(&a["--vendor:".len()..])?);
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
            a if a.starts_with('-') => return Err(unknown_option(a)),
            a @ ("install" | "remove" | "run" | "list" | "update" | "refresh" | "search"
            | "plan" | "aur" | "setup" | "migrate" | "info" | "history" | "undo"
            | "export" | "import" | "clean" | "hold" | "unhold" | "rollback" | "completions")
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
    if command.is_none()
        && let Some(first) = words.first()
        && let Some(meant) = meant(first, words.len() == 1)
    {
        return Err(format!(
            "nie ma polecenia „{first}”; czy chodziło o „lpm {meant}”? (szukanie: lpm search {first})"
        ));
    }
    let cmd = match command {
        Some("search") if !json && !demo && !words.is_empty() => Cmd::Search(words.join(" "), all),
        Some("info") => match words.as_slice() {
            [name] if json => Cmd::InfoJson(name.clone()),
            [name] => Cmd::Info(name.clone()),
            _ => return Err("użycie: lpm info NAZWA|NUMER".into()),
        },
        Some("search") if json => Cmd::SearchJson(words.join(" ")),
        Some("list") if json => no_extra(Cmd::ListJson)?,
        Some("plan") => match words.as_slice() {
            [what, id] if what == "install" || what == "remove" => Cmd::Plan {
                remove: what == "remove",
                id: id.clone(),
            },
            _ => return Err("użycie: lpm plan install|remove ID --from ŹRÓDŁO".into()),
        },
        Some("aur") => match words.as_slice() {
            [name] => Cmd::Aur(name.clone()),
            _ => return Err("użycie: lpm aur NAZWA".into()),
        },
        Some("setup") => match words.as_slice() {
            [kind] => Cmd::Setup(
                FileKind::parse(kind).ok_or_else(|| format!("nieznany rodzaj środowiska: {kind}"))?,
            ),
            _ => return Err("użycie: lpm setup deb|rpm|arch|aur|windows".into()),
        },
        Some("migrate") => no_extra(Cmd::Migrate)?,
        Some("help") => Cmd::Help,
        Some("history") => no_extra(Cmd::History)?,
        Some("undo") => no_extra(Cmd::Undo)?,
        Some("clean") => no_extra(Cmd::Clean)?,
        Some("rollback") => no_extra(Cmd::Rollback)?,
        Some("export") => match words.as_slice() {
            [] => Cmd::Export(None),
            [file] => Cmd::Export(Some(file.clone())),
            _ => return Err("użycie: lpm export [PLIK]".into()),
        },
        Some("import") => match words.as_slice() {
            [file] => Cmd::Import(file.clone()),
            _ => return Err("użycie: lpm import PLIK".into()),
        },
        Some("hold") => match words.as_slice() {
            [] => Cmd::Hold(None),
            [name] => Cmd::Hold(Some(name.clone())),
            _ => return Err("użycie: lpm hold [NAZWA]".into()),
        },
        Some("unhold") => match words.as_slice() {
            [name] => Cmd::Unhold(name.clone()),
            _ => return Err("użycie: lpm unhold NAZWA".into()),
        },
        Some("completions") => match words.as_slice() {
            [shell] => Cmd::Completions(shell.clone()),
            _ => return Err("użycie: lpm completions bash|zsh|fish".into()),
        },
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
        json,
        debug,
        alias,
        no_flatpak,
        containers,
    })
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

fn yes(answer: &str) -> bool {
    matches!(answer, "" | "t" | "tak" | "y" | "yes")
}

/// Pytanie o zgodę. Polecenia pod spodem widać tylko z `--debug`.
fn confirm(steps: &[Step], question: &str, no_confirm: bool) -> Result<(), String> {
    // przy --nc polecenia i tak wypisze samo uruchomienie
    if term::debug() && !no_confirm {
        for s in steps {
            println!("{}", paint("38;2;166;74;203", &format!("$ {}", s.join(" "))));
        }
    }
    if no_confirm || yes(&ask(&format!("{question} [T/n]"))?) {
        Ok(())
    } else {
        Err("anulowano".into())
    }
}

/// Skąd jest program: po ludzku, a nazwa narzędzia tylko z `--debug`.
pub fn origin(source: Source) -> &'static str {
    if term::debug() {
        source.label()
    } else {
        pick::vendor(source)
    }
}

/// „77,7 MiB”.
fn size(bytes: u64) -> String {
    if bytes < 1_048_576 {
        return format!("{} KiB", bytes.div_ceil(1024));
    }
    format!("{:.1} MiB", bytes as f64 / 1_048_576.0).replace('.', ",")
}

/// Ostrzega, gdy z pakietem zniknie coś jeszcze.
fn warn_also_removed(others: &[String]) {
    if !others.is_empty() {
        term::warn(&format!(
            "razem z nim zniknie jeszcze {}: {}",
            others.len(),
            others.join(", ")
        ));
    }
}

/// Wyłącza pytania programu, który uruchamiamy.
fn assume_yes(mut step: Step) -> Step {
    let program = step
        .iter()
        .find(|w| {
            matches!(
                w.as_str(),
                "flatpak" | "pacman" | "paru" | "yay" | "apt-get" | "dnf" | "rpm-ostree"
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
        // Bez tego instalacja z zależnościami staje na „Continue? [y/N]” i z okna zawsze pada.
        // `upgrade` i `refresh-md` nie znają tego przełącznika.
        Some("rpm-ostree") if step.iter().any(|w| w == "install" || w == "uninstall") => {
            step.push("--assumeyes".into());
        }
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

/// Jak wykonać polecenie.
#[derive(Clone)]
struct How {
    from: Option<Source>,
    no_confirm: bool,
    gui: bool,
    json: bool,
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

fn run_pkgfile_tasks(tasks: &[pkgfile::Task], json_mode: bool) -> Result<Vec<String>, String> {
    let mut output = Vec::new();
    for (i, t) in tasks.iter().enumerate() {
        if json_mode {
            api::emit(json!({
                "event": "step",
                "title": t.title,
                "index": i + 1,
                "total": tasks.len(),
            }));
        }
        let outcome = term::run(&t.title, &t.argv, true)?;
        if let Some(error) = outcome.error {
            return Err(error);
        }
        output.extend(outcome.lines);
    }
    Ok(output)
}

fn install_pkgfile(kind: FileKind, source: &str, how: &How) -> Result<(), String> {
    if kind == FileKind::AppImage && !how.json {
        return install_file(std::path::Path::new(source), how.no_confirm);
    }
    let paths = RegistryPaths::current().ok_or("brak katalogu domowego")?;
    let resolved = pkgfile::resolve_container(kind, pkgfile::container_exists);
    let mut script = None;
    if !how.json {
        step(&format!("{}: {source}", kind.label()));
        if let Some(desc) = pkgfile::describe(kind, source) {
            for line in desc.lines() {
                note(line);
            }
        }
        if kind == FileKind::AppImage {
            note("instalacja uruchamia ten plik, żeby odczytać nazwę i ikonę; instaluj tylko zaufane");
        }
        if kind == FileKind::Aur {
            script = show_pkgbuild(source);
        }
        if !how.no_confirm
            && !matches!(
                ask("Zainstalować? [T/n]")?.as_str(),
                "" | "t" | "tak" | "y" | "yes"
            )
        {
            return Err("anulowano".into());
        }
    }
    let prep = pkgfile::prepare(&paths, kind, source, resolved)?;
    let out = run_pkgfile_tasks(&prep.tasks, how.json)?;
    let rec = pkgfile::record(&paths, &prep, &out)?;
    journal::log(journal::Action::Install, rec.source, &rec.package, &rec.name);
    if let Some(raw) = &script {
        extra::remember_pkgbuild(source, raw);
    }
    if how.json {
        api::emit(json!({
            "event": "done",
            "ok": true,
            "id": rec.id,
            "name": rec.name,
            "kind": kind.short_id(),
            "source": rec.source.label(),
            "container": rec.container,
        }));
    } else {
        term::done(&format!("Zainstalowano: {}", rec.name));
    }
    Ok(())
}

fn install_one(env: &Env, name: &str, how: &How) -> Result<(), String> {
    let (from, no_confirm) = (how.from, how.no_confirm);
    if let Some(kind) = FileKind::from_path(name) {
        return install_pkgfile(kind, name, how);
    }
    let have = installed(env, name, from);
    if let Some(i) = have.first() {
        if how.json {
            api::emit(json!({
                "event": "done",
                "ok": true,
                "already_installed": true,
                "id": i.id,
                "name": i.name,
                "source": i.source.label(),
            }));
        } else {
            term::done(&format!("{} jest już zainstalowany", i.name));
            if term::debug() {
                note(&format!("{}: {}", i.source.label(), i.id));
            }
            note(&format!("uruchom: lpm run {}", how.alias.as_deref().unwrap_or(name)));
        }
        return Ok(());
    }
    let interactive = !how.json
        && !no_confirm
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal();
    let wait = if interactive {
        pick::Wait::Patience
    } else {
        pick::Wait::All
    };
    let mut found = pick::find(env, name, from, !how.json, wait)?;
    // bez pytania wolno tylko to, o co dokładnie poproszono
    if !interactive {
        found.retain(|f| f.exact);
    }
    if found.is_empty() {
        return Err(format!("nie znalazłem „{name}” do zainstalowania"));
    }
    let direct = !interactive || (found[0].exact && (from.is_some() || found.len() == 1));
    let chosen = if direct {
        0
    } else {
        step(&format!("Wyniki dla „{name}”"));
        pick::choose(&found)?.ok_or("anulowano")?
    };
    let picked = found.swap_remove(chosen);
    // skryptów z AUR nie wybieramy za nikogo
    if no_confirm && from.is_none() && picked.variant.source == Source::Aur {
        return Err(format!(
            "„{name}” jest tylko w AUR; bez pytania zainstaluję go z --vendor:aur"
        ));
    }
    // pod taką nazwą program będzie znany: wpisaną, a gdy wybrano coś innego, to jego własną
    let shown = if let Some(alias) = &how.alias {
        alias.clone()
    } else if picked.exact {
        name.to_string()
    } else {
        picked.name.clone()
    };
    let name = shown.as_str();
    let summary = picked.summary;
    let variant = picked.variant;
    let download = backend::download_size(env, variant.source, &variant.id);
    extra::check_space(
        variant.source,
        download
            .map(|(_, bytes)| bytes)
            .or_else(|| (variant.size_mb > 0).then(|| u64::from(variant.size_mb) << 20)),
    )?;
    let steps = how.adapt(
        prepared(backend::install(env, &variant)?, no_confirm),
        variant.source,
    )?;
    let mut script = None;
    if !how.json {
        println!(
            "{} {}  {}  {}",
            paint("1;38;2;255;143;208", "◆"),
            paint("1", name),
            paint("38;2;128;120;156", &variant.version),
            paint(pick::color(variant.source), origin(variant.source)),
        );
        if !summary.is_empty() {
            note(&summary);
        }
        if let Some((count, bytes)) = download {
            note(&format!("do pobrania {}, składników: {count}", size(bytes)));
        }
        if variant.source == Source::Flatpak {
            for line in extra::permissions(&variant.remote, &variant.id) {
                note(&format!("uprawnienie: {line}"));
            }
        }
        if variant.source == Source::Ostree {
            term::warn(system::layering_warning());
        }
        if variant.source == Source::Aur {
            term::warn("pakiet od społeczności, niesprawdzony: instaluj tylko, gdy mu ufasz");
            script = show_pkgbuild(&variant.id);
            // tu Enter nie wystarcza
            if !no_confirm && !matches!(ask("Zainstalować? [t/N]")?.as_str(), "t" | "tak" | "y" | "yes")
            {
                return Err("anulowano".into());
            }
            confirm(&steps, "", true)?;
        } else {
            confirm(&steps, "Zainstalować?", no_confirm)?;
        }
    }
    let label = format!("Instaluję {name}");
    if how.json {
        run_json_steps(&steps, &label)?;
        api::emit(json!({
            "event": "done",
            "ok": true,
            "id": variant.id,
            "name": how.alias.as_deref().unwrap_or(name),
            "source": variant.source.label(),
        }));
    } else {
        backend::execute(&steps, &label)?;
        term::forget_stage(steps.len());
        term::done(&format!("Zainstalowano: {name}"));
        if let Some(raw) = &script {
            extra::remember_pkgbuild(&variant.id, raw);
        }
        note(&format!("uruchom: lpm run {name}"));
    }
    if let Err(e) = history::add(
        how.alias.as_deref().unwrap_or(name),
        variant.source,
        &variant.id,
    ) && !how.json
    {
        note(&format!("nie zapisałem w pamięci: {e}"));
    }
    Ok(())
}

fn install_file(path: &std::path::Path, no_confirm: bool) -> Result<(), String> {
    if !path.is_file() {
        return Err(format!("nie ma pliku {}", path.display()));
    }
    let paths = appimage::Paths::current()?;
    let id = appimage::id_of(path)?;
    step(&format!("AppImage: {}", path.display()));
    if term::debug() {
        note(&format!("kopia: {}", paths.file(&id).display()));
    }
    if paths.file(&id).exists() {
        note("taki plik już tam jest i zostanie zastąpiony");
    }
    note("instalacja uruchamia ten plik, żeby odczytać nazwę i ikonę; instaluj tylko zaufane");
    if !no_confirm
        && !matches!(
            ask("Zainstalować? [T/n]")?.as_str(),
            "" | "t" | "tak" | "y" | "yes"
        )
    {
        return Err("anulowano".into());
    }
    let (id, name) = appimage::install(path, &paths)?;
    history::add(&name, Source::AppImage, &id)?;
    term::done(&format!("Zainstalowano: {name}"));
    note(&format!(
        "jest w menu programów; uruchom: lpm run {}",
        appimage::short_name(&id)
    ));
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

/// Numerowana lista, gdy tej nazwie odpowiada kilka zainstalowanych programów.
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
        .map(|e| format!("{:<18} {}", origin(e.source), e.id))
        .collect();
    choose(found, &labels, first)
}

/// Wpisy, które usuwa się według rejestru, a nie menedżerem pakietów systemu.
fn managed(rec: &registry::Record) -> bool {
    rec.container.is_some() || matches!(rec.source, Source::AppImage | Source::Windows)
}

/// Czy wpis z rejestru to ten sam program co znaleziony na dysku.
fn same_program(rec: &registry::Record, entry: &Installed) -> bool {
    scan::family(rec.source) == scan::family(entry.source)
        && (rec.package == entry.id
            || (rec.source == Source::AppImage
                && appimage::id_of(std::path::Path::new(&rec.package))
                    .is_ok_and(|id| id == entry.id)))
}

/// Tryb maszynowy nie ma kogo zapytać, więc zmiany tylko z wyraźną zgodą w poleceniu.
fn unconfirmed(cmd: &Cmd, json: bool, no_confirm: bool) -> bool {
    json && !no_confirm
        && matches!(
            cmd,
            Cmd::Install(_)
                | Cmd::Aur(_)
                | Cmd::Remove(_)
                | Cmd::Update
                | Cmd::Undo
                | Cmd::Import(_)
                | Cmd::Clean
                | Cmd::Rollback
        )
}

/// Kroki w trybie maszynowym: tytułem jest nazwa czynności, nie polecenie.
fn run_json_steps(steps: &[Step], label: &str) -> Result<(), String> {
    for (i, s) in steps.iter().enumerate() {
        api::emit(json!({
            "event": "step",
            "title": term::label_for(s, label),
            "index": i + 1,
            "total": steps.len(),
        }));
        backend::execute(std::slice::from_ref(s), label)?;
    }
    Ok(())
}

fn remove_one(env: &Env, name: &str, how: &How) -> Result<(), String> {
    let (from, no_confirm) = (how.from, how.no_confirm);
    let paths = RegistryPaths::current().ok_or("brak katalogu domowego")?;
    let reg = registry::load_default().unwrap_or_default();
    let wanted = |source| from.is_none_or(|f| scan::family(f) == scan::family(source));
    // Po identyfikatorze z rejestru (zgodność z `amethyst remove ID`) trafienie jest jednoznaczne.
    let by_id = reg.apps.iter().find(|r| {
        (r.id == name || r.legacy_id.as_deref() == Some(name)) && wanted(r.source)
    });
    // Po nazwie wybieramy spośród wszystkiego, co pasuje, a dopiero potem szukamy wpisu.
    let (record, entry) = match by_id {
        Some(rec) if managed(rec) => (Some(rec), None),
        other => {
            let (name, from) = other.map_or((name, from), |r| (r.package.as_str(), Some(r.source)));
            // przy usuwaniu bez pytania nie zgadujemy, który z kilku
            if no_confirm && installed(env, name, from).len() > 1 {
                return Err(format!(
                    "„{name}” jest zainstalowany w kilku miejscach; dodaj --from"
                ));
            }
            let entry = one_installed(env, name, from, false)?;
            let record = reg
                .apps
                .iter()
                .find(|r| same_program(r, &entry) && managed(r));
            (record, Some(entry))
        }
    };
    if let Some(rec) = record {
        if !how.json {
            step(&format!("Usuwam: {}", rec.name));
            if term::debug() {
                note(&rec.id);
            }
            if rec.container.is_some() {
                warn_also_removed(&backend::also_removed(
                    env,
                    rec.source,
                    &rec.package,
                    rec.container.as_deref(),
                ));
            }
            if !no_confirm && !yes(&ask("Usunąć? [T/n]")?) {
                return Err("anulowano".into());
            }
        }
        let tasks = pkgfile::removal(&paths, rec);
        run_pkgfile_tasks(&tasks, how.json)?;
        // Windows: lpm tylko otwiera Bottles i nie wie, czy program zniknął
        let entries_gone = rec.source == Source::Windows && {
            windows::refresh(&paths);
            !rec.desktop_files.is_empty()
                && rec.desktop_files.iter().all(|f| !std::path::Path::new(f).exists())
        };
        let gone = rec.source != Source::Windows
            || entries_gone
            || (!how.json
                && !no_confirm
                && matches!(
                    ask("Odinstalowany? Usunąć z listy? [t/N]")?.as_str(),
                    "t" | "tak" | "y" | "yes"
                ));
        if gone {
            let mut mutable = Registry::load_raw(&paths.apps_json())?;
            mutable.apps.retain(|a| a.id != rec.id);
            mutable.save(&paths.apps_json())?;
            journal::log(journal::Action::Remove, rec.source, &rec.package, &rec.name);
        }
        if how.json {
            api::emit(json!({
                "event": "done",
                "ok": true,
                "id": rec.id,
                "name": rec.name,
                "kept": !gone,
            }));
        } else if gone {
            term::done(&format!("Usunięto: {}", rec.name));
        } else {
            note("zostaje na liście");
        }
        return Ok(());
    }
    let entry = entry.ok_or("nie ma czego usunąć")?;
    if entry.source == Source::AppImage {
        let paths = appimage::Paths::current()?;
        if !how.json {
            step(&format!("Usuwam: {}", entry.name));
            note(&format!(
                "plik {} zostanie skasowany",
                paths.file(&entry.id).display()
            ));
        }
        if no_confirm && !entry.ours {
            return Err("tego pliku lpm nie instalował, więc bez pytania go nie skasuję".into());
        }
        if !how.json
            && !no_confirm
            && !matches!(
                ask("Usunąć? [T/n]")?.as_str(),
                "" | "t" | "tak" | "y" | "yes"
            )
        {
            return Err("anulowano".into());
        }
        appimage::remove(&entry.id, &paths)?;
        if how.json {
            api::emit(json!({ "event": "done", "ok": true, "id": entry.id, "name": entry.name }));
        } else {
            step("Usunięto.");
        }
        return history::forget(entry.source, &entry.id);
    }
    let steps = how.adapt(
        prepared(backend::remove(env, entry.source, &entry.id)?, no_confirm),
        entry.source,
    )?;
    if !how.json {
        step(&format!("Usuwam: {name}"));
        warn_also_removed(&backend::also_removed(env, entry.source, &entry.id, None));
        confirm(&steps, "Usunąć?", no_confirm)?;
    }
    let label = format!("Usuwam {name}");
    if how.json {
        run_json_steps(&steps, &label)?;
        api::emit(json!({ "event": "done", "ok": true, "id": entry.id, "name": entry.name }));
    } else {
        backend::execute(&steps, &label)?;
        term::forget_stage(steps.len());
        term::done(if entry.source == Source::Ostree {
            "Usunięto, zniknie po restarcie."
        } else {
            "Usunięto."
        });
    }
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
                // kilka pasuje: pierwszy z listy (najpierw te z lpm)
                [first, rest @ ..] => {
                    note(&format!(
                        "pasuje też {} innych, pokaże je lpm list {name}",
                        rest.len()
                    ));
                    *first
                }
            }
        }
    };
    let (command, _) = backend::run(env, entry.source, &entry.id, extra)?;
    let (program, args) = command.split_first().ok_or("puste polecenie")?;
    if term::debug() {
        note(&format!("{} ({})", entry.name, entry.source.label()));
    }
    let status = std::process::Command::new(program)
        .args(args)
        .status()
        .map_err(|e| format!("{program}: {e}"))?;
    std::process::exit(status.code().unwrap_or(1));
}

fn words(s: &[&str]) -> Step {
    s.iter().map(|w| w.to_string()).collect()
}

/// Wszystkie kroki aktualizacji i osobno krok systemu (ma własne kody wyjścia).
pub fn update_steps(env: &Env, gui: bool, only_programs: bool) -> (Vec<Step>, Option<Step>) {
    let mut steps = vec![if only_programs {
        words(&["flatpak", "update", "--user"])
    } else {
        words(&["flatpak", "update"])
    }];
    let system_step = if !only_programs && (system::is_crystalos() || env.ostree) {
        Some(system::upgrade_step(gui))
    } else {
        None
    };
    if let Some(ref s) = system_step {
        steps.push(s.clone());
    }
    if env.arch && !only_programs {
        let mut pacman = words(&["sudo", "pacman", "-Syu"]);
        pacman.extend(extra::pacman_ignore(&extra::holds()));
        steps.push(pacman);
    }
    if env.snap && !only_programs {
        steps.push(words(&["sudo", "snap", "refresh"]));
    }
    // Wszystkie używane kontenery z jednego rejestru (w tym `amethyst-*` i `lpm-*`).
    if env.distrobox {
        let reg = registry::load_default().unwrap_or_default();
        for cname in reg.used_containers() {
            steps.push(words(&["distrobox", "upgrade", &cname]));
        }
    }
    (steps, system_step)
}

/// Aktualizacja wszystkiego z interfejsu: zgoda już jest.
pub fn update_all(env: &Env) -> Result<(), String> {
    update(env, true, false, false, false).map(|_| ())
}

fn update(
    env: &Env,
    no_confirm: bool,
    gui: bool,
    json_mode: bool,
    only_programs: bool,
) -> Result<i32, String> {
    let (steps, system_step) = update_steps(env, gui, only_programs);
    let steps = prepared(steps, no_confirm);
    if !json_mode {
        step("Aktualizacja wszystkiego");
        confirm(&steps, "Zaktualizować?", no_confirm)?;
    }
    // Błąd jednego źródła nie zatrzymuje pozostałych.
    let mut failed = Vec::new();
    let mut summary = Vec::new();
    let started = std::time::Instant::now();
    let mut skipped_broken = false;
    let total = steps.len();
    for (i, s) in steps.iter().enumerate() {
        let is_system_upgrade = system_step.as_ref().is_some_and(|sys| sys == s);
        let has = |w: &str| s.iter().any(|a| a == w);
        let label = if is_system_upgrade || has("pacman") {
            "Aktualizuję system"
        } else if has("distrobox") {
            "Aktualizuję programy z innych systemów"
        } else {
            "Aktualizuję aplikacje"
        };
        if json_mode {
            api::emit(json!({
                "event": "step",
                "title": label,
                "index": i + 1,
                "total": total,
            }));
        }
        let before = failed.len();
        let shown = if total > 1 && !json_mode {
            format!("[{}/{total}] {label}", i + 1)
        } else {
            label.to_string()
        };
        if is_system_upgrade && system::is_crystalos() {
            match backend::execute_status(s, &shown) {
                Ok(code) => match system::interpret_upgrade_exit(code) {
                    system::UpgradeOutcome::Ok => {}
                    system::UpgradeOutcome::SkippedBroken => {
                        skipped_broken = true;
                        if json_mode {
                            api::emit(json!({
                                "event": "warning",
                                "code": system::EXIT_SKIPPED_BROKEN,
                                "status": "skipped_broken_version",
                                "message": "Zepsuta wersja systemu została pominięta.",
                            }));
                        } else {
                            note("Zepsuta wersja systemu została pominięta (kod 3).");
                        }
                    }
                    system::UpgradeOutcome::Failed(c) => {
                        failed.push(format!("system-action zakończył się kodem {c:?}"));
                    }
                },
                Err(e) => failed.push(e),
            }
        } else if let Err(e) = backend::execute(std::slice::from_ref(s), &shown) {
            failed.push(e);
        }
        summary.push((label, failed.len() == before));
    }
    if !json_mode && total > 1 {
        term::out("");
        for (label, ok) in &summary {
            let mark = if *ok {
                paint("38;2;120;220;150", "✓")
            } else {
                paint("38;2;245;196;81", "✗")
            };
            term::out(&format!("  {mark} {label}"));
        }
        let s = started.elapsed().as_secs();
        note(&format!("czas: {}:{:02}", s / 60, s % 60));
    }
    if !failed.is_empty() {
        return Err(failed.join("; "));
    }
    let exit_code = if skipped_broken {
        system::EXIT_SKIPPED_BROKEN
    } else {
        0
    };
    if json_mode {
        api::emit(json!({
            "event": "done",
            "ok": true,
            "code": exit_code,
            "skipped_broken_version": skipped_broken,
        }));
    } else if !skipped_broken {
        term::done("Wszystko aktualne.");
    }
    Ok(exit_code)
}

/// Pokazuje PKGBUILD (albo różnice) i oddaje treść do zapamiętania.
fn show_pkgbuild(name: &str) -> Option<String> {
    match extra::pkgbuild(name) {
        Ok((shown, raw)) => {
            term::out(&shown);
            Some(raw)
        }
        Err(e) => {
            term::warn(&format!("nie udało się pobrać PKGBUILD: {e}"));
            None
        }
    }
}

/// Instalacja dokładnie tego pakietu, bez szukania (dla `undo` i `import`).
fn install_exact(env: &Env, name: &str, source: Source, id: &str, how: &How) -> Result<(), String> {
    extra::check_space(source, None)?;
    let variant = crate::demo::Variant::new(source, id, "", 0);
    let steps = how.adapt(
        prepared(backend::install(env, &variant)?, how.no_confirm),
        source,
    )?;
    confirm(&steps, &format!("Zainstalować {name}?"), how.no_confirm)?;
    backend::execute(&steps, &format!("Instaluję {name}"))?;
    term::forget_stage(steps.len());
    term::done(&format!("Zainstalowano: {name}"));
    history::add(name, source, id)
}

fn when(time: u64) -> String {
    backend::output("date", &["-d", &format!("@{time}"), "+%Y-%m-%d %H:%M"])
        .map_or_else(|| time.to_string(), |t| t.trim().to_string())
}

fn show_history() {
    let events = journal::load();
    if events.is_empty() {
        note("jeszcze nic tu nie ma");
    }
    for e in events.iter().rev().take(30) {
        let what = match e.action {
            journal::Action::Install => "+",
            journal::Action::Remove => "-",
        };
        term::out(&format!(
            "  {}  {what} {}  {}",
            when(e.time),
            e.name,
            origin(e.source)
        ));
    }
}

fn undo(env: &Env, how: &How) -> Result<(), String> {
    let events = journal::load();
    let last = events.last().ok_or("nie ma czego cofać")?.clone();
    let how = How {
        from: Some(last.source),
        ..how.clone()
    };
    match last.action {
        journal::Action::Install => {
            step(&format!("Cofam instalację: {}", last.name));
            remove_one(env, &last.id, &how)?;
        }
        journal::Action::Remove => {
            step(&format!("Cofam usunięcie: {}", last.name));
            install_exact(env, &last.name, last.source, &last.id, &how)?;
        }
    }
    // znika i cofnięte zdarzenie, i to, które je cofnęło
    journal::truncate(events.len() - 1)
}

fn export(file: Option<String>) -> Result<(), String> {
    let programs: Vec<(String, Source, String)> = history::load()
        .into_iter()
        .filter(|e| !matches!(e.source, Source::AppImage | Source::Windows))
        .map(|e| (e.name, e.source, e.id))
        .collect();
    let text = extra::export_text(&programs);
    match file {
        Some(file) => {
            // nie nadpisujemy po cichu cudzych plików
            std::fs::File::options()
                .write(true)
                .create_new(true)
                .open(&file)
                .and_then(|mut f| f.write_all(text.as_bytes()))
                .map_err(|e| format!("{file}: {e}"))?;
            term::done(&format!("Zapisano programów: {}", programs.len()));
        }
        None => term::out(text.trim_end()),
    }
    Ok(())
}

fn import(env: &Env, file: &str, how: &How) -> Result<(), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
    let wanted: Vec<_> = extra::parse_export(&text)?
        .into_iter()
        .filter(|(name, source, _)| installed(env, name, Some(*source)).is_empty())
        .collect();
    if wanted.is_empty() {
        term::done("Wszystko z tej listy już jest.");
        return Ok(());
    }
    step("Do zainstalowania");
    for (name, source, id) in &wanted {
        term::out(&format!("  {name}  {}  {id}", origin(*source)));
    }
    if !how.no_confirm && !yes(&ask("Zainstalować wszystkie? [T/n]")?) {
        return Err("anulowano".into());
    }
    let mut failed = Vec::new();
    for (name, source, id) in wanted {
        let mut how = How {
            no_confirm: true,
            ..how.clone()
        };
        let result = if source == Source::Aur {
            // AUR zawsze z przeglądem, więc pytamy przy każdym
            how.no_confirm = false;
            let script = show_pkgbuild(&id);
            install_exact(env, &name, source, &id, &how).inspect(|()| {
                if let Some(raw) = &script {
                    extra::remember_pkgbuild(&id, raw);
                }
            })
        } else {
            install_exact(env, &name, source, &id, &how)
        };
        if let Err(e) = result {
            term::warn(&format!("{name}: {e}"));
            failed.push(name);
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(format!("nie udało się: {}", failed.join(", ")))
    }
}

fn clean(no_confirm: bool) -> Result<(), String> {
    step("Czyszczenie: nieużywane środowiska Flatpaka i pamięć podręczna lpm");
    if !no_confirm && !yes(&ask("Wyczyścić? [T/n]")?) {
        return Err("anulowano".into());
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    let home = std::path::Path::new(&home);
    let before = extra::free_space(home);
    let flatpak = backend::execute(
        &[words(&["flatpak", "uninstall", "--unused", "--assumeyes"])],
        "Czyszczę",
    );
    let cache = extra::clear_cache()?;
    note(&format!("pamięć podręczna lpm: {}", size(cache)));
    if let (Some(before), Some(after)) = (before, extra::free_space(home)) {
        note(&format!("przybyło wolnego miejsca: {}", size(after.saturating_sub(before))));
    }
    flatpak
}

fn hold(env: &Env, name: Option<String>, how: &How) -> Result<(), String> {
    let mut list = extra::holds();
    let Some(name) = name else {
        if list.is_empty() {
            note("nic nie jest wstrzymane");
        }
        for (source, id) in list {
            term::out(&format!("  {id}  {}", origin(source)));
        }
        return Ok(());
    };
    let entry = one_installed(env, &name, how.from, false)?;
    match entry.source {
        Source::Flatpak => {
            let user = crate::install::installed()
                .iter()
                .any(|(id, user)| *id == entry.id && *user);
            let scope = if user { "--user" } else { "--system" };
            backend::execute(&[words(&["flatpak", "mask", scope, &entry.id])], "Wstrzymuję")?;
        }
        // pacman dostaje --ignore przy `lpm update`
        Source::Arch | Source::Aur if env.arch => {}
        _ => return Err("wstrzymanie działa tylko dla Flatpaka i pacmana".into()),
    }
    let item = (entry.source, entry.id.clone());
    if !list.contains(&item) {
        list.push(item);
    }
    extra::save_holds(&list)?;
    term::done(&format!("Wstrzymano aktualizacje: {}", entry.name));
    Ok(())
}

fn unhold(name: &str) -> Result<(), String> {
    let mut list = extra::holds();
    let known = history::load();
    let at = list
        .iter()
        .position(|(source, id)| {
            id == name
                || known
                    .iter()
                    .any(|e| e.source == *source && e.id == *id && e.name == name)
        })
        .ok_or_else(|| format!("„{name}” nie jest wstrzymany (lista: lpm hold)"))?;
    let (source, id) = list.remove(at);
    if source == Source::Flatpak {
        let user = crate::install::installed()
            .iter()
            .any(|(i, user)| *i == id && *user);
        let scope = if user { "--user" } else { "--system" };
        backend::execute(
            &[words(&["flatpak", "mask", scope, "--remove", &id])],
            "Przywracam",
        )?;
    }
    extra::save_holds(&list)?;
    term::done(&format!("Znowu aktualizowany: {id}"));
    Ok(())
}

/// Suma kontrolna bieżącego i poprzedniego systemu.
fn deployments(json: &str) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let list = value["deployments"].as_array()?;
    let at = list.iter().position(|d| d["booted"] == true)?;
    let sum = |d: &serde_json::Value| d["checksum"].as_str().map(str::to_string);
    Some((sum(&list[at])?, sum(list.get(at + 1)?)?))
}

fn rollback(env: &Env, how: &How) -> Result<(), String> {
    if !env.ostree {
        return Err("rollback działa tylko na systemie atomowym (rpm-ostree)".into());
    }
    let status = backend::output("rpm-ostree", &["status", "--json"])
        .ok_or("nie mogę odczytać stanu systemu")?;
    let (now, previous) = deployments(&status).ok_or("nie ma poprzedniej wersji systemu")?;
    step("Powrót do poprzedniej wersji systemu");
    if let Some(diff) = backend::output("rpm-ostree", &["db", "diff", &now, &previous]) {
        term::out(diff.trim_end());
    }
    let program = if how.gui { "pkexec" } else { "sudo" };
    let steps = vec![words(&[program, "rpm-ostree", "rollback"])];
    confirm(&steps, "Wrócić do niej?", how.no_confirm)?;
    backend::execute(&steps, "Przywracam")?;
    term::done("Gotowe. Zmiana zadziała po restarcie.");
    Ok(())
}

fn refresh(env: &Env) -> Result<(), String> {
    step("Odświeżam listy");
    let label = "Odświeżam listy";
    let flatpak = backend::execute(&[words(&["flatpak", "update", "--appstream"])], label);
    let rpm = if env.ostree {
        backend::execute(&[words(&["rpm-ostree", "refresh-md"])], label)
    } else if search::has_dnf() {
        backend::execute(&[words(&["dnf", "makecache", "--refresh"])], label)
    } else {
        note("pobieram listę pakietów (ok. 22 MB)…");
        index::refresh().map(|count| note(&format!("pakietów: {count}")))
    };
    let deb = ubuntu::refresh();
    flatpak.and(rpm).and(deb)?;
    term::done("Gotowe.");
    Ok(())
}

pub fn run(args: Args) -> Result<i32, String> {
    let Args {
        cmd,
        no_confirm,
        from,
        gui,
        json,
        debug: _,
        alias,
        no_flatpak,
        containers,
    } = args;
    let how = How {
        from,
        no_confirm,
        gui,
        json,
        alias,
    };
    let result = match cmd {
        ref c if unconfirmed(c, json, no_confirm) => {
            Err("z --json dodaj --no-confirm albo --gui".into())
        }
        Cmd::SearchJson(query) => {
            term::out(&api::search(query.trim(), no_flatpak).to_string());
            Ok(0)
        }
        Cmd::ListJson => {
            term::out(&api::list().to_string());
            Ok(0)
        }
        Cmd::Plan { remove, id } => {
            if !remove && FileKind::from_path(&id).is_some() {
                println!("{}", api::plan_file(&id)?);
                Ok(0)
            } else {
                let source = from.ok_or("podaj --from")?;
                println!("{}", api::plan(remove, source, &id)?);
                Ok(0)
            }
        }
        Cmd::Install(names) => {
            let env = Env::detect();
            // numery czytamy przed instalacją: wszystkie z tego samego wyszukiwania
            names
                .iter()
                .map(|n| match n.parse::<usize>() {
                    Ok(number) if !how.json => show::numbered(number).map(|p| {
                        let how = How {
                            from: Some(p.source),
                            alias: how.alias.clone().or(Some(p.name)),
                            ..how.clone()
                        };
                        (p.id, how)
                    }),
                    _ => Ok((n.clone(), how.clone())),
                })
                .collect::<Result<Vec<_>, _>>()
                .and_then(|wanted| {
                    wanted
                        .iter()
                        .try_for_each(|(name, how)| install_one(&env, name, how))
                })
                .map(|()| 0)
        }
        Cmd::Search(query, all) => {
            show::search(&Env::detect(), query.trim(), from, all).map(|()| 0)
        }
        Cmd::Info(name) => show::info(&Env::detect(), &name, from).map(|()| 0),
        Cmd::InfoJson(name) => {
            term::out(&api::info(name.trim())?.to_string());
            Ok(0)
        }
        Cmd::History => {
            show_history();
            Ok(0)
        }
        Cmd::Undo => undo(&Env::detect(), &how).map(|()| 0),
        Cmd::Export(file) => export(file).map(|()| 0),
        Cmd::Import(file) => import(&Env::detect(), &file, &how).map(|()| 0),
        Cmd::Clean => clean(no_confirm).map(|()| 0),
        Cmd::Hold(name) => hold(&Env::detect(), name, &how).map(|()| 0),
        Cmd::Unhold(name) => unhold(&name).map(|()| 0),
        Cmd::Rollback => rollback(&Env::detect(), &how).map(|()| 0),
        Cmd::Completions(shell) => {
            term::out(extra::completions(&shell)?.trim_end());
            Ok(0)
        }
        Cmd::Aur(name) => install_pkgfile(FileKind::Aur, &name, &how).map(|()| 0),
        Cmd::Setup(kind) => {
            let tasks = pkgfile::setup(kind);
            if tasks.is_empty() {
                if json {
                    api::emit(json!({ "event": "done", "ok": true, "kind": kind.short_id(), "note": "nie wymaga przygotowania" }));
                } else {
                    note("To środowisko nie wymaga dodatkowego przygotowania.");
                }
                Ok(0)
            } else {
                run_pkgfile_tasks(&tasks, json)?;
                // uzupełnia też wpisy programów zainstalowanych wcześniej
                if kind == FileKind::Windows
                    && let Some(paths) = RegistryPaths::current()
                {
                    windows::refresh(&paths);
                }
                if json {
                    api::emit(json!({ "event": "done", "ok": true, "kind": kind.short_id() }));
                } else {
                    step(&format!("Gotowe: {}", kind.label()));
                }
                Ok(0)
            }
        }
        Cmd::Migrate => {
            let paths = RegistryPaths::current().ok_or("brak katalogu domowego")?;
            let report = registry::migrate(&paths)?;
            if json {
                api::emit(json!({
                    "event": "done",
                    "ok": true,
                    "migrated_amethyst": report.migrated_amethyst,
                    "migrated_tsv": report.migrated_tsv,
                    "warnings": report.warnings,
                }));
            } else {
                step(&format!(
                    "Przeniesiono z Amethystem: {}, z installed.tsv: {}",
                    report.migrated_amethyst, report.migrated_tsv
                ));
                for w in report.warnings {
                    note(&w);
                }
            }
            Ok(0)
        }
        Cmd::Remove(names) => {
            let env = Env::detect();
            names
                .iter()
                .try_for_each(|n| remove_one(&env, n, &how))
                .map(|()| 0)
        }
        Cmd::Run(name, extra) => run_one(&Env::detect(), &name, &extra, from).map(|()| 0),
        Cmd::List(filter, all) => show::list(&Env::detect(), &filter, all).map(|()| 0),
        Cmd::Update => update(&Env::detect(), no_confirm, gui, json, containers),
        Cmd::Refresh => refresh(&Env::detect()).map(|()| 0),
        Cmd::Version => {
            term::out(concat!("lpm ", env!("CARGO_PKG_VERSION")));
            Ok(0)
        }
        Cmd::Help => {
            show::help();
            Ok(0)
        }
        Cmd::Tui { .. } => Ok(0),
    };
    if let Err(ref e) = result
        && json
    {
        api::emit(json!({ "event": "error", "message": e }));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::Variant;
    use crate::search::Hit;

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
    fn typos_get_a_hint_and_program_names_do_not() {
        assert!(p("serach vlc").unwrap_err().contains("lpm search"));
        assert!(p("instal vlc").unwrap_err().contains("lpm install"));
        assert!(p("updat").unwrap_err().contains("lpm update"));
        assert!(p("--jsno").unwrap_err().contains("--json"));
        for name in ["steam", "helm", "vlc", "gimp", "visual studio", "obs studio", "heroic"] {
            assert!(matches!(p(name).unwrap().cmd, Cmd::Tui { .. }), "{name}");
        }
        assert_eq!(p("search vlc").unwrap().cmd, Cmd::Search("vlc".into(), false));
        assert_eq!(p("info 2").unwrap().cmd, Cmd::Info("2".into()));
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
        assert!(pick::exact(&hit, "firefox"));
        hit.variant.remote = "other".into();
        assert!(!pick::exact(&hit, "firefox"));
        assert!(pick::exact(&hit, "org.mozilla.firefox"));
    }

    #[test]
    fn json_changes_need_consent() {
        let refused = |line: &str| {
            let a = p(line).unwrap();
            unconfirmed(&a.cmd, a.json, a.no_confirm)
        };
        for line in ["remove x --json", "install x --json", "aur x --json", "update --json"] {
            assert!(refused(line), "{line}");
        }
        for line in ["remove x --json --gui", "remove x --json --nc", "list --json", "remove x"] {
            assert!(!refused(line), "{line}");
        }
    }

    #[test]
    fn upgrade_gets_no_assumeyes() {
        let upgrade = words(&["sudo", "rpm-ostree", "upgrade"]);
        assert_eq!(assume_yes(upgrade.clone()), upgrade);
    }

    #[test]
    fn system_install_does_not_stop_to_ask() {
        let step = assume_yes(words(&["sudo", "rpm-ostree", "install", "--idempotent", "--apply-live", "cowsay"]));
        assert_eq!(step.last().map(String::as_str), Some("--assumeyes"));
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

    #[test]
    fn amethyst_equivalent_commands_parse() {
        assert_eq!(p("aur paru-bin").unwrap().cmd, Cmd::Aur("paru-bin".into()));
        assert_eq!(p("setup deb").unwrap().cmd, Cmd::Setup(FileKind::Deb));
        assert_eq!(p("setup rpm").unwrap().cmd, Cmd::Setup(FileKind::Rpm));
        assert_eq!(p("setup aur").unwrap().cmd, Cmd::Setup(FileKind::Aur));
        assert_eq!(p("setup arch").unwrap().cmd, Cmd::Setup(FileKind::Arch));
        assert_eq!(p("setup windows").unwrap().cmd, Cmd::Setup(FileKind::Windows));
        assert_eq!(p("migrate").unwrap().cmd, Cmd::Migrate);
        let parsed = p("install /tmp/a.deb --gui --json").unwrap();
        assert!(parsed.gui && parsed.json && parsed.no_confirm);
        assert_eq!(parsed.cmd, Cmd::Install(vec!["/tmp/a.deb".into()]));
        assert!(p("setup nieznany").is_err());
    }
}
