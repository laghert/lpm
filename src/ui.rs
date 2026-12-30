//! Rysowanie interfejsu. Ruch jest tylko wtedy, gdy coś się dzieje (ok. 30 klatek na sekundę).

use crate::app::{Action, App, Job, Modal, Primary, Status, Target, View};
use crate::demo::{Package, Source};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph, Wrap};

type Rgb = (u8, u8, u8);

const BG: Color = Color::Rgb(17, 15, 27);
const FG: Color = Color::Rgb(232, 228, 245);
const DIM: Color = Color::Rgb(128, 120, 156);
const LINE: Color = Color::Rgb(62, 52, 100);
const VIOLET: Color = Color::Rgb(166, 74, 203);
const PINK: Color = Color::Rgb(255, 143, 208);
const CHIP: Color = Color::Rgb(46, 36, 78);
const GREEN: Color = Color::Rgb(120, 220, 150);
const AMBER: Color = Color::Rgb(245, 196, 81);

/// Przystanki przejścia kolorów: fiolet, róż, błękit i z powrotem.
const WAVE: [Rgb; 4] = [
    (130, 90, 230),
    (255, 143, 208),
    (110, 190, 255),
    (130, 90, 230),
];

const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

fn mix(a: Rgb, b: Rgb, t: f32) -> Color {
    let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)) as u8;
    Color::Rgb(m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

/// Kolor w miejscu `x` płynącej fali; `x` zawija się co 1.
fn wave(x: f32) -> Color {
    let x = x.rem_euclid(1.0) * (WAVE.len() - 1) as f32;
    let i = (x as usize).min(WAVE.len() - 2);
    mix(WAVE[i], WAVE[i + 1], x - i as f32)
}

fn spinner(tick: u64) -> &'static str {
    SPIN[(tick / 2) as usize % SPIN.len()]
}

/// Postęp animacji 0..=1 od klatki `since`, z miękkim hamowaniem.
fn eased(tick: u64, since: u64, frames: u64) -> f32 {
    let t = (tick.saturating_sub(since) as f32 / frames as f32).min(1.0);
    1.0 - (1.0 - t).powi(3)
}

fn source_color(source: Source) -> Color {
    match source {
        Source::Ostree => Color::Rgb(90, 170, 255),
        Source::Flatpak => Color::Rgb(80, 215, 200),
        Source::Snap => Color::Rgb(240, 120, 90),
        Source::Deb => Color::Rgb(240, 150, 60),
        Source::Rpm => Color::Rgb(150, 140, 255),
        Source::Arch => Color::Rgb(100, 200, 240),
        Source::Aur => AMBER,
        Source::AppImage => Color::Rgb(190, 140, 255),
        Source::Windows => Color::Rgb(190, 195, 210),
    }
}

fn badge(source: Source, active: bool) -> Span<'static> {
    let color = source_color(source);
    let span = Span::raw(format!(" {} ", crate::cli::origin(source)));
    if active {
        span.fg(BG).bg(color).bold()
    } else {
        span.fg(color)
    }
}

const LOGO: [&str; 6] = [
    "██╗     ██████╗ ███╗   ███╗",
    "██║     ██╔══██╗████╗ ████║",
    "██║     ██████╔╝██╔████╔██║",
    "██║     ██╔═══╝ ██║╚██╔╝██║",
    "███████╗██║     ██║ ╚═╝ ██║",
    "╚══════╝╚═╝     ╚═╝     ╚═╝",
];

/// Pasek postępu z dokładnością do ósmych części znaku.
fn bar(width: u16, part: f32) -> Line<'static> {
    const PIECES: [&str; 8] = [" ", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let filled = part.clamp(0.0, 1.0) * width as f32;
    let spans: Vec<Span> = (0..width)
        .map(|x| {
            let left = filled - x as f32;
            let symbol = if left >= 1.0 {
                "█"
            } else {
                PIECES[(left.max(0.0) * 8.0) as usize]
            };
            let color = wave(x as f32 / width.max(1) as f32 * 0.66);
            Span::raw(symbol).fg(color).bg(CHIP)
        })
        .collect();
    Line::from(spans)
}

