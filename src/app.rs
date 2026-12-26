//! Stan programu, wyszukiwanie i obsługa klawiszy.

use crate::backend::{self, Env, Step};
use crate::demo::{Package, Source, Variant, catalog};
use crate::history;
use crate::install;
use crate::scan::{self, Installed};
use crate::search::{self, Backend, Reply};
use crate::system;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Search,
    Installed,
    Updates,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Install,
    Remove,
    Update,
}

/// Jedna zmiana w katalogu, stosowana po zakończeniu zadania.
#[derive(Clone)]
pub struct Change {
    pub package: usize,
    pub source: Source,
    pub action: Action,
}

pub struct Job {
    pub title: String,
    pub commands: Vec<String>,
    pub changes: Vec<Change>,
    /// 0..=100
    pub progress: u16,
    /// Argumenty `flatpak`, gdy zadanie ma się naprawdę wykonać (postęp widać w oknie).
    pub real: Option<Vec<String>>,
    /// Kroki, które potrzebują terminala (hasło, pytania).
    pub steps: Option<Vec<Step>>,
    /// Ostrzeżenie pokazywane przed potwierdzeniem.
    pub warning: Option<&'static str>,
    /// Co jeszcze zniknie przy usuwaniu.
    pub also: Option<String>,
}

pub enum Modal {
    None,
    Confirm(Job),
    Running(Job),
    /// Prawdziwa instalacja albo usuwanie flatpaka.
    Installing(Job, install::Running),
    /// Czeka, aż pętla główna odda terminal.
    Terminal(Job),
    /// Program uruchamiany w tym terminalu.
    Launch(Step),
    Done(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Idle,
    Searching,
    Found(usize),
    Failed,
}

/// Prawdziwe wyszukiwanie (tylko odczyt).
pub struct Live {
    tx: Sender<Reply>,
    rx: Receiver<Reply>,
    generation: u64,
    /// Kiedy wysłać zapytanie: chwila po ostatnim klawiszu.
    due: Option<Instant>,
    pub status: [(Backend, Status); 6],
    pub errors: Vec<String>,
    pub env: Env,
    pub history: Vec<history::Entry>,
    /// Wszystko, co jest zainstalowane, także nie przez lpm.
    pub have: Vec<Installed>,
}

impl Live {
    fn status_all(status: Status) -> [(Backend, Status); 6] {
        search::BACKENDS.map(|b| (b, status))
    }

    fn mark(&self, pkg: &mut Package) {
        pkg.installed = pkg
            .variants
            .iter()
            .find(|v| {
                self.have
                    .iter()
                    .any(|i| scan::family(i.source) == scan::family(v.source) && i.id == v.id)
            })
            .map(|v| v.source);
    }

    /// Po każdej zmianie stan czytamy od nowa z systemu.
    fn rescan(&mut self) {
        self.history = history::load();
        self.have = scan::scan(&self.env);
    }

