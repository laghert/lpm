//! Rysowanie interfejsu.

use crate::app::{App, Modal, Status, View};
use crate::demo::Source;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Gauge, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

const BG: Color = Color::Rgb(20, 18, 30);
const FG: Color = Color::Rgb(232, 228, 245);
const DIM: Color = Color::Rgb(128, 120, 156);
const LINE: Color = Color::Rgb(70, 60, 110);
const VIOLET: Color = Color::Rgb(166, 74, 203);
const PINK: Color = Color::Rgb(255, 143, 208);
const SELECT: Color = Color::Rgb(52, 40, 88);
const GREEN: Color = Color::Rgb(120, 220, 150);
const AMBER: Color = Color::Rgb(245, 196, 81);

fn source_color(source: Source) -> Color {
    match source {
        Source::Ostree => Color::Rgb(90, 170, 255),
        Source::Flatpak => Color::Rgb(80, 215, 200),
        Source::Deb => Color::Rgb(240, 100, 130),
        Source::Rpm => Color::Rgb(150, 140, 255),
        Source::Arch => Color::Rgb(100, 200, 240),
        Source::Aur => AMBER,
        Source::Windows => Color::Rgb(190, 195, 210),
    }
}

fn badge(source: Source, active: bool) -> Span<'static> {
    let color = source_color(source);
    let span = Span::raw(format!(" {} ", source.label()));
    if active {
        span.fg(BG).bg(color).bold()
    } else {
        span.fg(color)
    }
}

/// Tekst z przejściem od fioletu do różu.
fn gradient(text: &str) -> Vec<Span<'static>> {
    let n = text.chars().count().saturating_sub(1).max(1) as f32;
    text.chars()
        .enumerate()
        .map(|(i, c)| {
            let t = i as f32 / n;
            let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t) as u8;
            Span::raw(c.to_string()).fg(Color::Rgb(mix(130, 255), mix(90, 143), mix(230, 208))).bold()
        })
        .collect()
}

fn panel(title: &str) -> Block<'_> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(LINE))
        .title(Span::raw(format!(" {title} ")).fg(PINK).bold())
}

pub fn draw(frame: &mut Frame, app: &App) {
    let area = frame.area();
    frame.render_widget(Block::new().style(Style::new().bg(BG).fg(FG)), area);
    let [header, search, body, footer] =
        Layout::vertical([Constraint::Length(2), Constraint::Length(3), Constraint::Min(8), Constraint::Length(1)])
            .areas(area);

    draw_header(frame, app, header);
    draw_search(frame, app, search);

    let [left, right] = Layout::horizontal([Constraint::Percentage(52), Constraint::Percentage(48)]).areas(body);
    draw_list(frame, app, left);
    draw_details(frame, app, right);
    draw_footer(frame, app, footer);
    draw_modal(frame, app);
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect) {
    let mut spans = vec![Span::raw("  ◆ ").fg(PINK)];
    spans.extend(gradient("lpm"));
    spans.push(Span::raw("  laghert package manager   ").fg(DIM));
    let updates = app.packages.iter().filter(|p| p.update.is_some()).count();
    let tabs = [
        (View::Search, "Szukaj".to_string()),
        (View::Installed, "Zainstalowane".to_string()),
        (View::Updates, if updates > 0 { format!("Aktualizacje ({updates})") } else { "Aktualizacje".into() }),
    ];
    for (view, label) in tabs.into_iter().filter(|(view, _)| app.live.is_none() || *view == View::Search) {
        let span = Span::raw(format!(" {label} "));
        spans.push(if view == app.view { span.fg(BG).bg(PINK).bold() } else { span.fg(DIM) });
        spans.push(" ".into());
    }
    frame.render_widget(Line::from(spans), area);
    let second = Rect { y: area.y + 1, height: 1, ..area };
    let Some(live) = &app.live else {
        frame.render_widget(Paragraph::new(Span::raw("TRYB DEMO  ").fg(AMBER).bold()).alignment(Alignment::Right), second);
        return;
    };
    let mut status = vec![Span::raw("  ")];
    for (backend, state) in live.status {
        let (text, color) = match state {
            Status::Idle => ("·".to_string(), DIM),
            Status::Searching => (["⠋", "⠙", "⠹", "⠸", "⠼", "⠴"][(app.tick / 3) as usize % 6].to_string(), PINK),
            Status::Found(n) => (n.to_string(), GREEN),
            Status::Failed => ("błąd".to_string(), AMBER),
        };
        status.push(Span::raw(format!("{} ", backend.label())).fg(DIM));
        status.push(Span::raw(format!("{text}   ")).fg(color));
    }
    if crate::index::DOWNLOADING.load(std::sync::atomic::Ordering::Relaxed) {
        status.push(Span::raw("pobieram listę pakietów Fedory i RPM Fusion (ok. 22 MB)…   ").fg(PINK));
    }
    status.extend(live.errors.iter().map(|e| Span::raw(format!("{e}   ")).fg(AMBER)));
    frame.render_widget(Line::from(status), second);
}

