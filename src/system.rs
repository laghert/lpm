//! Stan systemu atomowego (`rpm-ostree`) i aktualizacja CrystalOS.

use std::path::Path;
use std::process::Command;

pub const SYSTEM_ACTION: &str = "/usr/libexec/crystalos/system-action";
/// Kod wyjścia `system-action upgrade`, gdy zepsuta wersja systemu została pominięta.
pub const EXIT_SKIPPED_BROKEN: i32 = 3;

pub fn available() -> bool {
    Command::new("rpm-ostree")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
}

/// Czy ten system to CrystalOS z narzędziem `system-action`.
pub fn is_crystalos() -> bool {
    Path::new(SYSTEM_ACTION).is_file()
}

/// Polecenie aktualizacji systemu: na CrystalOS zawsze przez `pkexec system-action upgrade`.
pub fn upgrade_step_for(crystalos: bool, gui: bool) -> Vec<String> {
    if crystalos {
        vec!["pkexec", SYSTEM_ACTION, "upgrade"]
            .into_iter()
            .map(String::from)
            .collect()
    } else if gui {
        vec!["pkexec", "rpm-ostree", "upgrade"]
            .into_iter()
            .map(String::from)
            .collect()
    } else {
        vec!["sudo", "rpm-ostree", "upgrade"]
            .into_iter()
            .map(String::from)
            .collect()
    }
}

pub fn upgrade_step(gui: bool) -> Vec<String> {
    upgrade_step_for(is_crystalos(), gui)
}

/// Wynik aktualizacji systemu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpgradeOutcome {
    Ok,
    SkippedBroken,
    Failed(Option<i32>),
}

pub fn interpret_upgrade_exit(code: Option<i32>) -> UpgradeOutcome {
    match code {
        Some(0) => UpgradeOutcome::Ok,
        Some(EXIT_SKIPPED_BROKEN) => UpgradeOutcome::SkippedBroken,
        other => UpgradeOutcome::Failed(other),
    }
}

/// Starszy CrystalOS (sam `bootc upgrade`) przestaje się aktualizować po doinstalowaniu pakietów.
pub fn updates_would_stop() -> bool {
    std::fs::read_to_string("/usr/libexec/crystalos/auto-update")
        .is_ok_and(|script| stops_updates(&script))
}

/// Nowszy aktualizator ma osobną drogę (`layered`) dla doinstalowanych pakietów.
fn stops_updates(script: &str) -> bool {
    script.contains("bootc upgrade") && !script.contains("layered")
}

/// Co powiedzieć przed doinstalowaniem pakietu do systemu.
pub fn layering_warning() -> &'static str {
    if updates_would_stop() {
        "Po tej instalacji automatyczne aktualizacje CrystalOS przestaną działać."
    } else {
        "Pakiet systemowy zostaje przy aktualizacjach, ale może je kiedyś zablokować. Jeśli się da, wybierz Flatpaka."
    }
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
        .map(|list| {
            list.iter()
                .filter_map(|p| p.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layered_from_next_deployment() {
        let json =
            br#"{"deployments":[{"requested-packages":["htop"]},{"requested-packages":["old"]}]}"#;
        assert_eq!(parse_layered(json), ["htop"]);
        assert!(parse_layered(b"oops").is_empty());
    }

    #[test]
    fn crystalos_uses_system_action_and_code_3_means_skipped() {
        assert_eq!(
            upgrade_step_for(true, false),
            vec!["pkexec", SYSTEM_ACTION, "upgrade"]
        );
        assert_eq!(
            upgrade_step_for(true, true),
            vec!["pkexec", SYSTEM_ACTION, "upgrade"]
        );
        assert_eq!(
            upgrade_step_for(false, false),
            vec!["sudo", "rpm-ostree", "upgrade"]
        );
        assert_eq!(
            upgrade_step_for(false, true),
            vec!["pkexec", "rpm-ostree", "upgrade"]
        );
        assert_eq!(interpret_upgrade_exit(Some(0)), UpgradeOutcome::Ok);
        assert_eq!(
            interpret_upgrade_exit(Some(3)),
            UpgradeOutcome::SkippedBroken
        );
        assert_eq!(interpret_upgrade_exit(Some(1)), UpgradeOutcome::Failed(Some(1)));
    }
}
