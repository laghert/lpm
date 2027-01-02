//! Stan programu, wyszukiwanie, kolejka zadań i obsługa klawiszy.

use crate::backend::{self, Env, Step};
use crate::demo::{Package, Source, Variant, catalog};
use crate::history;
use crate::install;
use crate::scan::{self, Installed};
use crate::search::{self, Backend, Reply};
use crate::stale;
use crate::system;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// Identyfikator pakietu i rozmiar pobierania.
type Size = (String, String);

/// Jak długo (w klatkach) widać wiadomość o udanym zadaniu.
const FLASH: u64 = 150;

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

impl Action {
    pub fn verb(self) -> &'static str {
        match self {
            Action::Install => "Instalacja",
            Action::Remove => "Usuwanie",
            Action::Update => "Aktualizacja",
        }
    }
}

/// Co zrobi `Enter` na zaznaczonym programie. Jedno miejsce dla klawisza i wszystkich opisów.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Primary {
    Install,
    Launch,
    Update,
    /// Już czeka w kolejce.
    Busy,
    /// Jest zainstalowany z innego źródła.
    Elsewhere(Source),
}

/// Program z wybranym źródłem, którego dotyczy zadanie.
#[derive(Clone)]
pub struct Item {
    pub name: String,
    pub variant: Variant,
    pub new_version: Option<String>,
    pub installed: bool,
}

pub enum Run {
    /// Flatpak: działa w tle, interfejs zostaje.
    Background(Vec<String>),
    /// Kroki, które potrzebują terminala (hasło, pytania).
    Terminal(Vec<Step>),
    /// To samo co `lpm update`.
    UpdateAll,
    Demo,
}

pub struct Job {
    /// `None`: aktualizacja wszystkiego.
    pub item: Option<Item>,
    pub action: Action,
    pub run: Run,
    /// Dokładnie to, co zostanie uruchomione.
    pub commands: Vec<String>,
    /// Ostrzeżenie pokazywane przed potwierdzeniem.
    pub warning: Option<&'static str>,
    /// Co jeszcze zniknie przy usuwaniu.
    pub also: Option<String>,
    /// Rozmiar pobierania, gdy źródło go podało.
    pub size: Option<String>,
}

impl Job {
    pub fn title(&self) -> String {
        match &self.item {
            Some(item) => format!("{}: {}", self.action.verb(), item.name),
            None => "Aktualizacja wszystkiego".into(),
        }
    }

    fn needs_terminal(&self) -> bool {
        matches!(self.run, Run::Terminal(_) | Run::UpdateAll)
    }

    fn is(&self, name: &str, source: Source) -> bool {
        self.item
            .as_ref()
            .is_some_and(|i| i.name == name && i.variant.source == source)
    }
}

pub struct Active {
    pub job: Job,
    pub running: Option<install::Running>,
    /// Postęp w trybie demo, 0..=100.
    pub percent: u16,
}

pub enum Modal {
    None,
    Confirm {
        jobs: Vec<Job>,
        /// Czy pokazać polecenia (`p`).
        commands: bool,
    },
    Help,
    Notice {
        ok: bool,
        text: String,
    },
    /// Czy przerwać zadanie o tym tytule.
    Cancel(String),
    Quit,
    /// Następne zadanie z kolejki zaraz zabierze terminal.
    Terminal,
}

/// Co można kliknąć myszą.
#[derive(Clone, Copy, Debug)]
pub enum Target {
    Row(usize),
    Tab(View),
    Chip(usize),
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
    /// Na liście są jeszcze wyniki poprzedniego zapytania.
    pub stale: bool,
    pub status: [(Backend, Status); 6],
    pub errors: Vec<String>,
    pub env: Env,
    pub history: Vec<history::Entry>,
    /// Wszystko, co jest zainstalowane, także nie przez lpm.
    pub have: Vec<Installed>,
    /// Flatpaki z nowszą wersją: identyfikator i wersja.
    pub updates: HashMap<String, String>,
    updates_rx: Option<Receiver<HashMap<String, String>>>,
}

/// `flatpak remote-ls --updates --columns=application,version`.
fn parse_updates(out: &str) -> HashMap<String, String> {
    out.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let (id, version) = line.split_once('\t').unwrap_or((line, ""));
            (id.trim().to_string(), version.trim().to_string())
        })
        .collect()
}

impl Live {
    fn status_all(status: Status) -> [(Backend, Status); 6] {
        search::BACKENDS.map(|b| (b, status))
    }

