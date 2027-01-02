//! lpm: jeden menedżer pakietów dla systemu, Flatpaka, distroboxa i programów z Windows.
//! Pamięta, co zainstalował. `--demo`: przykładowe dane, wszystko na niby.

mod api;
mod app;
mod appimage;
mod appimage_update;
mod backend;
mod cli;
mod compat;
mod containers;
mod demo;
mod flathub;
mod history;
mod index;
mod install;
mod launchers;
mod net;
mod nvidia;
mod pick;
mod pkgfile;
mod registry;
mod routing;
mod scan;
mod search;
mod show;
mod squash;
mod stale;
mod system;
mod term;
mod ubuntu;
mod ui;
mod windows;

use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind};
use std::io::IsTerminal;
use std::time::Duration;

fn mouse(on: bool) {
    let mut out = std::io::stdout();
    let _ = if on {
        crossterm::execute!(out, EnableMouseCapture)
    } else {
        crossterm::execute!(out, DisableMouseCapture)
    };
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fail = |message: String| -> ! {
        eprintln!("lpm: {message}");
        std::process::exit(1);
    };
    if args.first().is_some_and(|a| a == index::BACKGROUND) {
        index::refresh_stale();
        return Ok(());
    }
    let parsed = cli::parse(&args).unwrap_or_else(|e| fail(e));
    term::init(parsed.debug, parsed.json);
    let (query, demo) = if let cli::Cmd::Tui { query, demo } = &parsed.cmd {
        (query.clone(), *demo)
    } else {
        match cli::run(parsed) {
            Ok(code) if code != 0 => std::process::exit(code),
            Ok(_) => return Ok(()),
            Err(e) => fail(e),
        }
    };
    if !std::io::stdout().is_terminal() {
        eprintln!("lpm potrzebuje terminala.");
        std::process::exit(1);
    }

    let mut app = if demo {
        app::App::new(&query)
    } else {
        app::App::live(&query)
    };
    let mut terminal = ratatui::init();
    // po panice terminal nie może dalej zgłaszać ruchów myszy
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        mouse(false);
        hook(info);
    }));
    mouse(true);
    let result = (|| -> std::io::Result<()> {
        while !app.quit {
            if app.handoff || app.launch.is_some() {
                mouse(false);
                ratatui::restore();
                println!();
                let report = |result: &Result<(), String>| {
                    if let Err(e) = result {
                        println!("{e}");
                    }
                };
                let mut results = Vec::new();
                if let Some(command) = app.launch.take() {
                    report(&backend::execute(&[command], "Uruchamiam"));
                } else {
                    let env = app.env();
                    for job in app.take_terminal() {
                        // aktualizacja wszystkiego sama się przedstawia
                        if job.item.is_some() {
                            println!("◆ {}", job.title());
                        }
                        let result = match (&job.run, &env) {
                            (app::Run::Terminal(steps), _) => backend::execute(steps, "Pracuję"),
                            (app::Run::UpdateAll, Some(env)) => cli::update_all(env),
                            _ => Ok(()),
                        };
                        report(&result);
                        results.push((job, result));
                    }
                }
                println!("\nNaciśnij Enter, aby wrócić do lpm.");
                let _ = std::io::stdin().read_line(&mut String::new());
                terminal = ratatui::init();
                mouse(true);
                app.finish_terminal(results);
            }
            terminal.draw(|frame| ui::draw(frame, &app))?;
            // wszystkie czekające zdarzenia naraz, żeby kółko myszy nie zostawało w tyle
            let mut wait = Duration::from_millis(33);
            while event::poll(wait)? {
                wait = Duration::ZERO;
                match event::read()? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => app.key(key),
                    Event::Mouse(event) => app.mouse(event),
                    _ => {}
                }
                if app.quit || app.handoff || app.launch.is_some() {
                    break;
                }
            }
            app.advance();
        }
        Ok(())
    })();
    mouse(false);
    ratatui::restore();
    result
}
