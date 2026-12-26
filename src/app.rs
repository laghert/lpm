//! Stan programu, wyszukiwanie i obsługa klawiszy.

use crate::demo::{catalog, Package, Source};
use crate::install;
use crate::search::{self, Backend, Reply};
use crate::system;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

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
    /// Argumenty `flatpak`, gdy zadanie ma się naprawdę wykonać.
    pub real: Option<Vec<String>>,
    /// Argumenty `sudo`, gdy instalujemy w systemie.
    pub system: Option<Vec<String>>,
    /// Ostrzeżenie pokazywane przed potwierdzeniem.
    pub warning: Option<&'static str>,
}

pub enum Modal {
    None,
    Confirm(Job),
    Running(Job),
    /// Prawdziwa instalacja albo usuwanie flatpaka.
    Installing(Job, install::Running),
    /// Czeka, aż pętla główna odda terminal `sudo`.
    Terminal(Job),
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
    pub status: [(Backend, Status); 3],
    pub errors: Vec<String>,
    installed: Vec<(String, bool)>,
    layered: Vec<String>,
    remotes: Vec<(String, bool)>,
    ostree: bool,
}

impl Live {
    fn status_all(status: Status) -> [(Backend, Status); 3] {
        search::BACKENDS.map(|b| (b, status))
    }
}