/// Kometa biegająca tam i z powrotem, gdy nie wiadomo, ile jeszcze zostało.
fn comet(width: u16, tick: u64) -> Line<'static> {
    let span = width.saturating_sub(1).max(1) as u64;
    let phase = tick % (span * 2);
    let (head, forward) = if phase <= span {
        (phase, true)
    } else {
        (span * 2 - phase, false)
    };
    let spans: Vec<Span> = (0..width as u64)
        .map(|x| {
            let behind = if forward {
                head.checked_sub(x)
            } else {
                x.checked_sub(head)
            };
            match behind {
                Some(d) if d < 14 => {
                    Span::raw("━").fg(mix((255, 143, 208), (62, 52, 100), d as f32 / 14.0))
                }
                _ => Span::raw("─").fg(LINE),
            }
        })
        .collect();
    Line::from(spans)
}

/// Przycina z wielokropkiem i dopełnia spacjami do `width`.
fn fit(text: &str, width: usize) -> String {
    let mut out: String = text.chars().take(width).collect();
    if text.chars().count() > width && width > 0 {
        out.pop();
        out.push('…');
    }
    format!("{out:<width$}")
}

fn rule(width: u16) -> Line<'static> {
    Line::from("─".repeat(width as usize)).fg(LINE)
}

pub fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    app.hits.borrow_mut().clear();
    frame.render_widget(Block::new().style(Style::new().bg(BG).fg(FG)), area);
    let welcome = app.live.is_some() && app.view == View::Search && app.query.is_empty();
    let details = if welcome || area.height < 14 { 0 } else { 5 };
    let queue = u16::from(app.busy() || app.flash.is_some() || !app.marked.is_empty());
    let [header, search, line, body, info, jobs, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(details),
        Constraint::Length(queue),
        Constraint::Length(1),
    ])
    .areas(area);

    draw_header(frame, app, header);
    draw_search(frame, app, search);
    frame.render_widget(rule(line.width), line);
    if welcome {
        draw_welcome(frame, app, body);
    } else {
        draw_list(frame, app, body);
        draw_details(frame, app, info);
    }
    if queue == 1 {
        draw_jobs(frame, app, jobs);
    }
    draw_footer(frame, app, footer);
    draw_modal(frame, app);
}

/// Stan źródeł po prawej stronie nagłówka.
fn sources_state(app: &App, room: usize) -> Line<'static> {
    let Some(live) = &app.live else {
        return Line::from("TRYB DEMO ").fg(AMBER).bold();
    };
    let downloading = crate::index::DOWNLOADING.load(std::sync::atomic::Ordering::Relaxed);
    let searching = live.status.iter().any(|(_, s)| *s == Status::Searching);
    let mut spans = Vec::new();
    for (backend, state) in live.status {
        let (mark, color) = match state {
            Status::Idle => continue,
            Status::Searching => (spinner(app.tick), PINK),
            Status::Found(0) => continue,
            Status::Found(_) => ("●", GREEN),
            Status::Failed => ("✗", AMBER),
        };
        spans.push(Span::raw(format!("{mark} ")).fg(color));
        spans.push(Span::raw(format!("{}  ", backend.label())).fg(DIM));
    }
    let chips = Line::from(spans);
    if downloading {
        Line::from(format!("{} pobieram listę pakietów ", spinner(app.tick))).fg(PINK)
    } else if chips.width() <= room {
        chips
    } else if searching {
        Line::from(format!("{} szukam ", spinner(app.tick))).fg(PINK)
    } else {
        Line::default()
    }
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect) {
    let mut spans = vec![Span::raw(" lpm ").fg(BG).bg(PINK).bold(), Span::raw("  ")];
    let narrow = area.width < 60;
    let tabs = [
        (View::Search, "Szukaj", 0),
        (
            View::Installed,
            if narrow { "Moje" } else { "Zainstalowane" },
            app.installed_count(),
        ),
        (
            View::Updates,
            if narrow { "Nowe" } else { "Aktualizacje" },
            app.update_count(),
        ),
    ];
    let mut x = area.x + 7;
    for (view, label, count) in tabs {
        let label = match count {
            0 => format!(" {label} "),
            n => format!(" {label} {n} "),
        };
        let width = label.chars().count() as u16;
        app.hits
            .borrow_mut()
            .push((Rect::new(x, area.y, width, 1), Target::Tab(view)));
        x += width + 1;
        let span = Span::raw(label);
        spans.push(if view == app.view {
            span.fg(PINK).bg(CHIP).bold()
        } else {
            span.fg(DIM)
        });
        spans.push(" ".into());
    }
    let left = Line::from(spans);
    let room = (area.width as usize).saturating_sub(left.width() + 1);
    let right = sources_state(app, room);
    if right.width() <= room {
        frame.render_widget(right.alignment(Alignment::Right), area);
    }
    let area = Rect {
        width: area.width.min(left.width() as u16),
        ..area
    };
    frame.render_widget(left, area);
}