    fn check_updates(&mut self) {
        let (tx, rx) = channel();
        self.updates_rx = Some(rx);
        std::thread::spawn(move || {
            let out = backend::output(
                "flatpak",
                &[
                    "remote-ls",
                    "--updates",
                    "--app",
                    "--columns=application,version",
                ],
            );
            let _ = tx.send(parse_updates(&out.unwrap_or_default()));
        });
    }

    fn mark(&self, pkg: &mut Package) {
        let found = pkg.variants.iter().find(|v| {
            self.have
                .iter()
                .any(|i| scan::family(i.source) == scan::family(v.source) && i.id == v.id)
        });
        pkg.installed = found.map(|v| v.source);
        pkg.update = found
            .filter(|v| v.source == Source::Flatpak)
            .and_then(|v| self.updates.get(&v.id).cloned());
    }

    fn rescan(&mut self) {
        self.history = history::load();
        self.have = scan::scan(&self.env);
    }

    fn remembered(&self) -> Vec<Package> {
        let mut all: Vec<&Installed> = self.have.iter().filter(|i| i.explicit).collect();
        all.sort_by_key(|i| !i.ours);
        all.into_iter()
            .map(|i| {
                let mut pkg = Package {
                    name: i.name.clone(),
                    summary: if i.ours {
                        "zainstalowany przez lpm".into()
                    } else {
                        "był już w systemie".into()
                    },
                    variants: vec![Variant::new(i.source, &i.id, &i.version, 0)],
                    installed: None,
                    update: None,
                    popularity: 0.0,
                };
                self.mark(&mut pkg);
                pkg.installed = Some(i.source);
                pkg
            })
            .collect()
    }
}

