//! Stan systemu atomowego (`rpm-ostree`).

use std::process::Command;

pub fn available() -> bool {
    Command::new("rpm-ostree")
        .arg("--version")
        .output()
        .is_ok_and(|out| out.status.success())
}

/// CrystalOS z aktualizatorem na `bootc upgrade` przestaje się aktualizować po doinstalowaniu pakietów.
pub fn updates_would_stop() -> bool {
    std::fs::read_to_string("/usr/libexec/crystalos/auto-update")
        .is_ok_and(|script| script.contains("bootc upgrade"))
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
}