fn draw_search(frame: &mut Frame, app: &App, area: Rect) {
    let color = if app.list_focus { DIM } else { PINK };
    let mut spans = vec![
        Span::raw(" ❯ ").fg(color).bold(),
        Span::raw(app.query.clone()).bold(),
    ];
    if !app.list_focus {
        spans.push(Span::raw("▏").fg(PINK));
    }
    if app.query.is_empty() {
        spans.push(
            Span::raw(if app.view == View::Search {
                " wpisz nazwę programu…"
            } else {
                " wpisz, aby filtrować…"
            })
            .fg(DIM),
        );
    }
    frame.render_widget(Line::from(spans), area);
}

/// Ekran przed pierwszym zapytaniem: logo odsłania się raz i stoi.
fn draw_welcome(frame: &mut Frame, app: &App, area: Rect) {
    let mut lines: Vec<Line> = Vec::new();
    if area.height >= 14 && area.width >= 40 {
        let width = LOGO[0].chars().count();
        let reveal = (eased(app.tick, 0, 24) * (width + LOGO.len()) as f32) as usize;
        for (row, text) in LOGO.iter().enumerate() {
            let spans: Vec<Span> = text
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    let shown = if i + row < reveal { c } else { ' ' };
                    let x = (i + row * 2) as f32 / (width * 2) as f32;
                    Span::raw(shown.to_string()).fg(wave(x))
                })
                .collect();
            lines.push(Line::from(spans));
        }
        lines.push(Line::from(""));
    }
    lines.push(Line::from("wszystkie programy w jednym miejscu"));
    lines.push(Line::from("zacznij pisać nazwę programu").fg(DIM));
    lines.push(Line::from(""));
    lines.push(Line::from("Tab: zainstalowane i aktualizacje   ?: pomoc").fg(DIM));
    let height = (lines.len() as u16).min(area.height);
    let [middle] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(area);
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), middle);
}

/// Nazwa z wyróżnionym fragmentem pasującym do zapytania.
fn marked_name(name: &str, query: &str, width: usize) -> Vec<Span<'static>> {
    let shown = fit(name, width);
    let q = query.trim().to_ascii_lowercase();
    match shown.to_ascii_lowercase().find(&q) {
        Some(at) if !q.is_empty() => vec![
            Span::raw(shown[..at].to_string()).bold(),
            Span::raw(shown[at..at + q.len()].to_string())
                .fg(PINK)
                .bold(),
            Span::raw(shown[at + q.len()..].to_string()).bold(),
        ],
        _ => vec![Span::raw(shown).bold()],
    }
}

fn version_text(p: &Package, index: usize) -> (String, Color) {
    let v = &p.variants[index];
    match &p.update {
        Some(new) if p.installed == Some(v.source) => {
            let text = match (v.version.is_empty(), new.is_empty()) {
                (false, false) => format!("{} → {new}", v.version),
                _ => "nowsza wersja".into(),
            };
            (text, AMBER)
        }
        _ => (v.version.clone(), DIM),
    }
}

/// Szerokości kolumn: nazwa, opis, źródło, wersja. Węższe okno traci najpierw opis.
fn columns(width: u16) -> (usize, usize, usize, usize) {
    let room = (width as usize).saturating_sub(4);
    let source = if room >= 40 { 11 } else { 0 };
    let version = if room >= 66 { 17 } else { 0 };
    let name = (room.saturating_sub(source + version)).min(if room >= 86 { 26 } else { 30 });
    let rest = room.saturating_sub(name + source + version);
    let summary = if rest >= 18 { rest } else { 0 };
    (name, summary, source, version)
}

