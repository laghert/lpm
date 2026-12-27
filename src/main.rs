//! lpm: jeden menedżer pakietów dla systemu, Flatpaka, distroboxa i programów z Windows.
//! Pamięta, co zainstalował. `--demo`: przykładowe dane, wszystko na niby.

mod api;
mod app;
mod appimage;
mod backend;
mod cli;
mod demo;
mod flathub;
mod history;
mod index;
mod install;
mod net;
mod pick;
mod pkgfile;
mod registry;
mod scan;
mod search;
mod show;
mod system;
mod term;
mod ubuntu;
mod ui;

use crossterm::event::{self, Event, KeyEventKind};
use std::io::IsTerminal;
use std::time::Duration;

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
    let result = (|| -> std::io::Result<()> {
        while !app.quit {
            if let Some(steps) = app.terminal_job() {
                ratatui::restore();
                println!();
                let result = backend::execute(&steps, "Pracuję");
                if let Err(e) = &result {
                    println!("{e}");
                }
                println!("\nNaciśnij Enter, aby wrócić do lpm.");
                let _ = std::io::stdin().read_line(&mut String::new());
                terminal = ratatui::init();
                app.finish_terminal(result);
            }
            terminal.draw(|frame| ui::draw(frame, &app))?;
            if event::poll(Duration::from_millis(33))?
                && let Event::Key(key) = event::read()?
                && key.kind == KeyEventKind::Press
            {
                app.key(key);
            }
            app.advance();
        }
        Ok(())
    })();
    ratatui::restore();
    result
}
