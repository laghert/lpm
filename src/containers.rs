//! Równoległe pobieranie aktualizacji kontenerów Distrobox i instalacja z `ionice -c3`.

use crate::backend::Step;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manager {
    Dnf,
    Apt,
    Pacman,
}

impl Manager {
    pub fn detect(container: &str) -> Option<Self> {
        let lower = container.to_ascii_lowercase();
        if lower.contains("rpm") || lower.contains("fedora") {
            return Some(Self::Dnf);
        }
        if lower.contains("deb") || lower.contains("ubuntu") {
            return Some(Self::Apt);
        }
        if lower.contains("arch") || lower.contains("pacman") {
            return Some(Self::Pacman);
        }
        let check = |bin: &str| {
            Command::new("distrobox")
                .args(["enter", "--no-tty", container, "--", "sh", "-c", &format!("command -v {bin} >/dev/null")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        };
        if check("dnf") {
            Some(Self::Dnf)
        } else if check("apt-get") {
            Some(Self::Apt)
        } else if check("pacman") {
            Some(Self::Pacman)
        } else {
            None
        }
    }

    /// Polecenie pobierania metadanych i pakietów (wykonywane równolegle dla wielu kontenerów).
    pub fn download_cmd(self, container: &str) -> Step {
        let inner: &[&str] = match self {
            Self::Dnf => &["sudo", "dnf", "upgrade", "--downloadonly", "-y"],
            Self::Apt => &[
                "sh",
                "-c",
                "sudo apt-get update && sudo apt-get upgrade -d -y",
            ],
            Self::Pacman => &["sudo", "pacman", "-Syuw", "--noconfirm"],
        };
        let mut cmd = vec!["distrobox".to_string(), "enter".into(), "--no-tty".into(), container.into(), "--".into()];
        cmd.extend(inner.iter().map(|s| s.to_string()));
        cmd
    }

    /// Polecenie instalacji z niskim priorytetem I/O (`ionice -c3`), wykonywane sekwencyjnie.
    pub fn install_cmd(self, container: &str, use_ionice: bool) -> Step {
        let inner: &[&str] = match self {
            Self::Dnf => &["sudo", "dnf", "upgrade", "-y"],
            Self::Apt => &["sudo", "apt-get", "upgrade", "-y"],
            Self::Pacman => &["sudo", "pacman", "-Su", "--noconfirm"],
        };
        let mut cmd = Vec::new();
        if use_ionice {
            cmd.extend(["ionice".to_string(), "-c3".into()]);
        }
        cmd.extend(["distrobox".to_string(), "enter".into(), "--no-tty".into(), container.into(), "--".into()]);
        cmd.extend(inner.iter().map(|s| s.to_string()));
        cmd
    }
}

fn has_ionice() -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join("ionice").is_file()))
}

/// Równolegle pobiera metadane i paczki dla istniejących kontenerów (nie przerywa przy jednym błędzie).
pub fn prefetch_parallel(containers: &[String]) -> Vec<(String, Result<(), String>)> {
    let mut handles = Vec::new();
    for cname in containers {
        let cname = cname.clone();
        handles.push(std::thread::spawn(move || {
            let Some(mgr) = Manager::detect(&cname) else {
                return (cname, Ok(()));
            };
            let cmd = mgr.download_cmd(&cname);
            let res = Command::new(&cmd[0])
                .args(&cmd[1..])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .output();
            match res {
                Ok(out) if out.status.success() => (cname, Ok(())),
                Ok(out) => {
                    let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    (cname, Err(if msg.is_empty() { "błąd pobierania".into() } else { msg }))
                }
                Err(e) => (cname, Err(e.to_string())),
            }
        }));
    }
    handles
        .into_iter()
        .filter_map(|h| h.join().ok())
        .collect()
}

/// Buduje kroki instalacji pakietów z `ionice -c3` dla podanych kontenerów.
pub fn install_steps(containers: &[String]) -> Vec<Step> {
    let use_ionice = has_ionice();
    containers
        .iter()
        .filter_map(|cname| {
            Manager::detect(cname).map(|mgr| mgr.install_cmd(cname, use_ionice))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_download_and_ionice_install_commands() {
        let dl = Manager::Dnf.download_cmd("lpm-rpm");
        assert!(dl.contains(&"--downloadonly".to_string()));

        let dl_apt = Manager::Apt.download_cmd("lpm-deb");
        assert!(dl_apt.iter().any(|a| a.contains("upgrade -d -y")));

        let dl_pac = Manager::Pacman.download_cmd("lpm-arch");
        assert!(dl_pac.contains(&"-Syuw".to_string()));

        let inst = Manager::Dnf.install_cmd("lpm-rpm", true);
        assert_eq!(&inst[..2], &["ionice", "-c3"]);
    }
}