    /// Lista „Zainstalowane”: wszystko zainstalowane celowo, najpierw to od lpm.
    fn remembered(&self) -> Vec<Package> {
        let mut all: Vec<&Installed> = self.have.iter().filter(|i| i.explicit).collect();
        all.sort_by_key(|i| !i.ours);
        all.into_iter()
            .map(|i| Package {
                name: i.name.clone(),
                summary: if i.ours {
                    "zainstalowany przez lpm".into()
                } else {
                    "był już w systemie".into()
                },
                variants: vec![Variant::new(i.source, &i.id, &i.version, 0)],
                installed: Some(i.source),
                update: None,
                popularity: 0.0,
            })
            .collect()
    }
}

pub struct App {
    /// `None`: demo na przykładowych danych.
    pub live: Option<Live>,
    pub packages: Vec<Package>,
    pub view: View,
    pub query: String,
    pub results: Vec<usize>,
    pub selected: usize,
    /// Wybrane źródło zaznaczonego pakietu.
    pub source: usize,
    pub modal: Modal,
    pub tick: u64,
    pub quit: bool,
    /// Klatki, w których coś się pojawiło: od nich liczą się animacje.
    pub results_at: u64,
    pub modal_at: u64,
    shown: (u8, usize, usize),
}

/// Im mniej, tym lepsze trafienie. `None`: nie pasuje.
fn score(pkg: &Package, query: &str) -> Option<u32> {
    let q = query.to_lowercase();
    let name = pkg.name.to_lowercase();
    if q.is_empty() || name == q {
        return Some(0);
    }
    if name.starts_with(&q) {
        return Some(1);
    }
    if name.contains(&q)
        || pkg
            .variants
            .iter()
            .any(|v| v.id.to_lowercase().contains(&q))
    {
        return Some(2);
    }
    if pkg.summary.to_lowercase().contains(&q) {
        return Some(3);
    }
    // litery po kolei, np. „ffx” → firefox (przy jednej–dwóch to za dużo przypadkowych trafień)
    let mut rest = name.chars();
    (q.chars().count() >= 3 && q.chars().all(|c| rest.any(|n| n == c))).then_some(4)
}

impl App {
    pub fn new(query: &str) -> Self {
        let mut app = App {
            live: None,
            packages: catalog(),
            view: View::Search,
            query: query.to_string(),
            results: Vec::new(),
            selected: 0,
            source: 0,
            modal: Modal::None,
            tick: 0,
            quit: false,
            results_at: 0,
            modal_at: 0,
            shown: (0, 0, 0),
        };
        app.refresh();
        app
    }

    pub fn live(query: &str) -> Self {
        search::warm_up();
        let mut app = App::new("");
        let (tx, rx) = channel();
        app.live = Some(Live {
            tx,
            rx,
            generation: 0,
            due: None,
            status: Live::status_all(Status::Idle),
            errors: Vec::new(),
            have: scan::scan(&Env::detect()),
            env: Env::detect(),
            history: history::load(),
        });
        app.packages.clear();
        app.query = query.to_string();
        app.query_changed();
        app
    }

    fn query_changed(&mut self) {
        self.selected = 0;
        if let Some(live) = &mut self.live
            && self.view == View::Search
        {
            // stare wyniki nie pasują już do tego, co jest w polu
            live.generation += 1;
            live.status = Live::status_all(Status::Idle);
            live.errors.clear();
            live.due = (self.query.trim().chars().count() >= search::MIN_QUERY)
                .then(|| Instant::now() + Duration::from_millis(250));
            self.packages.clear();
        }
        self.refresh();
    }

    /// Wysyła odłożone zapytanie i zbiera to, co już przyszło.
    fn poll_search(&mut self) {
        let Some(live) = &mut self.live else { return };
        if live.due.is_some_and(|due| Instant::now() >= due) {
            live.due = None;
            live.status = Live::status_all(Status::Searching);
            search::spawn(self.query.trim(), live.generation, &live.tx);
        }
        // w otwartym oknie numery na liście muszą zostać te same
        if !matches!(self.modal, Modal::None) {
            return;
        }
        let mut changed = false;
        let keep = self
            .results
            .get(self.selected)
            .map(|&i| self.packages[i].name.clone())
            .filter(|_| self.selected > 0);
        while let Ok(reply) = live.rx.try_recv() {
            if reply.generation != live.generation {
                continue;
            }
            let status = match reply.result {
                Ok(hits) => {
                    let count = hits.len();
                    search::merge(&mut self.packages, hits);
                    Status::Found(count)
                }
                Err(e) => {
                    live.errors.push(format!("{}: {e}", reply.backend.label()));
                    Status::Failed
                }
            };
            for (backend, slot) in &mut live.status {
                if *backend == reply.backend {
                    *slot = status;
                }
            }
            changed = true;
        }
        if !changed {
            return;
        }
        for pkg in &mut self.packages {
            live.mark(pkg);
        }
        self.refresh();
        // zaznaczenie zostaje na tym samym programie, gdy dochodzą kolejne wyniki
        if let Some(row) = keep.and_then(|name| {
            self.results
                .iter()
                .position(|&i| self.packages[i].name == name)
        }) {
            self.selected = row;
            self.reset_source();
        }
    }