pub struct App {
    pub live: Option<Live>,
    pub packages: Vec<Package>,
    pub view: View,
    pub query: String,
    pub results: Vec<usize>,
    pub selected: usize,
    pub source: usize,
    /// Strzałki przenoszą na listę: wtedy litery to skróty, a nie tekst wyszukiwania.
    pub list_focus: bool,
    /// Czy pokazywać szczegółowy pasek etapu, % i zależności aktywnej instalacji (przełącznik: `p`).
    pub show_job_details: bool,
    pub marked: Vec<Item>,
    pub modal: Modal,
    pub active: Option<Active>,
    pub queue: VecDeque<Job>,
    /// Zadania z terminalem mogą ruszyć bez pytania, bo zgoda była przed chwilą.
    ready: bool,
    /// Pętla główna ma oddać terminal zadaniom z początku kolejki.
    pub handoff: bool,
    /// Program do uruchomienia w tym terminalu.
    pub launch: Option<Step>,
    /// Wiadomość o udanym zadaniu i klatka, w której przyszła.
    pub flash: Option<(String, u64)>,
    problems: VecDeque<String>,
    sizes: (Sender<Size>, Receiver<Size>),
    pub tick: u64,
    pub quit: bool,
    pub hits: RefCell<Vec<(Rect, Target)>>,
    /// Ile wierszy listy widać (dla PgUp i PgDn).
    pub page: Cell<usize>,
}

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
            list_focus: false,
            show_job_details: true,
            marked: Vec::new(),
            modal: Modal::None,
            active: None,
            queue: VecDeque::new(),
            ready: false,
            handoff: false,
            launch: None,
            flash: None,
            problems: VecDeque::new(),
            sizes: channel(),
            tick: 0,
            quit: false,
            hits: RefCell::new(Vec::new()),
            page: Cell::new(10),
        };
        app.refresh();
        app
    }

    pub fn live(query: &str) -> Self {
        search::warm_up();
        let mut app = App::new("");
        let (tx, rx) = channel();
        let env = Env::detect();
        let mut live = Live {
            tx,
            rx,
            generation: 0,
            due: None,
            stale: false,
            status: Live::status_all(Status::Idle),
            errors: Vec::new(),
            have: scan::scan(&env),
            env,
            history: history::load(),
            updates: HashMap::new(),
            updates_rx: None,
        };
        live.check_updates();
        app.live = Some(live);
        app.packages.clear();
        app.query = query.to_string();
        app.query_changed();
        app
    }

    fn query_changed(&mut self) {
        self.selected = 0;
        self.list_focus = false;
        if let Some(live) = &mut self.live
            && self.view == View::Search
        {
            live.generation += 1;
            live.status = Live::status_all(Status::Idle);
            live.errors.clear();
            let long = self.query.trim().chars().count() >= search::MIN_QUERY;
            live.due = long.then(|| Instant::now() + Duration::from_millis(250));
            // stare wyniki zostają, póki nie przyjdą pierwsze nowe: lista nie miga
            live.stale = long && !self.packages.is_empty();
            if !long {
                self.packages.clear();
            }
        }
        self.refresh();
    }

    fn poll_search(&mut self) {
        let Some(live) = &mut self.live else { return };
        if live.due.is_some_and(|due| Instant::now() >= due) {
            live.due = None;
            live.status = Live::status_all(Status::Searching);
            search::spawn(self.query.trim(), live.generation, &live.tx);
        }
        // w otwartym oknie lista pod spodem się nie rusza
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
            if reply.generation != live.generation || self.view != View::Search {
                continue;
            }
            if live.stale {
                live.stale = false;
                self.packages.clear();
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

    fn poll_updates(&mut self) {
        if !matches!(self.modal, Modal::None) {
            return;
        }
        let Some(live) = &mut self.live else { return };
        let Some(found) = live.updates_rx.as_ref().and_then(|rx| rx.try_recv().ok()) else {
            return;
        };
        live.updates_rx = None;
        live.updates = found;
        self.reload();
    }

    /// Stan zainstalowanych na liście od nowa.
    fn reload(&mut self) {
        let Some(live) = &self.live else { return };
        if self.view == View::Search {
            for pkg in &mut self.packages {
                live.mark(pkg);
            }
        } else {
            self.packages = live.remembered();
        }
        self.refresh();
    }

    /// Czy trwa sprawdzanie aktualizacji Flatpaka.
    pub fn checking_updates(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.updates_rx.is_some())
    }

    pub fn installed_count(&self) -> usize {
        match &self.live {
            Some(live) => live.have.iter().filter(|i| i.explicit).count(),
            None => self.packages.iter().filter(|p| p.installed.is_some()).count(),
        }
    }

    pub fn update_count(&self) -> usize {
        match &self.live {
            Some(live) => live.updates.len(),
            None => self.packages.iter().filter(|p| p.update.is_some()).count(),
        }
    }

    pub fn refresh(&mut self) {
        // prawdziwe źródła same filtrują (także po identyfikatorze), więc w wynikach nic nie odrzucamy
        let keep_all = self.live.is_some() && self.view == View::Search;
        let mut found: Vec<(u32, usize)> = self
            .packages
            .iter()
            .enumerate()
            .filter(|(_, p)| match self.view {
                View::Search => true,
                View::Installed => p.installed.is_some(),
                View::Updates => p.update.is_some(),
            })
            .filter_map(|(i, p)| score(p, &self.query).or(keep_all.then_some(4)).map(|s| (s, i)))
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

    pub fn primary(&self) -> Option<Primary> {
        let pkg = self.current()?;
        let source = pkg.variants.get(self.source)?.source;
        Some(if self.queued(&pkg.name, source) {
            Primary::Busy
        } else {
            match pkg.installed {
                Some(s) if s == source && self.view == View::Updates => Primary::Update,
                Some(s) if s == source => Primary::Launch,
                // druga kopia z innego źródła tylko by się myliła
                Some(s) => Primary::Elsewhere(s),
                None => Primary::Install,
            }
        })
    }

    pub fn queued(&self, name: &str, source: Source) -> bool {
        self.queue.iter().any(|j| j.is(name, source))
            || self.active.as_ref().is_some_and(|a| a.job.is(name, source))
    }

    pub fn is_marked(&self, pkg: &Package) -> bool {
        self.marked.iter().any(|m| {
            m.name == pkg.name && pkg.variants.iter().any(|v| v.source == m.variant.source)
        })
    }

    /// Czy coś się dzieje w tle.
    pub fn busy(&self) -> bool {
        self.active.is_some() || !self.queue.is_empty()
    }

    fn move_selection(&mut self, step: isize) {
        if self.results.is_empty() {
            return;
        }
        let n = self.results.len() as isize;
        self.selected = (self.selected as isize + step).rem_euclid(n) as usize;
        self.list_focus = true;
        self.reset_source();
    }

    /// Skok bez zawijania (PgUp, PgDn, Home, End).
    fn jump(&mut self, step: isize) {
        let last = self.results.len().saturating_sub(1) as isize;
        self.selected = (self.selected as isize).saturating_add(step).clamp(0, last) as usize;
        self.list_focus = true;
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
        self.list_focus = false;
        self.marked.clear();
        if let Some(live) = &mut self.live {
            live.generation += 1;
            live.due = None;
            live.stale = false;
            live.status = Live::status_all(Status::Idle);
            live.errors.clear();
            self.packages = if view == View::Search {
                Vec::new()
            } else {
                live.rescan();
                if view == View::Updates && live.updates_rx.is_none() {
                    live.check_updates();
                }
                live.remembered()
            };
        }
        self.refresh();
    }

    fn step_view(&mut self, step: usize) {
        const VIEWS: [View; 3] = [View::Search, View::Installed, View::Updates];
        let at = VIEWS.iter().position(|v| *v == self.view).unwrap_or(0);
        self.switch_view(VIEWS[(at + step) % VIEWS.len()]);
    }

    fn notice(&mut self, ok: bool, text: impl Into<String>) {
        self.modal = Modal::Notice {
            ok,
            text: text.into(),
        };
    }

    fn item(pkg: &Package, variant: &Variant) -> Item {
        Item {
            name: pkg.name.clone(),
            variant: variant.clone(),
            new_version: pkg.update.clone(),
            installed: pkg.installed == Some(variant.source),
        }
    }

    /// Składa zadanie: co uruchomić i o czym uprzedzić.
    fn prepare(&self, item: Item, action: Action) -> Result<Job, String> {
        let variant = item.variant.clone();
        let source = variant.source;
        let mut job = Job {
            action,
            run: Run::Demo,
            commands: match action {
                Action::Remove => source.remove_commands(&variant.id),
                _ => source.install_commands(&variant),
            },
            warning: None,
            also: None,
            size: match variant.size_mb {
                0 => None,
                mb if mb >= 1000 => Some(format!("{:.1} GB", mb as f32 / 1000.0)),
                mb => Some(format!("{mb} MB")),
            },
            item: Some(item),
        };
        let Some(live) = &self.live else {
            job.warning = match source {
                Source::Aur if action == Action::Install => {
                    Some("AUR: sprawdź PKGBUILD przed instalacją.")
                }
                Source::Windows => Some("Potrzebny instalator .exe (w demo udajemy, że jest)."),
                _ => None,
            };
            return Ok(job);
        };
        // program zniknął z kontenera poza lpm: nie ma czego uruchamiać, sam wpis znika
        let stale = action == Action::Remove
            && !stale::forget(&variant.id, Some(source))?.is_empty();
        let steps = match action {
            Action::Remove if stale => Vec::new(),
            Action::Remove => backend::remove(&live.env, source, &variant.id)?,
            Action::Install => backend::install(&live.env, &variant)?,
            Action::Update if source == Source::Flatpak => {
                let user = install::installed()
                    .iter()
                    .any(|(id, user)| *id == variant.id && *user);
                let scope = if user { "--user" } else { "--system" };
                vec![
                    ["flatpak", "update", scope, "--noninteractive", &variant.id]
                        .map(str::to_string)
                        .to_vec(),
                ]
            }
            Action::Update => {
                return Err("To aktualizuje się razem z resztą: Ctrl+U.".into());
            }
        };
        job.commands = steps.iter().map(|s| s.join(" ")).collect();
        job.warning = match (source, action) {
            _ if stale => Some("Nie było go już w kontenerze: usunięty zostanie tylko stary wpis."),
            (Source::Ostree, Action::Remove) => {
                Some("Pakiet zniknie z systemu dopiero po restarcie.")
            }
            (Source::Ostree, _) => Some(system::layering_warning()),
            (Source::Aur, Action::Install) => {
                Some("Pakiet od społeczności, niesprawdzony: instaluj tylko, gdy mu ufasz.")
            }
            _ => None,
        };
        if action == Action::Remove {
            let others = backend::also_removed(&live.env, source, &variant.id, None);
            if !others.is_empty() {
                job.also = Some(format!("Razem z nim zniknie jeszcze: {}", others.join(", ")));
            }
        }
        job.run = if source == Source::Flatpak {
            let mut step = steps.into_iter().next().ok_or("puste polecenie")?;
            Run::Background(step.split_off(1))
        } else {
            Run::Terminal(steps)
        };
        // rozmiar pobierania bywa wolny do sprawdzenia, więc dochodzi w tle
        if action == Action::Install && job.size.is_none() {
            let (tx, env, id) = (self.sizes.0.clone(), live.env.clone(), variant.id.clone());
            std::thread::spawn(move || {
                if let Some((_, bytes)) = backend::download_size(&env, source, &id) {
                    let _ = tx.send((id, format!("{} MB", bytes.div_ceil(1_048_576))));
                }
            });
        }
        Ok(job)
    }

    fn confirm(&mut self, items: Vec<(Item, Action)>) {
        let mut jobs = Vec::new();
        for (item, action) in items {
            if self.queued(&item.name, item.variant.source) {
                continue;
            }
            match self.prepare(item, action) {
                Ok(job) => jobs.push(job),
                Err(e) => return self.notice(false, e),
            }
        }
        if !jobs.is_empty() {
            self.modal = Modal::Confirm {
                jobs,
                commands: crate::term::debug(),
            };
        }
    }

    fn enqueue(&mut self, mut jobs: Vec<Job>) {
        if !self.busy() {
            // hasło od razu po zgodzie, a potem to, co może iść w tle
            jobs.sort_by_key(|j| !j.needs_terminal());
            self.ready = true;
        }
        self.queue.extend(jobs);
        self.marked.clear();
        self.pump();
    }

    /// Bierze następne zadanie z kolejki, gdy nic nie działa.
    fn pump(&mut self) {
        while self.active.is_none() && !self.handoff {
            let Some(next) = self.queue.front() else { return };
            if next.needs_terminal() {
                if self.ready {
                    self.handoff = true;
                } else if matches!(self.modal, Modal::None) {
                    // terminal zabrany znienacka łapałby klawisze jako hasło
                    self.modal = Modal::Terminal;
                }
                return;
            }
            let Some(job) = self.queue.pop_front() else { return };
            self.ready = false;
            let running = match &job.run {
                Run::Background(args) => match install::Running::start("flatpak", args) {
                    Ok(running) => Some(running),
                    Err(e) => {
                        self.complete(job, Err(e));
                        continue;
                    }
                },
                _ => None,
            };
            self.active = Some(Active {
                job,
                running,
                percent: 0,
            });
        }
    }

    /// Kolejne zadania z początku kolejki, które potrzebują terminala.
    pub fn take_terminal(&mut self) -> Vec<Job> {
        self.handoff = false;
        let mut jobs = Vec::new();
        while self.queue.front().is_some_and(Job::needs_terminal) {
            jobs.extend(self.queue.pop_front());
        }
        jobs
    }

    pub fn finish_terminal(&mut self, results: Vec<(Job, Result<(), String>)>) {
        for (job, result) in results {
            self.complete(job, result);
        }
        self.pump();
    }

    pub fn env(&self) -> Option<Env> {
        self.live.as_ref().map(|l| l.env.clone())
    }

    fn complete(&mut self, job: Job, result: Result<(), String>) {
        let title = job.title();
        if let Err(e) = result {
            self.problems.push_back(format!("{title}: nie udało się. {e}"));
            return;
        }
        let mut problem = None;
        if let Some(live) = &mut self.live {
            if let Some(item) = &job.item {
                let (source, id) = (item.variant.source, item.variant.id.as_str());
                // aktualizacja nie zmienia tego, kto program zainstalował
                problem = match job.action {
                    Action::Remove => history::forget(source, id).err(),
                    Action::Install => history::add(&item.name, source, id).err(),
                    Action::Update => None,
                };
                if job.action != Action::Install {
                    live.updates.remove(id);
                }
            }
            // stan czytamy od nowa z systemu, zamiast zgadywać
            live.rescan();
            if job.item.is_none() {
                live.updates.clear();
                live.check_updates();
            }
            self.reload();
        } else if let Some(item) = &job.item {
            if let Some(pkg) = self.packages.iter_mut().find(|p| p.name == item.name) {
                pkg.installed = (job.action != Action::Remove).then_some(item.variant.source);
                pkg.update = None;
            }
            self.refresh();
        }
        match problem {
            Some(e) => self
                .problems
                .push_back(format!("Gotowe, ale nie zapisałem tego w pamięci: {e}")),
            None => self.flash = Some((title, self.tick)),
        }
    }

    fn launch(&mut self) {
        let Some(pkg) = self.current() else { return };
        let name = pkg.name.clone();
        let Some(live) = &self.live else {
            return self.notice(true, format!("Uruchomiono (na niby): {name}"));
        };
        let Some(variant) = pkg.variants.get(self.source) else {
            return;
        };
        match backend::run(&live.env, variant.source, &variant.id, &[]) {
            // programy z oknem startują w tle; reszta dostaje ten terminal
            Ok((command, true)) => self.launch = Some(command),
            Ok((command, false)) => match detached(&command) {
                Ok(()) => self.notice(true, format!("Uruchomiono: {name}")),
                Err(e) => self.notice(false, e),
            },
            Err(e) => self.notice(false, e),
        }
    }

    fn enter(&mut self) {
        if !self.marked.is_empty() {
            let items: Vec<(Item, Action)> = self
                .marked
                .iter()
                .filter(|m| !m.installed)
                .map(|m| (m.clone(), Action::Install))
                .collect();
            if items.is_empty() {
                return self.notice(false, "Zaznaczone są już zainstalowane. Del je usuwa.");
            }
            return self.confirm(items);
        }
        let Some(primary) = self.primary() else { return };
        match primary {
            Primary::Launch => self.launch(),
            Primary::Update => self.update_current(),
            Primary::Busy => self.notice(true, "To już czeka w kolejce."),
            Primary::Elsewhere(s) => {
                let name = self.current().map(|p| p.name.clone()).unwrap_or_default();
                self.notice(
                    false,
                    format!(
                        "{name} jest już zainstalowany ({}). Najpierw go usuń [Del].",
                        crate::cli::origin(s)
                    ),
                );
            }
            Primary::Install => {
                if let Some(pkg) = self.current() {
                    let item = Self::item(pkg, &pkg.variants[self.source]);
                    self.confirm(vec![(item, Action::Install)]);
                }
            }
        }
    }

    /// Wariant, z którego program jest zainstalowany.
    fn installed_item(pkg: &Package) -> Option<Item> {
        let source = pkg.installed?;
        let variant = pkg.variants.iter().find(|v| v.source == source)?;
        Some(Self::item(pkg, variant))
    }

    fn remove(&mut self) {
        let items: Vec<(Item, Action)> = if self.marked.is_empty() {
            self.current()
                .and_then(Self::installed_item)
                .into_iter()
                .map(|i| (i, Action::Remove))
                .collect()
        } else {
            self.marked
                .iter()
                .filter(|m| m.installed)
                .map(|m| (m.clone(), Action::Remove))
                .collect()
        };
        if items.is_empty() && !self.marked.is_empty() {
            return self.notice(false, "Żaden z zaznaczonych nie jest zainstalowany.");
        }
        self.confirm(items);
    }

    fn update_current(&mut self) {
        let item = self
            .current()
            .filter(|p| p.update.is_some())
            .and_then(Self::installed_item);
        if let Some(item) = item {
            self.confirm(vec![(item, Action::Update)]);
        }
    }

    fn update_all(&mut self) {
        let Some(live) = &self.live else {
            let items: Vec<(Item, Action)> = self
                .packages
                .iter()
                .filter(|p| p.update.is_some())
                .filter_map(Self::installed_item)
                .map(|i| (i, Action::Update))
                .collect();
            if items.is_empty() {
                return self.notice(true, "Wszystko jest aktualne.");
            }
            return self.confirm(items);
        };
        if self
            .queue
            .iter()
            .chain(self.active.as_ref().map(|a| &a.job))
            .any(|j| j.item.is_none())
        {
            return;
        }
        let (steps, _) = crate::cli::update_steps(&live.env, false, false);
        self.modal = Modal::Confirm {
            jobs: vec![Job {
                item: None,
                action: Action::Update,
                commands: steps.iter().map(|s| s.join(" ")).collect(),
                run: Run::UpdateAll,
                warning: None,
                also: None,
                size: None,
            }],
            commands: crate::term::debug(),
        };
    }

    fn toggle_mark(&mut self) {
        let Some(pkg) = self.current() else { return };
        // zainstalowany zaznacza się zawsze w tym wariancie, z którego jest
        let Some(item) = Self::installed_item(pkg)
            .or_else(|| pkg.variants.get(self.source).map(|v| Self::item(pkg, v)))
        else {
            return;
        };
        match self.marked.iter().position(|m| m.name == item.name) {
            Some(at) => {
                self.marked.remove(at);
            }
            None => self.marked.push(item),
        }
        if self.selected + 1 < self.results.len() {
            self.jump(1);
        }
    }

    fn ask_quit(&mut self) {
        if self.busy() {
            self.modal = Modal::Quit;
        } else {
            self.quit = true;
        }
    }

    pub fn key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            if matches!(self.modal, Modal::Quit) {
                self.quit = true;
            } else {
                self.ask_quit();
            }
            return;
        }
        match std::mem::replace(&mut self.modal, Modal::None) {
            Modal::None => self.main_key(key.code, ctrl),
            Modal::Confirm { jobs, commands } => match key.code {
                KeyCode::Enter => self.enqueue(jobs),
                KeyCode::Esc => {}
                KeyCode::Char('p') => {
                    self.modal = Modal::Confirm {
                        jobs,
                        commands: !commands,
                    }
                }
                _ => self.modal = Modal::Confirm { jobs, commands },
            },
            Modal::Help => {}
            Modal::Notice { ok, text } => {
                if !matches!(key.code, KeyCode::Enter | KeyCode::Esc) {
                    self.modal = Modal::Notice { ok, text };
                }
            }
            Modal::Cancel(title) => match key.code {
                KeyCode::Enter => {
                    // upuszczenie zadania zabija proces; mogło też już się skończyć samo
                    if self.active.as_ref().is_some_and(|a| a.job.title() == title) {
                        self.active = None;
                        self.flash = Some((format!("Przerwano. {title}"), self.tick));
                    }
                    self.pump();
                }
                KeyCode::Esc => {}
                _ => self.modal = Modal::Cancel(title),
            },
            Modal::Quit => match key.code {
                KeyCode::Enter => self.quit = true,
                KeyCode::Esc => {}
                _ => self.modal = Modal::Quit,
            },
            Modal::Terminal => match key.code {
                KeyCode::Enter => {
                    self.ready = true;
                    self.pump();
                }
                KeyCode::Esc => {
                    self.queue.pop_front();
                    self.pump();
                }
                _ => self.modal = Modal::Terminal,
            },
        }
    }

    fn main_key(&mut self, code: KeyCode, ctrl: bool) {
        match code {
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Down if !self.list_focus => self.jump(0),
            KeyCode::Down => self.move_selection(1),
            KeyCode::PageUp => self.jump(-(self.page.get() as isize)),
            KeyCode::PageDown => self.jump(self.page.get() as isize),
            KeyCode::Home => self.jump(isize::MIN / 2),
            KeyCode::End => self.jump(isize::MAX / 2),
            KeyCode::Left => self.move_source(-1),
            KeyCode::Right => self.move_source(1),
            KeyCode::Tab => self.step_view(1),
            KeyCode::BackTab => self.step_view(2),
            KeyCode::Enter => self.enter(),
            KeyCode::Delete => self.remove(),
            KeyCode::Char('u') if ctrl => self.update_all(),
            KeyCode::Char('x') if ctrl || self.list_focus => {
                if let Some(active) = &self.active {
                    self.modal = Modal::Cancel(active.job.title());
                }
            }
            KeyCode::Char('p') if self.list_focus || ctrl => {
                self.show_job_details = !self.show_job_details;
            }
            KeyCode::Char('?') => self.modal = Modal::Help,
            KeyCode::Char('u') if self.list_focus => self.update_current(),
            KeyCode::Char(' ') if self.list_focus => self.toggle_mark(),
            KeyCode::Char('/') if self.list_focus => self.list_focus = false,
            KeyCode::Char(c) if !ctrl => {
                self.query.push(c);
                self.query_changed();
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.query_changed();
            }
            // Esc cofa po jednym kroku: zaznaczenia, lista, tekst, wyjście
            KeyCode::Esc if !self.marked.is_empty() => self.marked.clear(),
            KeyCode::Esc if self.list_focus => self.list_focus = false,
            KeyCode::Esc if self.query.is_empty() => self.ask_quit(),
            KeyCode::Esc => {
                self.query.clear();
                self.query_changed();
            }
            _ => {}
        }
    }

    pub fn mouse(&mut self, event: MouseEvent) {
        if !matches!(self.modal, Modal::None) {
            return;
        }
        match event.kind {
            MouseEventKind::ScrollUp => self.jump(-3),
            MouseEventKind::ScrollDown => self.jump(3),
            MouseEventKind::Down(MouseButton::Left) => {
                let at = Position::new(event.column, event.row);
                let target = self
                    .hits
                    .borrow()
                    .iter()
                    .find(|(area, _)| area.contains(at))
                    .map(|(_, t)| *t);
                match target {
                    Some(Target::Row(row)) => self.jump(row as isize - self.selected as isize),
                    Some(Target::Tab(view)) => self.switch_view(view),
                    Some(Target::Chip(i)) => self.source = i,
                    None => {}
                }
            }
            _ => {}
        }
    }

    fn poll_job(&mut self) {
        let Some(active) = &mut self.active else { return };
        let result = match &mut active.running {
            Some(running) => running.poll(),
            None => {
                active.percent = (active.percent + 3).min(100);
                (active.percent == 100).then_some(Ok(()))
            }
        };
        if let Some(result) = result
            && let Some(active) = self.active.take()
        {
            self.complete(active.job, result);
        }
    }

    fn poll_sizes(&mut self) {
        while let Ok((id, size)) = self.sizes.1.try_recv() {
            if let Modal::Confirm { jobs, .. } = &mut self.modal {
                for job in jobs {
                    if job.item.as_ref().is_some_and(|i| i.variant.id == id) {
                        job.size = Some(size.clone());
                    }
                }
            }
        }
    }

    pub fn advance(&mut self) {
        self.tick = self.tick.wrapping_add(1);
        self.poll_search();
        self.poll_updates();
        self.poll_sizes();
        self.poll_job();
        self.pump();
        if self.flash.as_ref().is_some_and(|(_, at)| self.tick - at > FLASH) {
            self.flash = None;
        }
        if matches!(self.modal, Modal::None)
            && let Some(problem) = self.problems.pop_front()
        {
            self.notice(false, problem);
        }
    }
}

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
        for _ in 0..200 {
            app.advance();
        }
    }

    #[test]
    fn flatpak_first_then_system() {
        let app = App::new("steam");
        let steam = app.current().unwrap();
        assert_eq!(steam.variants[0].source, Source::Flatpak);
        assert!(steam.variants.iter().any(|v| v.source == Source::Ostree));
    }

    #[test]
    fn exact_name_wins_and_fuzzy_works() {
        assert_eq!(App::new("git").current().unwrap().name, "git");
        assert_eq!(App::new("ffx").current().unwrap().name, "firefox");
        assert!(App::new("zzzz").current().is_none());
    }

    #[test]
    fn install_launch_remove() {
        let mut app = App::new("steam");
        assert_eq!(app.primary(), Some(Primary::Install));
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.primary(), Some(Primary::Busy));
        finish(&mut app);
        assert_eq!(app.current().unwrap().installed, Some(Source::Flatpak));
        assert_eq!(app.primary(), Some(Primary::Launch));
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
        assert!(matches!(app.modal, Modal::Notice { ok: false, .. }));
    }

    #[test]
    fn marked_programs_queue_up_and_search_stays_usable() {
        let mut app = App::new("");
        app.jump(0);
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(app.marked.len(), 2);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        assert!(app.active.is_some() && app.queue.len() == 1 && app.marked.is_empty());
        press(&mut app, KeyCode::Char('v'));
        assert_eq!(app.query, "v");
        finish(&mut app);
        assert!(!app.busy());
        let installed = |n: &str| {
            app.packages.iter().find(|p| p.name == n).unwrap().installed.is_some()
        };
        assert!(installed("steam") && installed("python"));
    }

    #[test]
    fn space_in_search_is_text() {
        let mut app = App::new("visual");
        press(&mut app, KeyCode::Char(' '));
        assert_eq!(app.query, "visual ");
        assert!(app.marked.is_empty());
    }

    #[test]
    fn update_all_clears_updates() {
        let mut app = App::new("");
        app.key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        press(&mut app, KeyCode::Enter);
        finish(&mut app);
        assert!(app.packages.iter().all(|p| p.update.is_none()));
    }

    #[test]
    fn quitting_with_work_in_progress_asks_first() {
        let mut app = App::new("steam");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);
        assert!(!app.quit && matches!(app.modal, Modal::Quit));
    }

    #[test]
    fn terminal_job_that_had_to_wait_asks_before_taking_the_screen() {
        let mut app = App::new("steam");
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        app.queue.push_back(Job {
            item: None,
            action: Action::Update,
            run: Run::UpdateAll,
            commands: Vec::new(),
            warning: None,
            also: None,
            size: None,
        });
        finish(&mut app);
        assert!(!app.handoff && matches!(app.modal, Modal::Terminal));
        press(&mut app, KeyCode::Enter);
        assert!(app.handoff);
        assert_eq!(app.take_terminal().len(), 1);
    }

    #[test]
    fn marks_from_different_searches_keep_their_state() {
        let mut app = App::new("htop");
        app.jump(0);
        press(&mut app, KeyCode::Char(' '));
        app.query = "vlc".into();
        app.refresh();
        app.jump(0);
        press(&mut app, KeyCode::Char(' '));
        app.query = "gimp".into();
        app.refresh();
        press(&mut app, KeyCode::Delete);
        let Modal::Confirm { jobs, .. } = &app.modal else {
            panic!("brak potwierdzenia");
        };
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].title(), "Usuwanie: htop");
    }

    #[test]
    fn cancel_does_not_hit_the_next_job() {
        let mut app = App::new("");
        app.jump(0);
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('x'));
        // pierwsze zadanie kończy się, gdy okno jest jeszcze otwarte
        for _ in 0..40 {
            app.advance();
        }
        press(&mut app, KeyCode::Enter);
        assert!(app.active.is_some());
    }

    #[test]
    fn reads_flatpak_updates() {
        let found = parse_updates("org.a.B\t1.2\norg.c.D\n\n");
        assert_eq!(found["org.a.B"], "1.2");
        assert_eq!(found["org.c.D"], "");
        assert_eq!(found.len(), 2);
    }
}