fn draw_list(frame: &mut Frame, app: &App, area: Rect) {
    let [head, inner] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);
    let (name_w, summary_w, source_w, version_w) = columns(area.width);
    let stale = app.live.as_ref().is_some_and(|l| l.stale);
    app.page.set(inner.height.max(1) as usize);

    if app.results.is_empty() {
        let searching = app.view == View::Search
            && app.live.as_ref().is_some_and(|l| {
                app.query.trim().chars().count() >= crate::search::MIN_QUERY
                    && l.status
                        .iter()
                        .any(|(_, s)| matches!(s, Status::Idle | Status::Searching))
            });
        let text = if searching {
            format!("{} szukam…", spinner(app.tick))
        } else {
            match app.view {
                View::Search if app.live.is_some() && app.query.trim().chars().count() < 2 => {
                    "Wpisz co najmniej 2 znaki.".into()
                }
                View::Search => "Nic nie znaleziono.".into(),
                View::Installed if app.query.is_empty() => "Nic nie jest zainstalowane.".into(),
                View::Installed => "Nic takiego nie jest zainstalowane.".into(),
                View::Updates if app.checking_updates() => {
                    format!("{} sprawdzam aktualizacje…", spinner(app.tick))
                }
                View::Updates if app.live.is_some() => {
                    "Flatpaki są aktualne. Ctrl+U sprawdza system i resztę.".into()
                }
                View::Updates => "Wszystko aktualne ✓".into(),
            }
        };
        frame.render_widget(
            Paragraph::new(text)
                .fg(DIM)
                .alignment(Alignment::Center)
                .wrap(Wrap { trim: true }),
            inner,
        );
        return;
    }

    let mut labels = format!("    {}", fit("NAZWA", name_w));
    if summary_w > 0 {
        labels.push_str(&fit("OPIS", summary_w));
    }
    if source_w > 0 {
        labels.push_str(&fit("ŹRÓDŁO", source_w));
    }
    if version_w > 0 {
        labels.push_str("WERSJA");
    }
    frame.render_widget(Line::from(labels).fg(DIM), head);

    let height = inner.height.max(1) as usize;
    // zaznaczenie zostaje widoczne
    let first = app.selected.saturating_sub(height - 1);
    let visible = app.results.iter().enumerate().skip(first).take(height);
    for (row, (position, &index)) in visible.enumerate() {
        let p = &app.packages[index];
        let selected = position == app.selected;
        let shown = if selected {
            app.source
        } else {
            p.variants
                .iter()
                .position(|v| Some(v.source) == p.installed)
                .unwrap_or(0)
        };
        let Some(variant) = p.variants.get(shown) else {
            continue;
        };
        let mark = if app.is_marked(p) {
            Span::raw("◉ ").fg(PINK)
        } else if p.variants.iter().any(|v| app.queued(&p.name, v.source)) {
            Span::raw(format!("{} ", spinner(app.tick))).fg(PINK)
        } else {
            match (p.installed, &p.update) {
                (_, Some(_)) => Span::raw("↑ ").fg(AMBER),
                (Some(_), _) => Span::raw("✓ ").fg(GREEN),
                _ => Span::raw("  "),
            }
        };
        let bar = if selected {
            Span::raw(" ▌").fg(if app.list_focus { PINK } else { LINE })
        } else {
            Span::raw("  ")
        };
        let mut spans = vec![bar, mark];
        spans.extend(marked_name(&p.name, &app.query, name_w.saturating_sub(1)));
        spans.push(" ".into());
        if summary_w > 0 {
            spans.push(Span::raw(fit(&p.summary, summary_w - 2) + "  ").fg(DIM));
        }
        if source_w > 0 {
            let more = match p.variants.len() {
                1 => String::new(),
                n => format!(" +{}", n - 1),
            };
            let origin = crate::cli::origin(variant.source);
            let text = fit(origin, source_w.saturating_sub(more.len() + 1));
            let used = text.trim_end().chars().count() + more.len();
            spans.push(Span::raw(text.trim_end().to_string()).fg(source_color(variant.source)));
            spans.push(Span::raw(more).fg(DIM));
            spans.push(Span::raw(" ".repeat(source_w.saturating_sub(used))));
        }
        if version_w > 0 {
            let (text, color) = version_text(p, shown);
            spans.push(Span::raw(fit(&text, version_w)).fg(color));
        }
        let mut line = Line::from(spans);
        if selected {
            line = line.style(Style::new().bg(CHIP));
        }
        if stale {
            // poprzednie wyniki, przygaszone do czasu nowych
            line = line.style(Style::new().dim());
        }
        let at = Rect::new(inner.x, inner.y + row as u16, inner.width, 1);
        app.hits.borrow_mut().push((at, Target::Row(position)));
        frame.render_widget(line, at);
    }
}

/// Opis akcji pod `Enter`: ten sam w szczegółach i w stopce.
fn enter_label(app: &App) -> Option<&'static str> {
    if !app.marked.is_empty() {
        return Some("instaluj zaznaczone");
    }
    Some(match app.primary()? {
        Primary::Install => "instaluj",
        Primary::Launch => "uruchom",
        Primary::Update => "aktualizuj",
        Primary::Busy | Primary::Elsewhere(_) => return None,
    })
}