fn draw_search(frame: &mut Frame, app: &App, area: Rect) {
    let cursor = if app.tick % 30 < 15 { "▏" } else { " " };
    let mut spans = vec![Span::raw(" ❯ ").fg(PINK).bold(), Span::raw(app.query.clone()), Span::raw(cursor).fg(PINK)];
    if app.query.is_empty() {
        spans.push(Span::raw("wpisz nazwę programu…").fg(DIM));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)).block(panel("szukaj we wszystkich źródłach")), area);
}

fn draw_list(frame: &mut Frame, app: &App, area: Rect) {
    let title = format!("wyniki: {}", app.results.len());
    if app.results.is_empty() {
        let text = match app.view {
            View::Search if app.live.is_some() && app.query.trim().chars().count() < 2 => "Wpisz co najmniej 2 znaki.",
            View::Search => "Nic nie znaleziono.",
            View::Installed => "Nic tu jeszcze nie ma.",
            View::Updates => "Wszystko aktualne ✓",
        };
        frame.render_widget(Paragraph::new(text).fg(DIM).alignment(Alignment::Center).block(panel(&title)), area);
        return;
    }
    let items: Vec<ListItem> = app
        .results
        .iter()
        .map(|&i| {
            let p = &app.packages[i];
            let mark = match (p.installed, p.update) {
                (_, Some(_)) => Span::raw("↑ ").fg(AMBER),
                (Some(_), _) => Span::raw("✓ ").fg(GREEN),
                _ => Span::raw("  "),
            };
            let mut spans = vec![mark, Span::raw(format!("{:<28.28} ", p.name)).bold()];
            spans.extend(p.variants.iter().map(|v| badge(v.source, false)));
            ListItem::new(Line::from(spans))
        })
        .collect();
    let list = List::new(items)
        .block(panel(&title))
        .highlight_symbol(Span::raw("▌").fg(PINK))
        .highlight_style(Style::new().bg(SELECT).add_modifier(Modifier::BOLD));
    let mut state = ListState::default().with_selected(Some(app.selected));
    frame.render_stateful_widget(list, area, &mut state);
}

fn draw_details(frame: &mut Frame, app: &App, area: Rect) {
    let block = panel("szczegóły");
    let Some(p) = app.current() else {
        frame.render_widget(block, area);
        return;
    };
    let v = &p.variants[app.source];
    let mut lines = vec![Line::from(""), Line::from(gradient(&p.name)), Line::from(p.summary.clone()).fg(DIM), Line::from("")];
    let mut sources = Vec::new();
    for (i, variant) in p.variants.iter().enumerate() {
        sources.push(badge(variant.source, i == app.source));
        sources.push(" ".into());
    }
    lines.push(Line::from(sources));
    lines.push(Line::from(v.source.description()).fg(source_color(v.source)));
    lines.push(Line::from(""));
    let size = if v.size_mb == 0 { "—".to_string() } else if v.size_mb >= 1000 { format!("{:.1} GB", v.size_mb as f32 / 1000.0) } else { format!("{} MB", v.size_mb) };
    for (key, value) in [("pakiet", v.id.to_string()), ("wersja", v.version.to_string()), ("rozmiar", size)] {
        lines.push(Line::from(vec![Span::raw(format!("{key:<9}")).fg(DIM), Span::raw(value)]));
    }
    if p.installed == Some(v.source) {
        let status = match p.update {
            Some(new) => Span::raw(format!("↑ dostępna {new}")).fg(AMBER),
            None => Span::raw("✓ zainstalowany").fg(GREEN),
        };
        lines.push(Line::from(vec![Span::raw("stan     ").fg(DIM), status]));
    }
    lines.push(Line::from(""));
    lines.push(Line::from("polecenie").fg(DIM));
    let commands = if p.installed == Some(v.source) && p.update.is_none() {
        v.source.remove_commands(&v.id)
    } else {
        v.source.install_commands(v)
    };
    lines.extend(commands.into_iter().map(|c| Line::from(format!("$ {c}")).fg(VIOLET)));
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(block), area);
}

fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    let mut spans = vec![Span::raw(" ")];
    for (key, label) in [
        ("↑↓", "wybór"),
        ("←→", "źródło"),
        ("Enter", "instaluj"),
        ("Del", "usuń"),
        ("Ctrl+U", "aktualizuj"),
        ("Tab", "widok"),
        ("Esc", "wyjdź"),
    ] {
        // przy prawdziwych wynikach nie ma czego instalować ani usuwać
        let label = match (app.live.is_some(), key) {
            (true, "Ctrl+U" | "Tab") => continue,
            (true, "Enter") => "instaluj (rpm, flatpak)",
            (true, "Del") => "usuń",
            _ => label,
        };
        spans.push(Span::raw(key).fg(PINK).bold());
        spans.push(Span::raw(format!(" {label}   ")).fg(DIM));
    }
    frame.render_widget(Line::from(spans), area);
}

