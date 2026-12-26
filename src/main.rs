//! lpm: jeden menedżer pakietów dla systemu, Flatpaka, distroboxa i programów z Windows.
//! Instaluje flatpaki i pakiety systemowe; pozostałe źródła pokazują polecenie. `--demo`: wszystko na niby.

mod app;
mod demo;
mod index;
mod install;
mod search;
mod system;
mod ui;

use crossterm::event::{self, Event, KeyEventKind};
use std::io::IsTerminal;
use std::time::Duration;

const HELP: &str = "lpm

  lpm                 szukaj w rpm, Flatpaku i AUR
  lpm NAZWA           od razu z wyszukiwaniem
  lpm search NAZWA    to samo
  lpm --demo          przykładowe dane i symulowane instalacje

Instaluje i usuwa flatpaki i pakiety systemowe (rpm-ostree), po potwierdzeniu; reszta to podgląd. Zapytanie trafia do AUR. Bez dnf lista pakietów Fedory i RPM Fusion (ok. 22 MB) jest pobierana
do ~/.cache/lpm i odświeżana po tygodniu.";

fn main() -> std::io::Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{HELP}");
        return Ok(());
    }
    let demo = args.iter().any(|a| a == "--demo");
    args.retain(|a| a != "--demo");
    if matches!(args.first().map(String::as_str), Some("search" | "install")) {
        args.remove(0);
    }
    if !std::io::stdout().is_terminal() {
        eprintln!("lpm potrzebuje terminala.");
        std::process::exit(1);
    }

    let query = args.join(" ");
    let mut app = if demo { app::App::new(&query) } else { app::App::live(&query) };
    let mut terminal = ratatui::init();
    let result = (|| -> std::io::Result<()> {
        while !app.quit {
            if let Some(args) = app.terminal_job() {
                ratatui::restore();
                let result = system::run_in_terminal(&args);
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
