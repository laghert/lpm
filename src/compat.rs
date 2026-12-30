//! Lokalne reguły kompatybilności pakietów w kontenerach Distrobox (bez zewnętrznego serwera).

use serde_json::Value;
use std::path::Path;

pub const DEFAULT_PATH: &str = "/usr/share/crystalos/distrobox-compat.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompatRule {
    pub package: String,
    pub severity: String,
    pub kind: String,
    pub flags: Vec<String>,
    pub suggestion: Option<String>,
    pub message: String,
}

const EMBEDDED_RULES: &str = r#"{
  "schema_version": 1,
  "rules": [
    {
      "package": "discord",
      "severity": "info",
      "kind": "prefer_flatpak",
      "suggestion": "com.discordapp.Discord",
      "message": "Discord lepiej działa jako Flatpak — własny sandbox Chromium/Electron."
    },
    {
      "package": "google-chrome",
      "severity": "warn",
      "kind": "prefer_flatpak",
      "flags": ["--no-sandbox"],
      "suggestion": "com.google.Chrome",
      "message": "Chromium/Electron w kontenerze może wymagać --no-sandbox. Bezpieczniejszy jest Flatpak."
    },
    {
      "package": "chromium",
      "severity": "warn",
      "kind": "prefer_flatpak",
      "flags": ["--no-sandbox"],
      "suggestion": "org.chromium.Chromium",
      "message": "Chromium w kontenerze często wymaga --no-sandbox. Lepiej zainstalować wersję Flatpak."
    },
    {
      "package": "solaar",
      "severity": "warn",
      "kind": "udev_required",
      "message": "Ten pakiet wymaga reguł udev dla HID/USB. Uruchom: /usr/libexec/crystalos/udev-sync scan <kontener>."
    },
    {
      "package": "openrgb",
      "severity": "warn",
      "kind": "udev_required",
      "message": "OpenRGB wymaga reguł udev dla USB/HID. Zweryfikuj je narzędziem crystalos/udev-sync."
    },
    {
      "package": "v4l2loopback",
      "severity": "warn",
      "kind": "host_kernel",
      "message": "Moduł jądra nie zadziała w kontenerze Distrobox — wymaga warstwy systemowej hosta (rpm-ostree)."
    }
  ]
}"#;

pub fn load_from(path: &Path) -> Vec<CompatRule> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|_| EMBEDDED_RULES.to_string());
    parse(&text)
}

pub fn load_default() -> Vec<CompatRule> {
    load_from(Path::new(DEFAULT_PATH))
}

pub fn parse(json: &str) -> Vec<CompatRule> {
    let Ok(val) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let Some(rules) = val.get("rules").and_then(Value::as_array) else {
        return Vec::new();
    };
    rules
        .iter()
        .filter_map(|item| {
            let package = item.get("package")?.as_str()?.to_string();
            let message = item.get("message")?.as_str()?.to_string();
            let severity = item
                .get("severity")
                .and_then(Value::as_str)
                .unwrap_or("info")
                .to_string();
            let kind = item
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("note")
                .to_string();
            let suggestion = item
                .get("suggestion")
                .and_then(Value::as_str)
                .map(str::to_string);
            let flags = item
                .get("flags")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            Some(CompatRule {
                package,
                severity,
                kind,
                flags,
                suggestion,
                message,
            })
        })
        .collect()
}

/// Dopasowuje pakiet po nazwie (z uwzględnieniem wariantów `-bin` / `-git`).
pub fn find<'a>(rules: &'a [CompatRule], package: &str) -> Option<&'a CompatRule> {
    let lower = package.trim().to_ascii_lowercase();
    let base = lower
        .strip_suffix("-bin")
        .or_else(|| lower.strip_suffix("-git"))
        .unwrap_or(&lower);
    rules.iter().find(|r| {
        let rp = r.package.to_ascii_lowercase();
        rp == lower || rp == base
    })
}

pub fn check(package: &str) -> Option<CompatRule> {
    find(&load_default(), package).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_embedded_and_matches_suffixes() {
        let rules = parse(EMBEDDED_RULES);
        assert!(rules.len() >= 5);
        assert_eq!(find(&rules, "chromium").unwrap().kind, "prefer_flatpak");
        assert_eq!(find(&rules, "solaar-bin").unwrap().kind, "udev_required");
        assert!(find(&rules, "nieistniejacy-pakiet").is_none());
    }
}