    pub fn refresh(&mut self) {
        let live = self.live.is_some();
        let mut found: Vec<(u32, usize)> = self
            .packages
            .iter()
            .enumerate()
            .filter(|(_, p)| match self.view {
                View::Search => true,
                View::Installed => p.installed.is_some(),
                View::Updates => p.update.is_some(),
            })
            // prawdziwe źródła same filtrują (także po identyfikatorze), więc niczego nie odrzucamy
            .filter_map(|(i, p)| score(p, &self.query).or(live.then_some(4)).map(|s| (s, i)))
            .collect();
        // bez zapytania zostaje kolejność katalogu (najpopularniejsze na górze)
        if !self.query.is_empty() {
            let p = &self.packages;
            found.sort_by(|&(sa, a), &(sb, b)| {
                sa.cmp(&sb)
                    .then(p[b].variants.len().cmp(&p[a].variants.len()))
                    .then(p[b].popularity.total_cmp(&p[a].popularity))
                    .then(p[a].name.cmp(&p[b].name))
            });
        }
        self.results = found.into_iter().map(|(_, i)| i).collect();
        self.selected = self.selected.min(self.results.len().saturating_sub(1));
        self.reset_source();
    }

    pub fn current(&self) -> Option<&Package> {
        self.results.get(self.selected).map(|&i| &self.packages[i])
    }

    /// Domyślnie zainstalowane źródło, a bez niego pierwsze wg priorytetu.
    fn reset_source(&mut self) {
        self.source = self
            .current()
            .and_then(|p| {
                p.variants
                    .iter()
                    .position(|v| Some(v.source) == p.installed)
            })
            .unwrap_or(0);
    }

    fn move_selection(&mut self, step: isize) {
        if self.results.is_empty() {
            return;
        }
        let n = self.results.len() as isize;
        self.selected = (self.selected as isize + step).rem_euclid(n) as usize;
        self.reset_source();
    }

    fn move_source(&mut self, step: isize) {
        let n = self.current().map_or(0, |p| p.variants.len()) as isize;
        if n > 0 {
            self.source = (self.source as isize + step).rem_euclid(n) as usize;
        }
    }

    fn switch_view(&mut self, view: View) {
        self.view = view;
        self.query.clear();
        self.selected = 0;
        self.results_at = self.tick;
        if let Some(live) = &mut self.live {
            live.generation += 1;
            live.due = None;
            live.status = Live::status_all(Status::Idle);
            live.errors.clear();
            self.packages = if view == View::Installed {
                live.rescan();
                live.remembered()
            } else {
                Vec::new()
            };
        }
        self.refresh();
    }

    /// Instaluje wybrane źródło; gdy to ono jest już zainstalowane, proponuje aktualizację lub usunięcie.
    fn ask_primary(&mut self) {
        let Some(&index) = self.results.get(self.selected) else {
            return;
        };
        let pkg = &self.packages[index];
        let variant = &pkg.variants[self.source];
        if self.live.is_some() && pkg.installed == Some(variant.source) {
            self.launch(index);
            return;
        }
        let action = match pkg.installed {
            Some(s) if s == variant.source && pkg.update.is_some() => Action::Update,
            Some(s) if s == variant.source => Action::Remove,
            // druga kopia z innego źródła tylko by się myliła
            Some(s) => {
                self.modal = Modal::Done(format!(
                    "{} jest już zainstalowany ({}). Najpierw go usuń [Del].",
                    pkg.name,
                    crate::cli::origin(s)
                ));
                return;
            }
            None => Action::Install,
        };
        self.ask(index, variant.source, action);
    }

