//! Instalowanie w samym systemie (`rpm-ostree --apply-live`). `sudo` pyta o hasło w terminalu,
//! więc na ten czas interfejs się chowa.

use std::process::Command;

pub fn available() -> bool {
    Command::new("rpm-ostree").arg("--version").output().is_ok_and(|out| out.status.success())
}

/// CrystalOS aktualizuje się przez `bootc upgrade`, który odmawia pracy po doinstalowaniu pakietów.
pub fn updates_would_stop() -> bool {
    std::fs::read_to_string("/usr/libexec/crystalos/auto-update").is_ok_and(|script| script.contains("bootc upgrade"))
}

/// Pakiety doinstalowane ręcznie (tylko te da się usunąć), razem z czekającymi na restart.
pub fn layered() -> Vec<String> {
    Command::new("rpm-ostree")
        .args(["status", "--json"])
        .output()
        .map(|out| parse_layered(&out.stdout))
        .unwrap_or_default()
}

fn parse_layered(json: &[u8]) -> Vec<String> {
    let value: serde_json::Value = serde_json::from_slice(json).unwrap_or_default();
    // pierwsza pozycja to ta, która wystartuje następna
    value["deployments"][0]["requested-packages"]
        .as_array()
        .map(|list| list.iter().filter_map(|p| p.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

pub fn uninstall_args(name: &str) -> Result<Vec<String>, String> {
    checked(name)?;
    Ok(["rpm-ostree", "uninstall", name].map(str::to_string).to_vec())
}

/// Nazwa nie może udawać opcji.
fn checked(name: &str) -> Result<(), String> {
    let safe = !name.is_empty()
        && !name.starts_with('-')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c));
    if !safe {
        return Err("podejrzana nazwa pakietu".into());
    }
    Ok(())
}

/// Argumenty `sudo`.
pub fn install_args(name: &str) -> Result<Vec<String>, String> {
    checked(name)?;
    Ok(["rpm-ostree", "install", "--idempotent", "--apply-live", name].map(str::to_string).to_vec())
}

/// Uruchamia `sudo` na zwykłym terminalu (interfejs musi być wtedy zamknięty).
pub fn run_in_terminal(args: &[String]) -> Result<(), String> {
    println!("\n$ sudo {}\n", args.join(" "));
    let status = Command::new("sudo").args(args).status().map_err(|e| format!("sudo: {e}"))?;
    let result = if status.success() { Ok(()) } else { Err(format!("rpm-ostree zakończył się błędem ({status})")) };
    println!("\nNaciśnij Enter, aby wrócić do lpm.");
    let _ = std::io::stdin().read_line(&mut String::new());
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layered_from_next_deployment() {
        let json = br#"{"deployments":[{"requested-packages":["htop"]},{"requested-packages":["old"]}]}"#;
        assert_eq!(parse_layered(json), ["htop"]);
        assert!(parse_layered(b"oops").is_empty());
    }

    #[test]
    fn only_plain_names() {
        assert_eq!(install_args("gcc-c++").unwrap().last().unwrap(), "gcc-c++");
        assert!(install_args("--uninstall=kernel").is_err());
        assert!(install_args("a b").is_err());
    }
}