fn draw_details(frame: &mut Frame, app: &App, area: Rect) {
    if area.height == 0 {
        return;
    }
    let [line, inner] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    frame.render_widget(rule(line.width), line);
    let Some(p) = app.current() else { return };
    let v = &p.variants[app.source];
    let installed = p.installed == Some(v.source);

    let mut spans = vec![Span::raw(format!("  {}  ", p.name)).fg(PINK).bold()];
    let mut x = inner.x + Line::from(spans.clone()).width() as u16;
    for (i, variant) in p.variants.iter().enumerate() {
        let chip = badge(variant.source, i == app.source);
        let width = chip.content.chars().count() as u16;
        app.hits
            .borrow_mut()
            .push((Rect::new(x, inner.y, width, 1), Target::Chip(i)));
        x += width + 1;
        spans.push(chip);
        spans.push(" ".into());
    }
    let mut facts = Vec::new();
    let (version, color) = version_text(p, app.source);
    if !version.is_empty() {
        facts.push(Span::raw(format!("wersja {version}")).fg(color));
    }
    match v.size_mb {
        0 => {}
        mb if mb >= 1000 => facts.push(Span::raw(format!("{:.1} GB", mb as f32 / 1000.0))),
        mb => facts.push(Span::raw(format!("{mb} MB"))),
    }
    if installed {
        facts.push(Span::raw("✓ zainstalowany").fg(GREEN));
    } else if app.queued(&p.name, v.source) {
        let running = app
            .active
            .as_ref()
            .and_then(|a| a.job.item.as_ref())
            .is_some_and(|i| i.name == p.name);
        let text = if running { "w trakcie" } else { "w kolejce" };
        facts.push(Span::raw(text).fg(PINK));
    } else if let Some(Err(why)) = app.live.as_ref().map(|l| l.env.usable(v.source)) {
        facts.push(Span::raw(why.to_string()).fg(AMBER));
    }
    let mut second = vec![Span::raw("  ")];
    for (i, fact) in facts.into_iter().enumerate() {
        if i > 0 {
            second.push(Span::raw("  ·  ").fg(DIM));
        }
        second.push(fact);
    }
    let summary = fit(&p.summary, (inner.width as usize).saturating_sub(4));
    let mut lines = vec![
        Line::from(spans),
        Line::from(second),
        Line::from(format!("  {summary}")).fg(DIM),
    ];
    if crate::term::debug() {
        lines.push(
            Line::from(format!("  {} · {}", v.id, v.source.description()))
                .fg(source_color(v.source)),
        );
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

/// Wykrywa etap, przybliżony postęp (0..1) i linię z zależnościami na podstawie logu instalacji.
fn job_telemetry(lines: &[String]) -> (&'static str, Option<f32>, Option<String>) {
    let mut stage = "sprawdzanie";
    let mut est: Option<f32> = None;
    let mut deps: Option<String> = None;
    for l in lines.iter().rev() {
        let low = l.to_lowercase();
        if deps.is_none()
            && (low.contains("installing dependencies")
                || low.contains("zależnośc")
                || low.contains("dependency")
                || low.contains("packages (")
                || low.contains("layered:"))
        {
            deps = Some(l.trim().chars().take(72).collect());
        }
        if let Some(p) = crate::term::progress(l) {
            if let Some(f) = crate::term::fraction(&p) {
                let st = if low.contains("download") || low.contains("pobier") {
                    "pobieranie"
                } else if low.contains("unpack") || low.contains("rozpak") {
                    "rozpakowywanie"
                } else if low.contains("install") || low.contains("instal") {
                    "instalowanie"
                } else {
                    "postęp"
                };
                return (st, Some(f), deps);
            }
        }
        if est.is_none() {
            if low.contains("regenerating rpmdb") || low.contains("apply-live") || low.contains("zastosow") {
                stage = "finalizacja (rpmdb)";
                est = Some(0.95);
            } else if low.contains("sanitycheck") || low.contains("trigger") {
                stage = "konfiguracja";
                est = Some(0.86);
            } else if low.contains("unpack") || low.contains("installing") || low.contains("instalow") || low.contains("rozpak") {
                stage = "instalowanie";
                est = Some(0.70);
            } else if low.contains("download") || low.contains("fetching") || low.contains("pobier") {
                stage = "pobieranie";
                est = Some(0.45);
            } else if low.contains("resolving") || low.contains("checking") || low.contains("sprawdz") || low.contains("wczytywanie") {
                stage = "sprawdzanie";
                est = Some(0.18);
            }
        }
    }
    (stage, est, deps)
}

/// Pasek kolejki: co trwa (etap, pasek postępu, %, zależności, `[p]` ukryj/pokaż), co czeka, co zaznaczone.
fn draw_jobs(frame: &mut Frame, app: &App, area: Rect) {
    let waiting = match app.queue.len() {
        0 => String::new(),
        n => format!("  · w kolejce: {n}"),
    };
    let line = if let Some(active) = &app.active {
        let title = active.job.title();
        if !app.show_job_details {
            let s = active
                .running
                .as_ref()
                .map(|r| {
                    let secs = r.started.elapsed().as_secs();
                    format!(" {}:{:02}", secs / 60, secs % 60)
                })
                .unwrap_or_default();
            let hidden = Line::from(vec![
                Span::raw(format!(" {} ", spinner(app.tick))).fg(PINK),
                Span::raw(title).bold(),
                Span::raw(format!("{s}{waiting}  · [p] pokaż pasek")).fg(DIM),
            ]);
            frame.render_widget(hidden.style(Style::new().bg(CHIP)), area);
            return;
        }
        let (stage, part, deps) = match &active.running {
            Some(running) => job_telemetry(&running.lines),
            None => ("demo", Some(active.percent as f32 / 100.0), None),
        };
        let mut spans = vec![
            Span::raw(format!(" {} ", spinner(app.tick))).fg(PINK),
            Span::raw(title).bold(),
            Span::raw(format!(" · {stage} ")).fg(AMBER),
        ];
        let used = Line::from(spans.clone()).width() + waiting.chars().count() + 26;
        let width = (area.width as usize).saturating_sub(used).min(24) as u16;
        if width >= 6 {
            spans.extend(match part {
                Some(part) => bar(width, part).spans,
                None => comet(width, app.tick).spans,
            });
        }
        let pct_time = match (&active.running, part) {
            (Some(running), Some(part)) => {
                let s = running.started.elapsed().as_secs();
                format!(" {:>3}% · {}:{:02}", (part * 100.0) as u16, s / 60, s % 60)
            }
            (None, Some(part)) => format!(" {:>3}%", (part * 100.0) as u16),
            (Some(running), None) => {
                let s = running.started.elapsed().as_secs();
                format!(" {}:{:02}", s / 60, s % 60)
            }
            (None, None) => String::new(),
        };
        spans.push(Span::raw(pct_time).fg(DIM));
        if let Some(d) = deps {
            spans.push(Span::raw(format!("  · zal: {d}")).fg(DIM));
        }
        spans.push(Span::raw(format!("{waiting}  [p] ukryj")).fg(DIM));
        Line::from(spans)
    } else if !app.queue.is_empty() {
        Line::from(format!(" czeka na terminal{waiting}")).fg(AMBER)
    } else if !app.marked.is_empty() {
        let names: Vec<&str> = app.marked.iter().map(|m| m.name.as_str()).collect();
        Line::from(format!(
            " ◉ zaznaczone {}: {}",
            names.len(),
            names.join(", ")
        ))
        .fg(PINK)
    } else if let Some((text, _)) = &app.flash {
        if text.starts_with("Przerwano") {
            Line::from(format!(" ✕ {text}")).fg(AMBER)
        } else {
            Line::from(format!(" ✓ {text}")).fg(GREEN)
        }
    } else {
        Line::default()
    };
    frame.render_widget(line.style(Style::new().bg(CHIP)), area);
}

fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    let mut keys: Vec<(&str, &str)> = Vec::new();
    if let Some(label) = enter_label(app) {
        keys.push(("Enter", label));
    }
    let installed = if app.marked.is_empty() {
        app.current().is_some_and(|p| p.installed.is_some())
    } else {
        app.marked.iter().any(|m| m.installed)
    };
    if installed {
        keys.push(("Del", "usuń"));
    }
    if app.list_focus {
        if app.current().is_some_and(|p| p.update.is_some()) {
            keys.push(("u", "aktualizuj"));
        }
        keys.push(("Spacja", "zaznacz"));
        keys.push(("/", "pisz"));
    } else if !app.results.is_empty() {
        keys.push(("↓", "lista"));
    }
    if app.current().is_some_and(|p| p.variants.len() > 1) {
        keys.push(("←→", "źródło"));
    }
    if app.view == View::Updates {
        keys.push(("Ctrl+U", "wszystko"));
    }
    if app.active.is_some() {
        keys.push((if app.list_focus { "x" } else { "Ctrl+X" }, "przerwij"));
    }
    keys.push(("Tab", "widok"));
    let mut spans = vec![Span::raw(" ")];
    // miejsce na „?” jest zarezerwowane
    let mut used = 1 + "?pomoc".len() + 5;
    for (key, label) in keys {
        let width = key.chars().count() + label.chars().count() + 5;
        // ucięty skrót myli bardziej niż brakujący
        if used + width > area.width as usize {
            continue;
        }
        used += width;
        spans.push(Span::raw(format!(" {key} ")).fg(FG).bg(CHIP).bold());
        spans.push(Span::raw(format!(" {label}  ")).fg(DIM));
    }
    spans.push(Span::raw(" ? ").fg(FG).bg(CHIP).bold());
    spans.push(Span::raw(" pomoc").fg(DIM));
    frame.render_widget(Line::from(spans), area);
}

/// Okienko na środku, wysokie na tyle, ile trzeba.
fn popup(frame: &mut Frame, title: &str, accent: Color, mut lines: Vec<Line>) {
    let screen = frame.area();
    let width = screen.width.saturating_sub(6).clamp(10.min(screen.width), 76);
    let text_width = width.saturating_sub(4).max(1) as usize;
    let height: usize = lines
        .iter()
        .map(|l| l.width().max(1).div_ceil(text_width))
        .sum();
    let height = (height as u16 + 2).min(screen.height);
    // ostatni wiersz to klawisze: ma być widać nawet w maleńkim oknie
    let hint = lines.pop().unwrap_or_default();
    let [row] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(screen);
    let [area] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(row);
    frame.render_widget(Clear, area);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(accent))
        .title(Span::raw(format!(" {title} ")).fg(accent).bold())
        .padding(Padding::horizontal(1))
        .style(Style::new().bg(BG).fg(FG));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [body, last] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(inner);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body);
    frame.render_widget(hint, last);
}