    fn ask(&mut self, index: usize, source: Source, action: Action) {
        let pkg = &self.packages[index];
        let Some(variant) = pkg.variants.iter().find(|v| v.source == source) else {
            return;
        };
        let (verb, commands) = match action {
            Action::Install => ("Instalacja", source.install_commands(variant)),
            Action::Remove => ("Usuwanie", source.remove_commands(&variant.id)),
            Action::Update => ("Aktualizacja", source.install_commands(variant)),
        };
        let title = if crate::term::debug() {
            format!("{verb}: {} ({})", pkg.name, source.label())
        } else {
            format!("{verb}: {}", pkg.name)
        };
        let mut commands = commands;
        let (mut real, mut steps, mut warning) = (None, None, None);
        let mut also = None;
        if let Some(live) = &self.live {
            let built = if action == Action::Remove {
                backend::remove(&live.env, source, &variant.id)
            } else {
                backend::install(&live.env, variant)
            };
            let built = match built {
                Ok(built) => built,
                Err(e) => {
                    self.modal = Modal::Done(e);
                    return;
                }
            };
            // pokazujemy dokładnie to, co zostanie uruchomione
            commands = built.iter().map(|s| s.join(" ")).collect();
            warning = match (source, action) {
                (Source::Ostree, Action::Remove) => {
                    Some("Pakiet zniknie z systemu dopiero po restarcie.")
                }
                (Source::Ostree, _) if system::updates_would_stop() => Some(
                    "Po tej instalacji automatyczne aktualizacje CrystalOS (bootc upgrade) przestaną działać.",
                ),
                (Source::Aur, Action::Install) => Some(if crate::term::debug() {
                    "AUR to skrypty od użytkowników: przeczytaj PKGBUILD, gdy paru o to zapyta."
                } else {
                    "Pakiet od społeczności, niesprawdzony: instaluj tylko, gdy mu ufasz."
                }),
                _ => None,
            };
            let others = if action == Action::Remove {
                backend::also_removed(&live.env, source, &variant.id, None)
            } else {
                Vec::new()
            };
            if !others.is_empty() {
                also = Some(format!("Razem z nim zniknie jeszcze: {}", others.join(", ")));
            }
            if source == Source::Flatpak {
                real = built.into_iter().next().map(|mut s| s.split_off(1));
            } else {
                steps = Some(built);
            }
        }
        self.modal = Modal::Confirm(Job {
            title,
            steps,
            warning,
            also,
            real,
            commands,
            changes: vec![Change {
                package: index,
                source,
                action,
            }],
            progress: 0,
        });
    }

    /// Uruchamia zainstalowany program.
    fn launch(&mut self, index: usize) {
        let Some(live) = &self.live else { return };
        let pkg = &self.packages[index];
        let Some(source) = pkg.installed else { return };
        let Some(variant) = pkg.variants.iter().find(|v| v.source == source) else {
            return;
        };
        let (command, terminal) = match backend::run(&live.env, source, &variant.id, &[]) {
            Ok(found) => found,
            Err(e) => {
                self.modal = Modal::Done(e);
                return;
            }
        };
        // programy z oknem startują w tle; reszta dostaje ten terminal
        self.modal = if terminal {
            Modal::Launch(command)
        } else {
            match detached(&command) {
                Ok(()) => Modal::Done(format!("Uruchomiono: {}", pkg.name)),
                Err(e) => Modal::Done(e),
            }
        };
    }

    fn ask_remove(&mut self) {
        let Some(&index) = self.results.get(self.selected) else {
            return;
        };
        if let Some(source) = self.packages[index].installed {
            self.ask(index, source, Action::Remove);
        }
    }

    fn ask_update_all(&mut self) {
        let mut commands = Vec::new();
        let mut changes = Vec::new();
        for (index, pkg) in self.packages.iter().enumerate() {
            let (Some(source), Some(_)) = (pkg.installed, pkg.update) else {
                continue;
            };
            if let Some(v) = pkg.variants.iter().find(|v| v.source == source) {
                commands.extend(source.install_commands(v));
                changes.push(Change {
                    package: index,
                    source,
                    action: Action::Update,
                });
            }
        }
        self.modal = if changes.is_empty() {
            Modal::Done("Wszystko jest aktualne.".into())
        } else {
            Modal::Confirm(Job {
                title: format!("Aktualizacja {} programów", changes.len()),
                commands,
                changes,
                progress: 0,
                real: None,
                steps: None,
                warning: None,
                also: None,
            })
        };
    }