impl Live {
    fn mark(&self, pkg: &mut Package) {
        pkg.installed = pkg
            .variants
            .iter()
            .find(|v| match v.source {
                Source::Ostree => self.layered.contains(&v.id),
                Source::Flatpak => self.installed.iter().any(|(id, _)| *id == v.id),
                _ => false,
            })
            .map(|v| v.source);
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
    if name.contains(&q) || pkg.variants.iter().any(|v| v.id.to_lowercase().contains(&q)) {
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
            installed: install::installed(),
            layered: system::layered(),
            remotes: install::remotes(),
            ostree: system::available(),
        });
        app.packages.clear();
        app.query = query.to_string();
        app.query_changed();
        app
    }

    fn query_changed(&mut self) {
        self.selected = 0;
        if let Some(live) = &mut self.live {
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
        let keep = self.results.get(self.selected).map(|&i| self.packages[i].name.clone()).filter(|_| self.selected > 0);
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
        if let Some(row) = keep.and_then(|name| self.results.iter().position(|&i| self.packages[i].name == name)) {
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
            .and_then(|p| p.variants.iter().position(|v| Some(v.source) == p.installed))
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
        self.refresh();
    }

    /// Instaluje wybrane źródło; gdy to ono jest już zainstalowane, proponuje aktualizację lub usunięcie.
    fn ask_primary(&mut self) {
        let Some(&index) = self.results.get(self.selected) else { return };
        let pkg = &self.packages[index];
        let variant = &pkg.variants[self.source];
        let action = match pkg.installed {
            Some(s) if s == variant.source && pkg.update.is_some() => Action::Update,
            Some(s) if s == variant.source => Action::Remove,
            // druga kopia z innego źródła tylko by się myliła
            Some(s) => {
                self.modal = Modal::Done(format!("{} jest już zainstalowany ({}). Najpierw go usuń [Del].", pkg.name, s.label()));
                return;
            }
            None => Action::Install,
        };
        self.ask(index, variant.source, action);
    }

    fn ask(&mut self, index: usize, source: Source, action: Action) {
        let pkg = &self.packages[index];
        let Some(variant) = pkg.variants.iter().find(|v| v.source == source) else { return };
        let (verb, commands) = match action {
            Action::Install => ("Instalacja", source.install_commands(variant)),
            Action::Remove => ("Usuwanie", source.remove_commands(&variant.id)),
            Action::Update => ("Aktualizacja", source.install_commands(variant)),
        };
        let title = format!("{verb}: {} ({})", pkg.name, source.label());
        let mut commands = commands;
        let mut real = None;
        if let Some(live) = &self.live
            && source == Source::Flatpak
            && action != Action::Update
        {
            let args = if action == Action::Install {
                install::flatpak_args(&live.remotes, &variant.remote, &variant.id)
            } else {
                install::uninstall_args(&live.installed, &variant.id)
            };
            match args {
                Ok(args) => {
                    // pokazujemy dokładnie to, co zostanie uruchomione
                    commands = vec![format!("flatpak {}", args.join(" "))];
                    real = Some(args);
                }
                Err(e) => {
                    self.modal = Modal::Done(e);
                    return;
                }
            }
        }
        let mut system = None;
        let mut warning = None;
        if let Some(live) = &self.live
            && source == Source::Ostree
            && action != Action::Update
        {
            if !live.ostree {
                self.modal = Modal::Done("Brak rpm-ostree: w systemie lpm działa tylko na CrystalOS i Fedorze Atomic.".into());
                return;
            }
            let args = if action == Action::Install {
                warning = system::updates_would_stop().then_some(
                    "Po tej instalacji automatyczne aktualizacje CrystalOS (bootc upgrade) przestaną działać, dopóki pakiet tu jest.",
                );
                system::install_args(&variant.id)
            } else {
                warning = Some("Pakiet zniknie z systemu dopiero po restarcie.");
                system::uninstall_args(&variant.id)
            };
            match args {
                Ok(args) => {
                    commands = vec![format!("sudo {}", args.join(" "))];
                    system = Some(args);
                }
                Err(e) => {
                    self.modal = Modal::Done(e);
                    return;
                }
            }
        }
        self.modal = Modal::Confirm(Job {
            title,
            system,
            warning,
            real,
            commands,
            changes: vec![Change { package: index, source, action }],
            progress: 0,
        });
    }

    fn ask_remove(&mut self) {
        let Some(&index) = self.results.get(self.selected) else { return };
        if let Some(source) = self.packages[index].installed {
            self.ask(index, source, Action::Remove);
        }
    }

    fn ask_update_all(&mut self) {
        let mut commands = Vec::new();
        let mut changes = Vec::new();
        for (index, pkg) in self.packages.iter().enumerate() {
            let (Some(source), Some(_)) = (pkg.installed, pkg.update) else { continue };
            if let Some(v) = pkg.variants.iter().find(|v| v.source == source) {
                commands.extend(source.install_commands(v));
                changes.push(Change { package: index, source, action: Action::Update });
            }
        }
        self.modal = if changes.is_empty() {
            Modal::Done("Wszystko jest aktualne.".into())
        } else {
            Modal::Confirm(Job { title: format!("Aktualizacja {} programów", changes.len()), commands, changes, progress: 0, real: None, system: None, warning: None })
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
                KeyCode::Enter if job.system.is_some() => self.modal = Modal::Terminal(job),
                // pozostałe źródła: tylko podgląd, bez symulowania instalacji
                KeyCode::Enter if self.live.is_some() => {}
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
                KeyCode::Tab if self.live.is_none() => self.switch_view(match self.view {
                    View::Search => View::Installed,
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
        let Modal::Installing(job, running) = &mut self.modal else { return };
        let Some(result) = running.poll() else { return };
        let (title, changes) = (job.title.clone(), job.changes.clone());
        self.finish_install(title, changes, result);
    }

    /// Argumenty `sudo`, jeśli trzeba teraz oddać terminal.
    pub fn terminal_job(&self) -> Option<Vec<String>> {
        match &self.modal {
            Modal::Terminal(job) => job.system.clone(),
            _ => None,
        }
    }

    pub fn finish_terminal(&mut self, result: Result<(), String>) {
        let Modal::Terminal(job) = std::mem::replace(&mut self.modal, Modal::None) else { return };
        self.finish_install(job.title, job.changes, result);
    }

    fn finish_install(&mut self, title: String, changes: Vec<Change>, result: Result<(), String>) {
        self.modal = match result {
            Ok(()) => {
                // stan czytamy od nowa z systemu, zamiast zgadywać
                if let Some(live) = &mut self.live {
                    live.installed = install::installed();
                    live.layered = system::layered();
                    for change in &changes {
                        live.mark(&mut self.packages[change.package]);
                    }
                }
                Modal::Done(format!("Gotowe. {title}"))
            }
            Err(e) => Modal::Done(format!("Nie udało się: {e}")),
        };
    }

    /// Posuwa symulowane zadanie; wywoływane co klatkę.
    pub fn advance(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        self.poll_search();
        self.poll_install();
        let Modal::Running(job) = &mut self.modal else { return };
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
