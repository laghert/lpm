//! Rysowanie interfejsu. Animacje liczą się z numeru klatki (ok. 30 na sekundę).

use crate::app::{App, Job, Modal, Status, View};
use crate::demo::Source;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Margin, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Clear, Padding, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState,
    Wrap,
};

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

/// Napis, po którym płyną kolory.
fn shimmer(text: &str, tick: u64) -> Vec<Span<'static>> {
    let n = text.chars().count().max(1) as f32;
    text.chars()
        .enumerate()
        .map(|(i, c)| {
            let x = i as f32 / n * 0.6 - tick as f32 / 90.0;
            Span::raw(c.to_string()).fg(wave(x)).bold()
        })
        .collect()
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

fn panel(title: &str) -> Block<'_> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(LINE))
        .title(Span::raw(format!(" {title} ")).fg(PINK).bold())
        .padding(Padding::horizontal(1))
}

/// Puszcza płynące kolory po obramowaniu już narysowanej ramki.
fn glow(frame: &mut Frame, area: Rect, tick: u64) {
    let buffer = frame.buffer_mut();
    let length = (area.width + area.height).max(1) as f32;
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let edge = y == area.top()
                || y + 1 == area.bottom()
                || x == area.left()
                || x + 1 == area.right();
            if edge
                && let Some(cell) = buffer.cell_mut((x, y))
                && "─│╭╮╰╯".contains(cell.symbol())
            {
                let at = ((x - area.left()) + (y - area.top())) as f32 / length;
                cell.set_fg(wave(at - tick as f32 / 60.0));
            }
        }
    }
}

pub fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    frame.render_widget(Block::new().style(Style::new().bg(BG).fg(FG)), area);
    let [header, search, body, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Min(8),
        Constraint::Length(1),
    ])
    .areas(area);

    draw_header(frame, app, header);
    draw_search(frame, app, search);

    if app.view == View::Search && app.live.is_some() && app.query.is_empty() {
        draw_welcome(frame, app, body);
    } else {
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(54), Constraint::Percentage(46)])
                .areas(body);
        draw_list(frame, app, left);
        draw_details(frame, app, right);
    }
    draw_footer(frame, app, footer);
    draw_modal(frame, app);
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect) {
    let [top, status, rule] = Layout::vertical([Constraint::Length(1); 3]).areas(area);
    let mut spans = vec![Span::raw("  ◆ ").fg(wave(app.tick as f32 / 60.0))];
    spans.extend(shimmer("lpm", app.tick));
    spans.push(Span::raw("  laghert package manager   ").fg(DIM));
    let remembered = app
        .live
        .as_ref()
        .map_or(0, |l| l.have.iter().filter(|i| i.explicit).count());
    let mut tabs = vec![(View::Search, "Szukaj".to_string())];
    tabs.push((
        View::Installed,
        if remembered > 0 {
            format!("Zainstalowane ({remembered})")
        } else {
            "Zainstalowane".into()
        },
    ));
    if app.live.is_none() {
        let updates = app.packages.iter().filter(|p| p.update.is_some()).count();
        tabs.push((
            View::Updates,
            if updates > 0 {
                format!("Aktualizacje ({updates})")
            } else {
                "Aktualizacje".into()
            },
        ));
    }
    for (view, label) in tabs {
        let span = Span::raw(format!(" {label} "));
        spans.push(if view == app.view {
            span.fg(BG).bg(PINK).bold()
        } else {
            span.fg(DIM)
        });
        spans.push(" ".into());
    }
    frame.render_widget(Line::from(spans), top);

    match &app.live {
        None => frame.render_widget(
            Paragraph::new(Span::raw("TRYB DEMO  ").fg(AMBER).bold()).alignment(Alignment::Right),
            status,
        ),
        Some(live) if !crate::term::debug() => {
            let searching = live.status.iter().any(|(_, s)| *s == Status::Searching);
            let mut line = vec![Span::raw("  ")];
            if searching {
                line.push(Span::raw(format!("{} szukam…", spinner(app.tick))).fg(PINK));
            } else if crate::index::DOWNLOADING.load(std::sync::atomic::Ordering::Relaxed) {
                line.push(Span::raw("pobieram listę pakietów…").fg(PINK));
            } else if !live.errors.is_empty() {
                line.push(Span::raw("nie wszystko udało się przeszukać").fg(AMBER));
            }
            frame.render_widget(Line::from(line), status);
        }
        Some(live) => {
            let mut line = vec![Span::raw("  ")];
            for (backend, state) in live.status {
                let (mark, text, color) = match state {
                    Status::Idle => ("○", String::new(), DIM),
                    Status::Searching => (spinner(app.tick), String::new(), PINK),
                    // liczba dolicza się od zera
                    Status::Found(n) => {
                        let shown =
                            (n as f32 * eased(app.tick, app.results_at, 18)).round() as usize;
                        ("●", format!(" {shown}"), GREEN)
                    }
                    Status::Failed => ("✗", String::new(), AMBER),
                };
                line.push(Span::raw(format!("{mark} ")).fg(color));
                line.push(Span::raw(backend.label()).fg(DIM));
                line.push(Span::raw(format!("{text}   ")).fg(color));
            }
            if crate::index::DOWNLOADING.load(std::sync::atomic::Ordering::Relaxed) {
                line.push(Span::raw("pobieram listę pakietów…  ").fg(PINK));
            }
            line.extend(
                live.errors
                    .iter()
                    .map(|e| Span::raw(format!("{e}  ")).fg(AMBER)),
            );
            frame.render_widget(Line::from(line), status);
        }
    }

    // linia, po której płynie światło
    let width = rule.width.max(1) as f32;
    let light: Vec<Span> = (0..rule.width)
        .map(|x| Span::raw("▁").fg(wave(x as f32 / width - app.tick as f32 / 75.0)))
        .collect();
    frame.render_widget(Line::from(light), rule);
}

