//! Prawdziwe instalowanie flatpaków. Argumenty idą wprost do programu, bez powłoki.

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

/// Ile ostatnich wierszy wyjścia pokazujemy.
const KEEP: usize = 4;

/// Repozytoria Flatpaka: nazwa i to, czy są w instalacji użytkownika.
pub fn remotes() -> Vec<(String, bool)> {
    Command::new("flatpak")
        .args(["remotes", "--columns=name,options"])
        .stdin(Stdio::null())
        .output()
        .map(|out| parse_remotes(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or_default()
}

fn parse_remotes(out: &str) -> Vec<(String, bool)> {
    out.lines()
        .filter_map(|line| {
            let (name, options) = line.split_once('\t')?;
            Some((name.to_string(), options.split(',').any(|o| o == "user")))
        })
        .collect()
}

/// Identyfikator nie może udawać opcji ani zawierać niczego poza zwykłymi znakami.
fn safe(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

/// Argumenty `flatpak`. Instalacja użytkownika, jeśli ma to repozytorium, inaczej systemowa.
pub fn flatpak_args(
    remotes: &[(String, bool)],
    remote: &str,
    id: &str,
) -> Result<Vec<String>, String> {
    if !safe(remote) || !safe(id) {
        return Err("podejrzana nazwa pakietu lub repozytorium".into());
    }
    let user = remotes.iter().any(|(n, user)| n == remote && *user);
    if !user && !remotes.iter().any(|(n, _)| n == remote) {
        return Err(format!("nie ma repozytorium Flatpaka „{remote}”"));
    }
    let scope = if user { "--user" } else { "--system" };
    Ok(["install", scope, "--noninteractive", remote, id]
        .map(str::to_string)
        .to_vec())
}

/// Zainstalowane programy: identyfikator i to, czy są w instalacji użytkownika.
pub fn installed() -> Vec<(String, bool)> {
    Command::new("flatpak")
        .args(["list", "--app", "--columns=application,installation"])
        .stdin(Stdio::null())
        .output()
        .map(|out| parse_installed(&String::from_utf8_lossy(&out.stdout)))
        .unwrap_or_default()
}

fn parse_installed(out: &str) -> Vec<(String, bool)> {
    out.lines()
        .filter_map(|line| {
            line.split_once('\t')
                .map(|(id, place)| (id.to_string(), place == "user"))
        })
        .collect()
}

pub fn uninstall_args(installed: &[(String, bool)], id: &str) -> Result<Vec<String>, String> {
    if !safe(id) {
        return Err("podejrzana nazwa pakietu".into());
    }
    let Some((_, user)) = installed.iter().find(|(i, _)| i == id) else {
        return Err(format!("{id} nie jest zainstalowany"));
    };
    let scope = if *user { "--user" } else { "--system" };
    Ok(["uninstall", scope, "--noninteractive", id]
        .map(str::to_string)
        .to_vec())
}

/// Działający program i to, co dotąd wypisał.
pub struct Running {
    child: Child,
    /// Wiersz i to, czy przyszedł ze strumienia błędów.
    rx: Receiver<(bool, String)>,
    last_error: Option<String>,
    pub lines: Vec<String>,
    pub started: Instant,
}

fn forward(source: impl Read + Send + 'static, error: bool, tx: Sender<(bool, String)>) {
    std::thread::spawn(move || {
        for line in BufReader::new(source).lines().map_while(Result::ok) {
            if tx.send((error, line)).is_err() {
                break;
            }
        }
    });
}

impl Running {
    pub fn start(program: &str, args: &[String]) -> Result<Self, String> {
        let mut child = Command::new(program)
            .args(args)
            // nic nie może czekać na odpowiedź z klawiatury, bo przejął ją interfejs
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{program}: {e}"))?;
        let (tx, rx) = channel();
        if let Some(out) = child.stdout.take() {
            forward(out, false, tx.clone());
        }
        if let Some(err) = child.stderr.take() {
            forward(err, true, tx);
        }
        Ok(Running {
            child,
            rx,
            last_error: None,
            lines: Vec::new(),
            started: Instant::now(),
        })
    }

    fn collect(&mut self, (error, line): (bool, String)) {
        // znaki sterujące rozsypałyby ekran
        let clean: String = line.chars().filter(|c| !c.is_control()).collect();
        if !clean.trim().is_empty() {
            if error {
                self.last_error = Some(clean.clone());
            }
            self.lines.push(clean);
            if self.lines.len() > KEEP {
                self.lines.remove(0);
            }
        }
    }

    /// `None`: jeszcze działa. `Err`: ostatni wypisany wiersz.
    pub fn poll(&mut self) -> Option<Result<(), String>> {
        while let Ok(line) = self.rx.try_recv() {
            self.collect(line);
        }
        let status = match self.child.try_wait() {
            Ok(None) => return None,
            Ok(Some(status)) => status,
            Err(e) => return Some(Err(e.to_string())),
        };
        // po zakończeniu czytniki mogą jeszcze mieć ostatnie wiersze
        while let Ok(line) = self.rx.recv_timeout(std::time::Duration::from_millis(100)) {
            self.collect(line);
        }
        Some(if status.success() {
            Ok(())
        } else {
            Err(self
                .last_error
                .clone()
                .or_else(|| self.lines.last().cloned())
                .unwrap_or_else(|| status.to_string()))
        })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // przerwanie albo wyjście z programu nie zostawia instalacji w tle
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finish(mut running: Running) -> Result<(), String> {
        loop {
            if let Some(result) = running.poll() {
                return result;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn sh(script: &str) -> Running {
        Running::start("sh", &["-c".into(), script.into()]).unwrap()
    }

    #[test]
    fn user_remote_wins_then_system() {
        let remotes = parse_remotes("flathub\tsystem\nflathub\tuser\nbeta\tsystem\n");
        assert_eq!(
            flatpak_args(&remotes, "flathub", "org.a.B").unwrap()[1],
            "--user"
        );
        assert_eq!(
            flatpak_args(&remotes, "beta", "org.a.B").unwrap()[1],
            "--system"
        );
        assert!(flatpak_args(&remotes, "nope", "org.a.B").is_err());
        assert!(flatpak_args(&remotes, "flathub", "--reinstall").is_err());
    }

    #[test]
    fn removes_from_where_it_is() {
        let apps = parse_installed("org.a.B\tsystem\norg.c.D\tuser\n");
        assert_eq!(uninstall_args(&apps, "org.a.B").unwrap()[1], "--system");
        assert_eq!(uninstall_args(&apps, "org.c.D").unwrap()[1], "--user");
        assert!(uninstall_args(&apps, "org.x.Y").is_err());
    }

    #[test]
    fn reports_success_and_last_error_line() {
        assert_eq!(finish(sh("echo ok")), Ok(()));
        assert_eq!(
            finish(sh("echo start; echo błąd >&2; exit 3")),
            Err("błąd".to_string())
        );
    }
}