fn draw_confirm(frame: &mut Frame, jobs: &[Job], commands: bool) {
    let width = frame.area().width.saturating_sub(10).min(72) as usize;
    let name_w = (width / 3).clamp(8, 24);
    let mut lines = Vec::new();
    for job in jobs {
        let Some(item) = &job.item else {
            lines.push(Line::from("System, aplikacje i kontenery, jak lpm update.").bold());
            lines.push(Line::from("Zajmie terminal i może poprosić o hasło.").fg(DIM));
            continue;
        };
        let v = &item.variant;
        let version = match &item.new_version {
            Some(new) if job.action == Action::Update && !new.is_empty() => {
                format!("{} → {new}", v.version)
            }
            _ => v.version.clone(),
        };
        lines.push(Line::from(vec![
            Span::raw(fit(&item.name, name_w) + " ").bold(),
            Span::raw(fit(crate::cli::origin(v.source), 9)).fg(source_color(v.source)),
            Span::raw(format!(" {}  ", fit(&version, 17))).fg(DIM),
            Span::raw(job.size.clone().unwrap_or_default()),
        ]));
        if let Some(warning) = job.warning {
            lines.push(Line::from(format!("  ⚠ {warning}")).fg(AMBER));
        }
        if let Some(also) = &job.also {
            lines.push(Line::from(format!("  ⚠ {also}")).fg(AMBER));
        }
    }
    if commands {
        lines.push(Line::from(""));
        lines.extend(
            jobs.iter()
                .flat_map(|j| &j.commands)
                .map(|c| Line::from(format!("$ {c}")).fg(VIOLET)),
        );
    }
    lines.push(Line::from(""));
    let action = jobs.first().map_or(Action::Install, |j| j.action);
    let (title, verb, color) = match action {
        Action::Install => ("instalować?", "instaluj", PINK),
        Action::Remove => ("usunąć?", "usuń", AMBER),
        Action::Update => ("zaktualizować?", "aktualizuj", PINK),
    };
    lines.push(Line::from(vec![
        Span::raw(" Enter ").fg(BG).bg(color).bold(),
        Span::raw(format!(" {verb}   ")),
        Span::raw("p polecenia   Esc anuluj").fg(DIM),
    ]));
    popup(frame, title, color, lines);
}