fn draw_search(frame: &mut Frame, app: &App, area: Rect) {
    let searching = app
        .live
        .as_ref()
        .is_some_and(|l| l.status.iter().any(|(_, s)| *s == Status::Searching));
    let prompt = if searching {
        format!(" {} ", spinner(app.tick))
    } else {
        " ❯ ".to_string()
    };
    let cursor = if app.tick % 30 < 18 { "▏" } else { " " };
    let mut spans = vec![
        Span::raw(prompt).fg(PINK).bold(),
        Span::raw(app.query.clone()).bold(),
        Span::raw(cursor).fg(PINK),
    ];
    if app.query.is_empty() {
        spans.push(Span::raw(" wpisz nazwę programu…").fg(DIM));
    }
    let title = if app.view == View::Search {
        "szukaj"
    } else {
        "filtruj"
    };
    frame.render_widget(Paragraph::new(Line::from(spans)).block(panel(title)), area);
    if searching {
        glow(frame, area, app.tick);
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

/// Ekran przed pierwszym zapytaniem: logo odsłania się, potem płyną po nim kolory.
fn draw_welcome(frame: &mut Frame, app: &App, area: Rect) {
    let tick = app.tick;
    let mut lines: Vec<Line> = Vec::new();
    if area.height >= 18 && area.width >= 40 {
        let width = LOGO[0].chars().count();
        let reveal = (eased(tick, 0, 24) * (width + LOGO.len()) as f32) as usize;
        for (row, text) in LOGO.iter().enumerate() {
            let spans: Vec<Span> = text
                .chars()
                .enumerate()
                .map(|(i, c)| {
                    let shown = if i + row < reveal { c } else { ' ' };
                    let x = (i + row * 2) as f32 / (width * 2) as f32 - tick as f32 / 120.0;
                    Span::raw(shown.to_string()).fg(wave(x))
                })
                .collect();
            lines.push(Line::from(spans).alignment(Alignment::Center));
        }
        lines.push(Line::from(""));
    }
    let tagline = if crate::term::debug() {
        "system · flatpak · snap · ubuntu · pacman · aur"
    } else {
        "wszystkie programy w jednym miejscu"
    };
    lines.push(Line::from(tagline).fg(FG).alignment(Alignment::Center));
    lines.push(
        Line::from("zacznij pisać nazwę programu")
            .fg(DIM)
            .alignment(Alignment::Center),
    );
    lines.push(Line::from(""));
    let commands = [
        ("lpm install vlc", "instaluje"),
        ("lpm run vlc    ", "uruchamia"),
        ("lpm remove vlc ", "usuwa"),
        ("lpm list       ", "pokazuje, co zainstalował"),
        ("lpm update     ", "aktualizuje wszystko"),
    ];
    for (i, (command, what)) in commands.iter().enumerate() {
        // wiersze pojawiają się jeden po drugim
        if tick < 12 + i as u64 * 3 {
            lines.push(Line::from(""));
            continue;
        }
        lines.push(
            Line::from(vec![
                Span::raw(*command).fg(VIOLET).bold(),
                Span::raw(format!("   {what:<26}")).fg(DIM),
            ])
            .alignment(Alignment::Center),
        );
    }
    let height = (lines.len() as u16).min(area.height);
    let [middle] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(area);
    frame.render_widget(Paragraph::new(lines), middle);
}

/// Nazwa z wyróżnionym fragmentem pasującym do zapytania.
fn marked(name: &str, query: &str, width: usize) -> Vec<Span<'static>> {
    let shown = format!("{name:<width$.width$} ");
    let q = query.trim().to_ascii_lowercase();
    match shown.to_ascii_lowercase().find(&q) {
        Some(at) if !q.is_empty() => vec![
            Span::raw(shown[..at].to_string()).bold(),
            Span::raw(shown[at..at + q.len()].to_string())
                .fg(PINK)
                .bold()
                .underlined(),
            Span::raw(shown[at + q.len()..].to_string()).bold(),
        ],
        _ => vec![Span::raw(shown).bold()],
    }
}

/// Migoczące paski w miejscu wyników, które dopiero przyjdą.
fn skeleton(frame: &mut Frame, area: Rect, tick: u64) {
    const WIDTHS: [usize; 7] = [18, 12, 22, 15, 9, 20, 14];
    let lines: Vec<Line> = (0..area.height as usize)
        .map(|row| {
            let width = WIDTHS[row % WIDTHS.len()];
            let cells = |count: usize, offset: usize| -> Vec<Span<'static>> {
                (0..count)
                    .map(|i| {
                        let x = (i + offset + row) as f32 / 40.0 - tick as f32 / 25.0;
                        let light = (x * std::f32::consts::TAU).sin() * 0.5 + 0.5;
                        Span::raw("▄").fg(mix((38, 32, 62), (96, 76, 150), light))
                    })
                    .collect()
            };
            let mut spans = vec![Span::raw("  ")];
            spans.extend(cells(width, 0));
            spans.push(Span::raw(" ".repeat(30 - width)));
            spans.extend(cells(6, 30));
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_list(frame: &mut Frame, app: &App, area: Rect) {
    let title = match app.view {
        View::Search => format!("wyniki: {}", app.results.len()),
        View::Installed => format!("zainstalowane: {}", app.results.len()),
        View::Updates => format!("aktualizacje: {}", app.results.len()),
    };
    let block = panel(&title);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if app.results.is_empty() {
        let waiting = app.view == View::Search
            && app.live.as_ref().is_some_and(|l| {
                app.query.trim().chars().count() >= crate::search::MIN_QUERY
                    && l.status
                        .iter()
                        .any(|(_, s)| matches!(s, Status::Idle | Status::Searching))
            });
        if waiting {
            skeleton(frame, inner, app.tick);
            return;
        }
        let text = match app.view {
            View::Search if app.live.is_some() && app.query.trim().chars().count() < 2 => {
                "Wpisz co najmniej 2 znaki."
            }
            View::Search => "Nic nie znaleziono.",
            View::Installed => "lpm jeszcze niczego tu nie zainstalował.",
            View::Updates => "Wszystko aktualne ✓",
        };
        frame.render_widget(
            Paragraph::new(text).fg(DIM).alignment(Alignment::Center),
            inner,
        );
        return;
    }

    let height = inner.height.max(1) as usize;
    // zaznaczenie zostaje widoczne
    let first = app.selected.saturating_sub(height - 1);
    let name_width = (inner.width as usize).saturating_sub(22).clamp(16, 30);
    let age = app.tick.saturating_sub(app.results_at);
    let visible = app.results.iter().enumerate().skip(first).take(height);
    for (row, (position, &index)) in visible.enumerate() {
        // kaskada: każdy kolejny wiersz wjeżdża odrobinę później
        let Some(local) = age.checked_sub(row as u64 / 2) else {
            break;
        };
        let slide = ((1.0 - eased(local, 0, 7)) * 8.0).round() as u16;
        let p = &app.packages[index];
        let selected = position == app.selected;
        let mark = match (p.installed, p.update) {
            (_, Some(_)) => Span::raw("↑ ").fg(AMBER),
            (Some(_), _) => Span::raw("✓ ").fg(GREEN),
            _ => Span::raw("  "),
        };
        let bar = if selected {
            Span::raw("▌").fg(wave(app.tick as f32 / 45.0))
        } else {
            Span::raw(" ")
        };
        let mut spans = vec![bar, mark];
        spans.extend(marked(&p.name, &app.query, name_width));
        spans.extend(p.variants.iter().map(|v| badge(v.source, false)));
        let mut line = Line::from(spans);
        if selected {
            // tło zaznaczenia delikatnie pulsuje
            let pulse = (app.tick as f32 / 14.0).sin() * 0.5 + 0.5;
            line = line.style(Style::new().bg(mix((48, 36, 84), (70, 46, 112), pulse)));
        }
        let at = Rect {
            x: inner.x + slide.min(inner.width),
            y: inner.y + row as u16,
            width: inner.width.saturating_sub(slide),
            height: 1,
        }
        .intersection(inner);
        frame.render_widget(line, at);
    }

    if app.results.len() > height {
        let mut scroll = ScrollbarState::new(app.results.len()).position(app.selected);
        let bar = Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .track_symbol(Some("│"))
            .thumb_symbol("┃")
            .track_style(Style::new().fg(LINE))
            .thumb_style(Style::new().fg(PINK));
        let track = area.inner(Margin {
            vertical: 1,
            horizontal: 0,
        });
        frame.render_stateful_widget(bar, track, &mut scroll);
    }
}

fn draw_details(frame: &mut Frame, app: &App, area: Rect) {
    let Some(p) = app.current() else {
        frame.render_widget(panel("szczegóły"), area);
        return;
    };
    let v = &p.variants[app.source];
    let installed = p.installed == Some(v.source);
    let mut lines = vec![
        Line::from(""),
        Line::from(shimmer(&p.name, app.tick)),
        Line::from(p.summary.clone()).fg(DIM),
        Line::from(""),
    ];
    let mut sources = Vec::new();
    for (i, variant) in p.variants.iter().enumerate() {
        sources.push(badge(variant.source, i == app.source));
        sources.push(" ".into());
    }
    let debug = crate::term::debug();
    lines.push(Line::from(sources));
    if debug {
        lines.push(Line::from(v.source.description()).fg(source_color(v.source)));
    }
    lines.push(Line::from(""));
    let size = match v.size_mb {
        0 => "—".to_string(),
        mb if mb >= 1000 => format!("{:.1} GB", mb as f32 / 1000.0),
        mb => format!("{mb} MB"),
    };
    let version = if v.version.is_empty() {
        "—".to_string()
    } else {
        v.version.clone()
    };
    let mut rows = vec![("wersja", version), ("rozmiar", size)];
    if debug {
        rows.insert(0, ("pakiet", v.id.clone()));
    }
    for (key, value) in rows {
        lines.push(Line::from(vec![
            Span::raw(format!("{key:<9}")).fg(DIM),
            Span::raw(value),
        ]));
    }
    if installed {
        let status = match p.update {
            Some(new) => Span::raw(format!("↑ dostępna {new}")).fg(AMBER),
            None => Span::raw("✓ zainstalowany").fg(GREEN),
        };
        lines.push(Line::from(vec![Span::raw("stan     ").fg(DIM), status]));
    }
    lines.push(Line::from(""));
    if installed && app.live.is_some() {
        lines.push(Line::from(vec![
            Span::raw(" Enter ").fg(BG).bg(GREEN).bold(),
            Span::raw(" uruchom    ").fg(DIM),
            Span::raw(" Del ").fg(BG).bg(AMBER).bold(),
            Span::raw(" usuń").fg(DIM),
        ]));
        if debug {
            lines.push(Line::from(""));
            lines.push(Line::from(format!("$ lpm run {}", p.name)).fg(VIOLET));
        }
    } else if !debug {
        lines.push(Line::from(vec![
            Span::raw(" Enter ").fg(BG).bg(PINK).bold(),
            Span::raw(if installed { " aktualizuj" } else { " zainstaluj" }).fg(DIM),
        ]));
    } else {
        lines.push(Line::from("polecenie").fg(DIM));
        let commands = if installed && p.update.is_none() {
            v.source.remove_commands(&v.id)
        } else {
            v.source.install_commands(v)
        };
        lines.extend(
            commands
                .into_iter()
                .map(|c| Line::from(format!("$ {c}")).fg(VIOLET)),
        );
    }
    frame.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(panel("szczegóły")),
        area,
    );
}

fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    let installed = app.current().is_some_and(|p| {
        p.variants
            .get(app.source)
            .is_some_and(|v| p.installed == Some(v.source))
    });
    let enter = if app.live.is_some() && installed {
        "uruchom"
    } else {
        "instaluj"
    };
    let mut keys = vec![
        ("↑↓", "wybór"),
        ("←→", "źródło"),
        ("Enter", enter),
        ("Del", "usuń"),
        ("Tab", "widok"),
    ];
    if app.live.is_none() {
        keys.push(("Ctrl+U", "aktualizuj"));
    }
    keys.push(("Esc", "wyjdź"));
    let mut spans = vec![Span::raw(" ")];
    for (key, label) in keys {
        spans.push(Span::raw(format!(" {key} ")).fg(FG).bg(CHIP).bold());
        spans.push(Span::raw(format!(" {label}  ")).fg(DIM));
    }
    frame.render_widget(Line::from(spans), area);
}

/// Okienko rosnące od środka; `None`, póki jest za małe na treść.
fn popup(
    frame: &mut Frame,
    app: &App,
    height: u16,
    title: &str,
    accent: Option<Color>,
) -> Option<Rect> {
    let screen = frame.area();
    let grow = eased(app.tick, app.modal_at, 7);
    let full_width = screen.width.saturating_sub(8).min(84);
    let width = ((full_width as f32 * (0.4 + 0.6 * grow)) as u16).max(4);
    let height = ((height.min(screen.height) as f32 * grow) as u16).max(2);
    let [row] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(screen);
    let [area] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(row);
    frame.render_widget(Clear, area);
    let block = panel(title)
        .border_style(Style::new().fg(accent.unwrap_or(PINK)))
        .style(Style::new().bg(BG).fg(FG));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if accent.is_none() {
        glow(frame, area, app.tick);
    }
    (grow > 0.85).then_some(inner)
}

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

fn confirm_lines<'a>(app: &App, job: &Job) -> Vec<Line<'a>> {
    let mut lines = vec![Line::from(job.title.clone()).bold(), Line::from("")];
    if crate::term::debug() {
        lines.extend(
            job.commands
                .iter()
                .map(|c| Line::from(format!("$ {c}")).fg(VIOLET)),
        );
    }
    if let Some(also) = &job.also {
        lines.push(Line::from(format!("⚠ {also}")).fg(AMBER));
    }
    let demo_has = |s: Source| app.live.is_none() && job.changes.iter().any(|c| c.source == s);
    let warning = job.warning.or_else(|| {
        if demo_has(Source::Aur) {
            Some("AUR: sprawdź PKGBUILD przed instalacją.")
        } else if demo_has(Source::Windows) {
            Some("Potrzebny instalator .exe. W demo udajemy, że leży w Pobranych.")
        } else {
            None
        }
    });
    if let Some(warning) = warning {
        lines.push(Line::from(""));
        lines.push(Line::from(format!("⚠ {warning}")).fg(AMBER));
    }
    lines.push(Line::from(""));
    let hint = if job.real.is_some() || job.steps.is_some() {
        "Enter: wykonaj    Esc: anuluj"
    } else {
        "Enter: wykonaj (na niby)    Esc: anuluj"
    };
    lines.push(Line::from(hint).fg(DIM));
    lines
}

fn draw_modal(frame: &mut Frame, app: &App) {
    match &app.modal {
        // interfejs zaraz się schowa i odda terminal
        Modal::None | Modal::Terminal(_) | Modal::Launch(_) => {}
        Modal::Confirm(job) => {
            let lines = confirm_lines(app, job);
            // długie polecenia się zawijają, stąd zapas
            let height = (lines.len() + job.commands.len() + 3) as u16;
            if let Some(inner) = popup(frame, app, height, "potwierdź", None) {
                frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
            }
        }
        Modal::Running(job) => {
            let Some(inner) = popup(frame, app, 8, "pracuję (symulacja)", None) else {
                return;
            };
            let [title, progress, command] = Layout::vertical([
                Constraint::Length(2),
                Constraint::Length(1),
                Constraint::Min(1),
            ])
            .areas(inner);
            frame.render_widget(
                Line::from(vec![
                    Span::raw(format!("{} ", spinner(app.tick))).fg(PINK),
                    job.title.clone().bold(),
                    Span::raw(format!("  {}%", job.progress)).fg(DIM),
                ]),
                title,
            );
            frame.render_widget(bar(progress.width, job.progress as f32 / 100.0), progress);
            let step = (job.progress as usize * job.commands.len() / 101)
                .min(job.commands.len().saturating_sub(1));
            if let Some(line) = job.commands.get(step).filter(|_| crate::term::debug()) {
                frame.render_widget(
                    Paragraph::new(format!("\n$ {line}"))
                        .fg(DIM)
                        .wrap(Wrap { trim: false }),
                    command,
                );
            }
        }
        Modal::Installing(job, running) => {
            let Some(inner) = popup(frame, app, 12, "pracuję", None) else {
                return;
            };
            let [head, progress, body, hint] = Layout::vertical([
                Constraint::Length(3),
                Constraint::Length(2),
                Constraint::Min(1),
                Constraint::Length(1),
            ])
            .areas(inner);
            let secs = running.started.elapsed().as_secs();
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(vec![
                        Span::raw(format!("{} ", spinner(app.tick))).fg(PINK),
                        job.title.clone().bold(),
                    ]),
                    Line::from(format!(
                        "trwa {}:{:02}, duże programy pobierają się długo",
                        secs / 60,
                        secs % 60
                    ))
                    .fg(DIM),
                ]),
                head,
            );
            let part = running
                .lines
                .iter()
                .rev()
                .find_map(|l| crate::term::progress(l))
                .and_then(|p| crate::term::fraction(&p));
            match part {
                Some(part) => frame.render_widget(bar(progress.width, part), progress),
                None => frame.render_widget(comet(progress.width, app.tick), progress),
            }
            let lines: Vec<Line> = if crate::term::debug() {
                running
                    .lines
                    .iter()
                    .map(|l| Line::from(l.clone()).fg(VIOLET))
                    .collect()
            } else {
                running
                    .lines
                    .iter()
                    .rev()
                    .find_map(|l| crate::term::progress(l))
                    .map(|p| Line::from(format!("postęp: {p}")).fg(DIM))
                    .into_iter()
                    .collect()
            };
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body);
            frame.render_widget(Line::from("Esc: przerwij").fg(DIM), hint);
        }
        Modal::Done(text) => {
            let ok = ["Gotowe", "Uruchomiono"]
                .iter()
                .any(|s| text.starts_with(s));
            let color = if ok { GREEN } else { AMBER };
            let Some(inner) = popup(frame, app, 9, "lpm", Some(color)) else {
                return;
            };
            // znaczek „wyskakuje”: kropka, kółko, ptaszek
            let age = app.tick.saturating_sub(app.modal_at);
            let mark = match (ok, age) {
                (_, 0..=8) => "·",
                (_, 9..=11) => "●",
                (true, _) => "✓",
                (false, _) => "!",
            };
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(Span::raw(mark).fg(color).bold()),
                    Line::from(""),
                    Line::from(text.clone()),
                    Line::from(""),
                    Line::from("Enter: dalej").fg(DIM),
                ])
                .alignment(Alignment::Center)
                .wrap(Wrap { trim: false }),
                inner,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    /// Każda klatka animacji musi się narysować, także w maleńkim terminalu.
    #[test]
    fn every_frame_draws_in_any_size() {
        for (w, h) in [(20, 6), (40, 12), (120, 32)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut app = App::new("steam");
            for frame in 0..90 {
                if frame == 30 || frame == 45 {
                    app.key(crossterm::event::KeyCode::Enter.into());
                }
                terminal.draw(|f| draw(f, &app)).unwrap();
                app.advance();
            }
            assert!(matches!(app.modal, Modal::Done(_)));
        }
    }
}
