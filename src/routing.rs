//! Inteligentny dobór miejsca instalacji (system / user-space / kontener distrobox).
//! Zawiera listę 30+ najpopularniejszych pakietów deweloperskich, CLI i jądrowych.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Już w bazowym obrazie CrystalOS.
    Base,
    /// Szybka instalacja w katalogu domowym (`~/.local/bin`, `rustup`, `uv`, `pnpm`).
    UserSpace,
    /// Kontener `distrobox` (`lpm-rpm` dla Fedory/GTK lub `lpm-deb` dla Ubuntu/Debiana).
    Container,
    /// Warstwa systemowa `rpm-ostree` (tylko sterowniki jądra i usługi systemowe).
    SystemKernel,
}

impl Place {
    pub fn label(self) -> &'static str {
        match self {
            Place::Base => "System (wbudowane)",
            Place::UserSpace => "User-space (~/.local / rustup / uv)",
            Place::Container => "Kontener distrobox (lpm-rpm / lpm-deb)",
            Place::SystemKernel => "Warstwa systemowa (rpm-ostree)",
        }
    }
}

pub struct Rule {
    pub name: &'static str,
    pub place: Place,
    pub method: &'static str,
    pub why: &'static str,
}

/// 35 najpopularniejszych pakietów z jasną regułą, gdzie powinny trafić na CrystalOS.
pub const CATALOG: &[Rule] = &[
    // --- Wbudowane w CrystalOS (5) ---
    Rule { name: "git", place: Place::Base, method: "wbudowane (/usr/bin/git)", why: "Rdzeń pracy z kodem — jest w obrazie" },
    Rule { name: "curl", place: Place::Base, method: "wbudowane (/usr/bin/curl)", why: "Podstawowe narzędzie sieciowe" },
    Rule { name: "podman", place: Place::Base, method: "wbudowane (/usr/bin/podman)", why: "Silnik kontenerów bez demona roota" },
    Rule { name: "distrobox", place: Place::Base, method: "wbudowane (/usr/bin/distrobox)", why: "Kontenery aplikacji i środowisk dev" },
    Rule { name: "flatpak", place: Place::Base, method: "wbudowane (/usr/bin/flatpak)", why: "Bezpieczne aplikacje GUI (LStore)" },

    // --- User-space / szybkie natywne binarki (22) ---
    Rule { name: "gh", place: Place::UserSpace, method: "natywna binarka -> ~/.local/bin/gh", why: "26 ms startu zamiast narzutu distrobox/keyring" },
    Rule { name: "github-cli", place: Place::UserSpace, method: "natywna binarka -> ~/.local/bin/gh", why: "To samo co gh — statyczna binarka Go" },
    Rule { name: "cargo", place: Place::UserSpace, method: "rustup (~/.cargo)", why: "Bez przebudowy rpm-ostree, zawsze świeży Rust" },
    Rule { name: "rust", place: Place::UserSpace, method: "rustup (~/.cargo)", why: "Zarządzanie toolchainami w /home" },
    Rule { name: "python", place: Place::UserSpace, method: "uv python install", why: "Wiele wersji Pythona bez ruszania systemu" },
    Rule { name: "uv", place: Place::UserSpace, method: "statyczna binarka -> ~/.local/bin/uv", why: "Błyskawiczny menedżer Pythona i venv" },
    Rule { name: "node", place: Place::UserSpace, method: "fnm / nvm / volta", why: "Wersje Node per projekt w /home" },
    Rule { name: "pnpm", place: Place::UserSpace, method: "standalone -> ~/.local/bin/pnpm", why: "Szybki menedżer pakietów JS" },
    Rule { name: "bun", place: Place::UserSpace, method: "statyczna binarka -> ~/.bun/bin", why: "Szybki runtime JS/TS w user-space" },
    Rule { name: "deno", place: Place::UserSpace, method: "statyczna binarka -> ~/.deno/bin", why: "Jedna binarka, zero zależności" },
    Rule { name: "go", place: Place::UserSpace, method: "tarball -> ~/.local/go", why: "Prosty toolchain w /home" },
    Rule { name: "ripgrep", place: Place::UserSpace, method: "statyczna binarka -> ~/.local/bin/rg", why: "Wołane non stop — bez narzutu kontenera" },
    Rule { name: "fd", place: Place::UserSpace, method: "statyczna binarka -> ~/.local/bin/fd", why: "Szybkie wyszukiwanie plików" },
    Rule { name: "fzf", place: Place::UserSpace, method: "statyczna binarka -> ~/.local/bin/fzf", why: "Interaktywny filtr terminala" },
    Rule { name: "bat", place: Place::UserSpace, method: "statyczna binarka -> ~/.local/bin/bat", why: "Podgląd plików z kolorowaniem" },
    Rule { name: "eza", place: Place::UserSpace, method: "statyczna binarka -> ~/.local/bin/eza", why: "Nowoczesny zamiennik ls" },
    Rule { name: "zoxide", place: Place::UserSpace, method: "statyczna binarka -> ~/.local/bin/zoxide", why: "Szybkie przełączanie katalogów" },
    Rule { name: "jq", place: Place::UserSpace, method: "statyczna binarka -> ~/.local/bin/jq", why: "Lekkie przetwarzanie JSON" },
    Rule { name: "lazygit", place: Place::UserSpace, method: "statyczna binarka -> ~/.local/bin/lazygit", why: "TUI do gita — natychmiastowy start" },
    Rule { name: "starship", place: Place::UserSpace, method: "statyczna binarka -> ~/.local/bin/starship", why: "Prompt powłoki bez opóźnień" },
    Rule { name: "just", place: Place::UserSpace, method: "statyczna binarka -> ~/.local/bin/just", why: "Uruchamiacz zadań projektu" },
    Rule { name: "zellij", place: Place::UserSpace, method: "statyczna binarka -> ~/.local/bin/zellij", why: "Multiplekser terminala" },
    Rule { name: "btop", place: Place::UserSpace, method: "statyczna binarka -> ~/.local/bin/btop", why: "Monitor zasobów" },
    Rule { name: "neovim", place: Place::UserSpace, method: "AppImage / tarball -> ~/.local", why: "Edytor zawsze w najnowszej wersji" },

    // --- Środowisko deweloperskie w kontenerze (4) ---
    Rule { name: "gcc", place: Place::Container, method: "distrobox enter lpm-rpm -> dnf install gcc", why: "Kompilator i nagłówki nie zaśmiecają /usr" },
    Rule { name: "clang", place: Place::Container, method: "distrobox enter lpm-rpm -> dnf install clang", why: "Narzędzia budowania w kontenerze" },
    Rule { name: "cmake", place: Place::Container, method: "distrobox enter lpm-rpm -> dnf install cmake", why: "System budowania C/C++" },
    Rule { name: "gtk4-devel", place: Place::Container, method: "distrobox enter lpm-rpm -> dnf install gtk4-devel", why: "Ta sama wersja GTK4 co na CrystalOS" },

    // --- Jądro / sterowniki na hoście (5) ---
    Rule { name: "v4l2loopback", place: Place::SystemKernel, method: "rpm-ostree install v4l2loopback", why: "Moduł jądra (wirtualna kamera)" },
    Rule { name: "akmod-nvidia", place: Place::SystemKernel, method: "rpm-ostree (obraz -nvidia)", why: "Sterownik GPU jądra" },
    Rule { name: "dkms", place: Place::SystemKernel, method: "rpm-ostree install dkms", why: "Kompilacja modułów jądra" },
    Rule { name: "wireguard-tools", place: Place::SystemKernel, method: "rpm-ostree install wireguard-tools", why: "Konfiguracja interfejsów VPN w jądrze" },
    Rule { name: "libvirt", place: Place::SystemKernel, method: "rpm-ostree install libvirt", why: "Demon wirtualizacji i uprawnienia systemowe" },
];