fn center(area: Rect, width: u16, height: u16) -> Rect {
    let [row] = Layout::vertical([Constraint::Length(height)]).flex(Flex::Center).areas(area);
    let [cell] = Layout::horizontal([Constraint::Length(width)]).flex(Flex::Center).areas(row);
    cell
}

fn draw_modal(frame: &mut Frame, app: &App) {
    let width = frame.area().width.saturating_sub(8).min(84);
    let popup = |frame: &mut Frame, height: u16, title: &str| -> Rect {
        let area = center(frame.area(), width, height.min(frame.area().height));
        frame.render_widget(Clear, area);
        let block = panel(title).border_style(Style::new().fg(PINK)).style(Style::new().bg(BG).fg(FG));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        inner
    };
    match &app.modal {
        Modal::None => {}
        Modal::Confirm(job) => {
            let mut lines = vec![Line::from(job.title.clone()).bold(), Line::from("")];
            lines.extend(job.commands.iter().map(|c| Line::from(format!("$ {c}")).fg(VIOLET)));
            if job.changes.iter().any(|c| c.source == Source::Aur) {
                lines.push(Line::from(""));
                lines.push(Line::from("⚠ AUR: sprawdź PKGBUILD przed instalacją.").fg(AMBER));
                lines.push(Line::from("  source=(\"https://…/przyklad.tar.gz\")  sha256sums=(…)").fg(DIM));
            }
            if job.changes.iter().any(|c| c.source == Source::Windows) {
                lines.push(Line::from(""));
                lines.push(Line::from("⚠ Potrzebny instalator .exe. W demo udajemy, że leży w Pobranych.").fg(AMBER));
            }
            if let Some(warning) = job.warning {
                lines.push(Line::from(""));
                lines.push(Line::from(format!("⚠ {warning}")).fg(AMBER));
            }
            lines.push(Line::from(""));
            let hint = if job.real.is_some() || job.system.is_some() {
                "Enter: wykonaj naprawdę    Esc: anuluj"
            } else if app.live.is_some() {
                "Tego lpm jeszcze nie wykonuje, to tylko podgląd.    Esc: zamknij"
            } else {
                "Enter: wykonaj    Esc: anuluj"
            };
            lines.push(Line::from(hint).fg(DIM));
            // długie polecenia się zawijają, stąd zapas
            let height = (lines.len() + job.commands.len() + 3) as u16;
            let inner = popup(frame, height, "potwierdź");
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
        }
        Modal::Running(job) => {
            let inner = popup(frame, 8, "pracuję (symulacja)");
            let [title, bar, command] =
                Layout::vertical([Constraint::Length(2), Constraint::Length(1), Constraint::Min(1)]).areas(inner);
            const SPIN: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];
            let spin = SPIN[(app.tick / 3) as usize % SPIN.len()];
            frame.render_widget(Line::from(vec![Span::raw(format!("{spin} ")).fg(PINK), job.title.clone().bold()]), title);
            frame.render_widget(
                Gauge::default().percent(job.progress).gauge_style(Style::new().fg(VIOLET).bg(SELECT)),
                bar,
            );
            let step = (job.progress as usize * job.commands.len() / 101).min(job.commands.len() - 1);
            frame.render_widget(
                Paragraph::new(format!("\n$ {}", job.commands[step])).fg(DIM).wrap(Wrap { trim: false }),
                command,
            );
        }
        // interfejs zaraz się schowa i odda terminal
        Modal::Terminal(_) => {}
        Modal::Installing(job, running) => {
            let inner = popup(frame, 11, "pracuję");
            const SPIN: [&str; 8] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"];
            let spin = SPIN[(app.tick / 3) as usize % SPIN.len()];
            let secs = running.started.elapsed().as_secs();
            let mut lines = vec![
                Line::from(vec![Span::raw(format!("{spin} ")).fg(PINK), job.title.clone().bold()]),
                Line::from(format!("trwa {}:{:02}, duże programy pobierają się długo", secs / 60, secs % 60)).fg(DIM),
                Line::from(""),
            ];
            lines.extend(running.lines.iter().map(|l| Line::from(l.clone()).fg(VIOLET)));
            let [body, hint] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
            frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body);
            frame.render_widget(Line::from("Esc: przerwij").fg(DIM), hint);
        }
        Modal::Done(text) => {
            let inner = popup(frame, 6, "lpm");
            frame.render_widget(
                Paragraph::new(vec![Line::from(text.clone()), Line::from(""), Line::from("Enter: dalej").fg(DIM)])
                    .wrap(Wrap { trim: false }),
                inner,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn draws_in_small_and_large_terminal() {
        for (w, h) in [(40, 12), (120, 32)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            let mut app = App::new("steam");
            terminal.draw(|f| draw(f, &app)).unwrap();
            app.key(crossterm::event::KeyCode::Enter.into());
            terminal.draw(|f| draw(f, &app)).unwrap();
        }
    }
}