    pub fn key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') && !matches!(self.modal, Modal::Installing(..)) {
            self.quit = true;
            return;
        }
        match std::mem::replace(&mut self.modal, Modal::None) {
            Modal::Confirm(job) => match key.code {
                KeyCode::Enter if job.real.is_some() => {
                    let args = job.real.clone().unwrap_or_default();
                    self.modal = match install::Running::start("flatpak", &args) {
                        Ok(running) => Modal::Installing(job, running),
                        Err(e) => Modal::Done(e),
                    };
                }
                KeyCode::Enter if job.steps.is_some() => self.modal = Modal::Terminal(job),
                KeyCode::Enter => self.modal = Modal::Running(job),
                KeyCode::Esc => {}
                _ => self.modal = Modal::Confirm(job),
            },
            Modal::Installing(job, running) => {
                if key.code == KeyCode::Esc || (ctrl && key.code == KeyCode::Char('c')) {
                    // upuszczenie `running` zabija proces
                    self.modal = Modal::Done(format!("Przerwano. {}", job.title));
                } else {
                    self.modal = Modal::Installing(job, running);
                }
            }
            Modal::Terminal(job) => self.modal = Modal::Terminal(job),
            Modal::Launch(command) => self.modal = Modal::Launch(command),
            // symulowanego zadania nie przerywamy
            Modal::Running(job) => self.modal = Modal::Running(job),
            Modal::Done(text) => {
                if !matches!(key.code, KeyCode::Enter | KeyCode::Esc) {
                    self.modal = Modal::Done(text);
                }
            }
            Modal::None => match key.code {
                KeyCode::Up => self.move_selection(-1),
                KeyCode::Down => self.move_selection(1),
                KeyCode::Left => self.move_source(-1),
                KeyCode::Right => self.move_source(1),
                KeyCode::Tab => self.switch_view(match self.view {
                    View::Search => View::Installed,
                    View::Installed if self.live.is_some() => View::Search,
                    View::Installed => View::Updates,
                    View::Updates => View::Search,
                }),
                KeyCode::Enter => self.ask_primary(),
                KeyCode::Delete => self.ask_remove(),
                KeyCode::Char('u') if ctrl && self.live.is_none() => self.ask_update_all(),
                KeyCode::Char(c) if !ctrl => {
                    self.query.push(c);
                    self.query_changed();
                }
                KeyCode::Backspace => {
                    self.query.pop();
                    self.query_changed();
                }
                KeyCode::Esc if self.query.is_empty() => self.quit = true,
                KeyCode::Esc => {
                    self.query.clear();
                    self.query_changed();
                }
                _ => {}
            },
        }
    }

    fn poll_install(&mut self) {
        let Modal::Installing(job, running) = &mut self.modal else {
            return;
        };
        let Some(result) = running.poll() else { return };
        let (title, changes) = (job.title.clone(), job.changes.clone());
        self.finish_install(title, changes, result);
    }

    /// Kroki, dla których trzeba teraz oddać terminal.
    pub fn terminal_job(&self) -> Option<Vec<Step>> {
        match &self.modal {
            Modal::Terminal(job) => job.steps.clone(),
            Modal::Launch(command) => Some(vec![command.clone()]),
            _ => None,
        }
    }

    pub fn finish_terminal(&mut self, result: Result<(), String>) {
        match std::mem::replace(&mut self.modal, Modal::None) {
            Modal::Terminal(job) => self.finish_install(job.title, job.changes, result),
            _ => {
                if let Err(e) = result {
                    self.modal = Modal::Done(e);
                }
            }
        }
    }

    fn finish_install(&mut self, title: String, changes: Vec<Change>, result: Result<(), String>) {
        if let Err(e) = result {
            self.modal = Modal::Done(format!("Nie udało się: {e}"));
            return;
        }
        let mut problem = None;
        if let Some(live) = &mut self.live {
            for change in &changes {
                let pkg = &self.packages[change.package];
                let Some(v) = pkg.variants.iter().find(|v| v.source == change.source) else {
                    continue;
                };
                let saved = if change.action == Action::Remove {
                    history::forget(change.source, &v.id)
                } else {
                    history::add(&pkg.name, change.source, &v.id)
                };
                problem = problem.or(saved.err());
            }
            // stan czytamy od nowa z systemu, zamiast zgadywać
            live.rescan();
            if self.view == View::Installed {
                self.packages = live.remembered();
            } else {
                for change in &changes {
                    live.mark(&mut self.packages[change.package]);
                }
            }
        }
        self.refresh();
        self.modal = Modal::Done(match problem {
            Some(e) => format!("Gotowe, ale nie zapisałem tego w pamięci: {e}"),
            None => format!("Gotowe. {title}"),
        });
    }

    /// Od tych momentów liczą się animacje wejścia.
    fn animate(&mut self) {
        let kind = match self.modal {
            Modal::None => 0,
            Modal::Confirm(_) => 1,
            Modal::Running(_) | Modal::Installing(..) => 2,
            Modal::Done(_) => 3,
            Modal::Terminal(_) | Modal::Launch(_) => 4,
        };
        if kind != self.shown.0 {
            self.modal_at = self.tick;
        }
        let results = (self.results.len(), self.view as usize);
        // dochodzące wyniki nie zaczynają kaskady od nowa, tylko pojawienie się po pustej liście
        if (self.shown.1 == 0 && results.0 > 0) || self.shown.2 != results.1 {
            self.results_at = self.tick;
        }
        self.shown = (kind, results.0, results.1);
    }

    /// Posuwa symulowane zadanie; wywoływane co klatkę.
    pub fn advance(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        self.poll_search();
        self.poll_install();
        self.animate();
        let Modal::Running(job) = &mut self.modal else {
            return;
        };
        job.progress = (job.progress + 3).min(100);
        if job.progress < 100 {
            return;
        }
        let title = job.title.clone();
        for change in job.changes.clone() {
            let pkg = &mut self.packages[change.package];
            match change.action {
                Action::Install => pkg.installed = Some(change.source),
                Action::Remove => pkg.installed = None,
                Action::Update => {}
            }
            pkg.update = None;
        }
        self.modal = Modal::Done(format!("Gotowe (demo). {title}"));
        self.refresh();
    }
}