const HELP: [(&str, &str); 11] = [
    ("pisanie", "szukaj albo filtruj"),
    ("↑ ↓ PgUp PgDn", "wybór na liście (także kółkiem i kliknięciem)"),
    ("← →", "źródło programu"),
    ("Enter", "instaluj, uruchom albo aktualizuj"),
    ("Del", "usuń"),
    ("Spacja", "zaznacz kilka naraz (na liście)"),
    ("u", "aktualizuj wybrany (na liście)"),
    ("Ctrl+U", "aktualizuj wszystko"),
    ("x, Ctrl+X", "przerwij bieżące zadanie"),
    ("Tab, Shift+Tab", "szukaj, zainstalowane, aktualizacje"),
    ("Esc", "cofnij o krok, na końcu wyjście"),
];

fn draw_modal(frame: &mut Frame, app: &App) {
    let hint = |text: &'static str| Line::from(text).fg(DIM);
    match &app.modal {
        Modal::None => {}
        Modal::Confirm { jobs, commands } => draw_confirm(frame, jobs, *commands),
        Modal::Help => {
            let mut lines: Vec<Line> = HELP
                .iter()
                .map(|(key, what)| {
                    Line::from(vec![
                        Span::raw(fit(key, 16)).bold(),
                        Span::raw(*what).fg(DIM),
                    ])
                })
                .collect();
            lines.push(Line::from(""));
            lines.push(hint("dowolny klawisz zamyka"));
            popup(frame, "pomoc", PINK, lines);
        }
        Modal::Notice { ok, text } => {
            let color = if *ok { GREEN } else { AMBER };
            let mut lines: Vec<Line> = text.lines().map(|l| Line::from(l.to_string())).collect();
            lines.push(Line::from(""));
            lines.push(hint("Enter: dalej"));
            popup(frame, "lpm", color, lines);
        }
        Modal::Cancel(title) => {
            popup(
                frame,
                "przerwać?",
                AMBER,
                vec![
                    Line::from(title.clone()).bold(),
                    Line::from(""),
                    hint("Enter: przerwij    Esc: niech trwa"),
                ],
            );
        }
        Modal::Quit => popup(
            frame,
            "wyjść?",
            AMBER,
            vec![
                Line::from("Coś jeszcze działa albo czeka w kolejce. Wyjście to przerwie."),
                Line::from(""),
                hint("Enter: wyjdź    Esc: zostań"),
            ],
        ),
        Modal::Terminal => {
            let title = app.queue.front().map(Job::title).unwrap_or_default();
            popup(
                frame,
                "teraz terminal",
                PINK,
                vec![
                    Line::from(title).bold(),
                    Line::from("lpm odda ekran, żeby można było wpisać hasło.").fg(DIM),
                    Line::from(""),
                    hint("Enter: dalej    Esc: pomiń to zadanie"),
                ],
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyCode;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn screen(app: &App, w: u16, h: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer();
        buffer
            .content()
            .chunks(w as usize)
            .map(|row| row.iter().map(|c| c.symbol()).collect::<String>() + "\n")
            .collect()
    }

    /// Każda klatka musi się narysować, także w maleńkim terminalu.
    #[test]
    fn every_frame_draws_in_any_size() {
        for (w, h) in [(1, 1), (20, 6), (40, 12), (80, 24), (120, 32)] {
            let mut app = App::new("");
            for code in [
                KeyCode::Char('?'),
                KeyCode::Esc,
                KeyCode::Down,
                KeyCode::Char(' '),
                KeyCode::Char(' '),
                KeyCode::Enter,
                KeyCode::Char('p'),
                KeyCode::Enter,
                KeyCode::Char('x'),
                KeyCode::Esc,
                KeyCode::Tab,
                KeyCode::Tab,
                KeyCode::Char('z'),
            ] {
                app.key(code.into());
                for _ in 0..5 {
                    screen(&app, w, h);
                    app.advance();
                }
            }
        }
    }

    #[test]
    fn confirmation_names_source_version_and_size() {
        let mut app = App::new("vlc");
        app.key(KeyCode::Enter.into());
        let text = screen(&app, 100, 24);
        for part in ["instalować?", "vlc", "System", "MB", "Enter  instaluj"] {
            assert!(text.contains(part), "brak {part}:\n{text}");
        }
    }

    #[test]
    fn mouse_picks_rows_and_tabs() {
        use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let mut app = App::new("");
        screen(&app, 100, 24);
        let click = |app: &mut App, column, row| {
            app.mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column,
                row,
                modifiers: KeyModifiers::NONE,
            })
        };
        // wiersze listy zaczynają się pod nagłówkiem, polem, linią i nazwami kolumn
        click(&mut app, 10, 6);
        assert_eq!(app.selected, 2);
        click(&mut app, 18, 0);
        assert_eq!(app.view, View::Installed);
    }

    #[test]
    fn enter_is_described_the_same_way_everywhere() {
        let mut app = App::new("htop");
        assert!(screen(&app, 100, 24).contains("uruchom"));
        app.key(KeyCode::Right.into());
        assert!(!screen(&app, 100, 24).contains("instaluj"));
    }
}