/// Zwraca rekomendowaną regułę dla nazwy pakietu (również wzorce `*-devel`, `*-dev`, `kmod-*`, `akmod-*`).
pub fn recommend(name: &str) -> Option<&'static Rule> {
    let lower = name.trim().to_ascii_lowercase();
    if let Some(rule) = CATALOG.iter().find(|r| r.name == lower) {
        return Some(rule);
    }
    if lower.ends_with("-devel") || lower.ends_with("-dev") {
        static DEV: Rule = Rule {
            name: "*-devel / *-dev",
            place: Place::Container,
            method: "distrobox enter lpm-rpm (Fedora) albo lpm-deb (Debian/Ubuntu)",
            why: "Biblioteki nagłówkowe trzymaj w kontenerze, żeby nie blokowały aktualizacji systemu",
        };
        return Some(&DEV);
    }
    if lower.starts_with("kmod-") || lower.starts_with("akmod-") || lower.starts_with("kernel-") {
        static KMOD: Rule = Rule {
            name: "kmod-* / akmod-* / kernel-*",
            place: Place::SystemKernel,
            method: "rpm-ostree install <pakiet>",
            why: "Moduł jądra musi być w warstwie systemowej hosta",
        };
        return Some(&KMOD);
    }
    None
}

/// Drukuje czytelną tabelę 30+ najpopularniejszych pakietów i ich docelowych miejsc.
pub fn print_table() {
    println!("Rekomendowane miejsca instalacji pakietów na CrystalOS ({} pozycji):\n", CATALOG.len());
    println!("{:<16} {:<36} {}", "PAKIET", "GDZIE / METODA", "DLACZEGO");
    println!("{}", "-".repeat(100));
    for r in CATALOG {
        println!("{:<16} {:<36} {}", r.name, r.method, r.why);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_has_at_least_30_items_and_matches_patterns() {
        assert!(CATALOG.len() >= 30);
        assert_eq!(recommend("gh").unwrap().place, Place::UserSpace);
        assert_eq!(recommend("cargo").unwrap().place, Place::UserSpace);
        assert_eq!(recommend("v4l2loopback").unwrap().place, Place::SystemKernel);
        assert_eq!(recommend("libfoo-devel").unwrap().place, Place::Container);
        assert_eq!(recommend("akmod-wl").unwrap().place, Place::SystemKernel);
    }
}
