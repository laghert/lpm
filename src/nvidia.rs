//! Kontrola zgodności wersji sterownika NVIDIA między hostem a kontenerem Distrobox.

use std::path::Path;
use std::process::{Command, Stdio};

pub const PROC_VERSION: &str = "/proc/driver/nvidia/version";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Host nie korzysta ze sterownika NVIDIA.
    NoHostDriver,
    /// Wersje są zgodne.
    Match(String),
    /// W kontenerze nie działa `nvidia-smi`.
    MissingInContainer { host: String },
    /// Rozjazd wersji sterownika.
    Mismatch { host: String, container: String },
}

/// Wyciąga wersję typu `570.124.04` z zawartości `/proc/driver/nvidia/version`.
pub fn parse_host_version(proc_text: &str) -> Option<String> {
    for line in proc_text.lines() {
        if !line.contains("NVRM version:") {
            continue;
        }
        for tok in line.split_whitespace() {
            let parts: Vec<&str> = tok.split('.').collect();
            if parts.len() >= 2
                && parts
                    .iter()
                    .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
            {
                return Some(tok.to_string());
            }
        }
    }
    None
}

pub fn host_version() -> Option<String> {
    let text = std::fs::read_to_string(PROC_VERSION).ok()?;
    parse_host_version(&text)
}

pub fn container_version(container: &str) -> Option<String> {
    let out = Command::new("distrobox")
        .args([
            "enter",
            "--no-tty",
            container,
            "--",
            "nvidia-smi",
            "--query-gpu=driver_version",
            "--format=csv,noheader",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let ver = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .trim()
        .to_string();
    (!ver.is_empty()).then_some(ver)
}

pub fn compare(host: Option<&str>, container: Option<&str>) -> Status {
    let Some(host) = host else {
        return Status::NoHostDriver;
    };
    let Some(container) = container else {
        return Status::MissingInContainer {
            host: host.to_string(),
        };
    };
    if host == container {
        Status::Match(host.to_string())
    } else {
        Status::Mismatch {
            host: host.to_string(),
            container: container.to_string(),
        }
    }
}

pub fn check_container(container: &str) -> Status {
    let host = host_version();
    if host.is_none() {
        return Status::NoHostDriver;
    }
    let cont = container_version(container);
    compare(host.as_deref(), cont.as_deref())
}

pub fn warning_message(container: &str, status: &Status) -> Option<String> {
    match status {
        Status::NoHostDriver | Status::Match(_) => None,
        Status::MissingInContainer { host } => Some(format!(
            "W kontenerze „{container}” nie działa nvidia-smi (host: {host}). Odśwież CDI: sudo systemctl restart crystalos-nvidia-cdi.service."
        )),
        Status::Mismatch { host, container: cv } => Some(format!(
            "Rozjazd sterownika NVIDIA: host={host}, kontener „{container}”={cv}. Napraw: sudo systemctl restart crystalos-nvidia-cdi.service && distrobox create --yes --replace --nvidia --name {container}"
        )),
    }
}

pub fn has_nvidia_device() -> bool {
    Path::new("/dev/nvidia0").exists() || Path::new("/dev/nvidiactl").exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_version_and_detects_mismatch() {
        let sample = "NVRM version: NVIDIA UNIX x86_64 Kernel Module  570.124.04  Tue Mar  4 00:00:00 UTC 2026\n";
        assert_eq!(parse_host_version(sample).as_deref(), Some("570.124.04"));
        assert_eq!(compare(None, None), Status::NoHostDriver);
        assert_eq!(
            compare(Some("570.124.04"), Some("570.124.04")),
            Status::Match("570.124.04".into())
        );
        let mismatch = compare(Some("570.124.04"), Some("565.77"));
        assert!(warning_message("lpm-deb", &mismatch).unwrap().contains("Rozjazd"));
    }
}