/// Start w tle, bez dostępu do ekranu interfejsu.
fn detached(command: &[String]) -> Result<(), String> {
    let (program, args) = command.split_first().ok_or("puste polecenie")?;
    let mut child = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("{program}: {e}"))?;
    // bez tego zakończony program zostałby jako zombie
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(app: &mut App, code: KeyCode) {
        app.key(KeyEvent::from(code));
    }

    fn finish(app: &mut App) {
        for _ in 0..40 {
            app.advance();
        }
    }

    #[test]
    fn system_first_then_flatpak() {
        let app = App::new("steam");
        let steam = app.current().unwrap();
        assert_eq!(steam.variants[0].source, Source::Ostree);
        assert_eq!(steam.variants[1].source, Source::Flatpak);
    }

    #[test]
    fn exact_name_wins_and_fuzzy_works() {
        assert_eq!(App::new("git").current().unwrap().name, "git");
        assert_eq!(App::new("ffx").current().unwrap().name, "firefox");
        assert!(App::new("zzzz").current().is_none());
    }

    #[test]
    fn install_then_remove() {
        let mut app = App::new("steam");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert_eq!(app.current().unwrap().installed, Some(Source::Ostree));
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Delete);
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert_eq!(app.current().unwrap().installed, None);
    }

    #[test]
    fn no_second_copy_from_other_source() {
        let mut app = App::new("htop");
        press(&mut app, KeyCode::Right);
        press(&mut app, KeyCode::Enter);
        assert!(matches!(app.modal, Modal::Done(_)));
    }

    #[test]
    fn update_all_clears_updates() {
        let mut app = App::new("");
        app.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert!(app.packages.iter().all(|p| p.update.is_none()));
    }
}
