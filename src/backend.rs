//! Co i jak uruchomić dla danego źródła na tym komputerze. Argumenty idą wprost do programów,
//! bez powłoki.

use crate::demo::{Source, Variant};
use crate::{install, system};
use std::path::Path;
use std::process::{Command, Stdio};

/// Jedno polecenie: program i jego argumenty.
pub type Step = Vec<String>;

fn step(words: &[&str]) -> Step {
    words.iter().map(|w| w.to_string()).collect()
}

/// Nazwa pakietu nie może udawać opcji ani zawierać niczego poza zwykłymi znakami.
pub fn safe(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
}

fn checked(name: &str) -> Result<(), String> {
    safe(name)
        .then_some(())
        .ok_or_else(|| "podejrzana nazwa pakietu".to_string())
}

pub fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn has(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|d| d.join(program).is_file()))
}

/// Co jest dostępne; sprawdzane raz przy starcie.
#[derive(Default, Clone)]
pub struct Env {
    pub ostree: bool,
    /// Arch albo pochodna: pacman działa na samym systemie.
    pub arch: bool,
    pub distrobox: bool,
    pub snap: bool,
    /// `paru` albo `yay` na systemie.
    pub aur_helper: Option<&'static str>,
}

impl Env {
    pub fn detect() -> Self {
        let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let arch = has("pacman")
            && os
                .lines()
                .any(|l| (l.starts_with("ID=") || l.starts_with("ID_LIKE=")) && l.contains("arch"));
        Env {
            ostree: system::available(),
            arch,
            distrobox: has("distrobox"),
            snap: has("snap") && Path::new("/run/snapd.socket").exists(),
            aur_helper: ["paru", "yay"].into_iter().find(|h| has(h)),
        }
    }

    /// `Err` z wyjaśnieniem, gdy ze źródła nie da się tu instalować.
    pub fn usable(&self, source: Source) -> Result<(), &'static str> {
        let (ok, why) = match source {
            Source::Ostree => (
                self.ostree,
                "do systemu (rpm) instaluję tylko na CrystalOS i Fedorze Atomic",
            ),
            Source::Flatpak => (true, ""),
            Source::Snap => (
                self.snap,
                "brak snapd: zainstaluj go i włącz usługę snapd.socket",
            ),
            Source::Arch => (
                self.arch || self.distrobox,
                "potrzebny distrobox (albo system na Archu)",
            ),
            Source::Aur => (
                (self.arch && self.aur_helper.is_some()) || self.distrobox,
                "do AUR potrzebny jest distrobox (albo system na Archu z paru albo yay)",
            ),
            Source::Deb | Source::Rpm => (self.distrobox, "potrzebny distrobox i podman"),
            Source::AppImage => (true, ""),
            Source::Windows => (false, "programów dla Windows lpm jeszcze nie instaluje"),
        };
        ok.then_some(()).ok_or(why)
    }
}

/// Kontener dla źródła: wybiera istniejący `amethyst-*` albo starszy `lpm-*`, w przeciwnym razie domyślny `lpm-deb`/`lpm-rpm`/`lpm-arch`.
pub fn container(source: Source) -> Option<(String, &'static str)> {
    let kind = match source {
        Source::Deb => crate::pkgfile::FileKind::Deb,
        Source::Rpm => crate::pkgfile::FileKind::Rpm,
        Source::Arch | Source::Aur => crate::pkgfile::FileKind::Arch,
        _ => return None,
    };
    crate::pkgfile::resolve_container(kind, exists)
}

/// Kontener, w którym ten program naprawdę siedzi (z rejestru); bez wpisu ten dla nowych.
fn container_of(source: Source, id: &str) -> Option<String> {
    let (default, _) = container(source)?;
    let recorded = crate::registry::load_default().ok().and_then(|reg| {
        reg.apps
            .into_iter()
            .find(|r| {
                r.package == id && crate::scan::family(r.source) == crate::scan::family(source)
            })
            .and_then(|r| r.container)
    });
    Some(recorded.unwrap_or(default))
}

fn in_container(name: &str, words: &[&str]) -> Step {
    let mut step = step(&["distrobox", "enter", name, "--"]);
    step.extend(words.iter().map(|w| w.to_string()));
    step
}

fn exists(name: &str) -> bool {
    Command::new("podman")
        .args(["container", "exists", name])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Kroki instalacji. Flatpaka obsługuje osobno `install::flatpak_args` (zdalne repozytorium).
pub fn install(env: &Env, variant: &Variant) -> Result<Vec<Step>, String> {
    let (source, id) = (variant.source, variant.id.as_str());
    env.usable(source)?;
    checked(id)?;
    Ok(match source {
        Source::Ostree => vec![step(&[
            "sudo",
            "rpm-ostree",
            "install",
            "--idempotent",
            "--apply-live",
            id,
        ])],
        Source::Flatpak => {
            let mut args = install::flatpak_args(&install::remotes(), &variant.remote, id)?;
            args.insert(0, "flatpak".into());
            vec![args]
        }
        // część snapów wymaga pełnego dostępu do systemu i bez tej flagi się nie zainstaluje
        Source::Snap if variant.classic => {
            vec![step(&["sudo", "snap", "install", "--classic", id])]
        }
        Source::Snap => vec![step(&["sudo", "snap", "install", id])],
        Source::Arch if env.arch => vec![step(&["sudo", "pacman", "-S", "--needed", id])],
        Source::Aur if env.arch && env.aur_helper.is_some() => {
            vec![step(&[env.aur_helper.ok_or("brak paru i yay")?, "-S", id])]
        }
        Source::Deb | Source::Rpm | Source::Arch | Source::Aur => {
            let (name, image) = container(source).ok_or("brak kontenera")?;
            let mut steps = Vec::new();
            if !exists(&name) {
                let mut create = step(&["distrobox", "create", "--yes", "--no-entry"]);
                if crate::nvidia::has_nvidia_device() {
                    create.push("--nvidia".into());
                }
                create.extend(step(&["--name", &name, "--image", image]));
                steps.push(create);
            }
            match source {
                Source::Deb => {
                    steps.push(in_container(&name, &["sudo", "apt-get", "update"]));
                    steps.push(in_container(&name, &["sudo", "apt-get", "install", id]));
                }
                Source::Rpm => steps.push(in_container(&name, &["sudo", "dnf", "install", id])),
                Source::Aur => {
                    let script = crate::pkgfile::install_script(crate::pkgfile::FileKind::Aur);
                    steps.push(in_container(&name, &["sh", "-c", &script, "sh", id]));
                }
                // częściowa aktualizacja psuje Archa, więc zawsze razem z -yu
                _ => steps.push(in_container(
                    &name,
                    &["sudo", "pacman", "-Syu", "--needed", id],
                )),
            }
            steps
        }
        Source::AppImage => {
            return Err("AppImage instaluje się z pliku: lpm install plik.AppImage".into());
        }
        Source::Windows => return Err("programów dla Windows lpm jeszcze nie instaluje".into()),
    })
}

pub fn remove(env: &Env, source: Source, id: &str) -> Result<Vec<Step>, String> {
    env.usable(source)?;
    checked(id)?;
    Ok(vec![match source {
        Source::Ostree => step(&["sudo", "rpm-ostree", "uninstall", id]),
        Source::Flatpak => {
            let mut args = install::uninstall_args(&install::installed(), id)?;
            args.insert(0, "flatpak".into());
            args
        }
        Source::Snap => step(&["sudo", "snap", "remove", id]),
        Source::Arch | Source::Aur if env.arch => step(&["sudo", "pacman", "-Rs", id]),
        Source::Deb => {
            let name = container_of(Source::Deb, id).unwrap_or_else(|| "lpm-deb".into());
            in_container(&name, &["sudo", "apt-get", "remove", id])
        }
        Source::Rpm => {
            let name = container_of(Source::Rpm, id).unwrap_or_else(|| "lpm-rpm".into());
            in_container(&name, &["sudo", "dnf", "remove", id])
        }
        Source::Arch | Source::Aur => {
            let name = container_of(Source::Arch, id).unwrap_or_else(|| "lpm-arch".into());
            in_container(&name, &["sudo", "pacman", "-Rs", id])
        }
        Source::AppImage => return Err("AppImage usuwa lpm remove".into()),
        Source::Windows => return Err("tego lpm nie usuwa".into()),
    }])
}

/// Lista plików zainstalowanego pakietu.
fn files(env: &Env, source: Source, id: &str) -> String {
    let listing = match source {
        Source::Ostree => output("rpm", &["-ql", id]),
        Source::Arch | Source::Aur if env.arch => output("pacman", &["-Qlq", id]),
        Source::Arch | Source::Aur => {
            let name = container_of(Source::Arch, id).unwrap_or_else(|| "lpm-arch".into());
            output(
                "distrobox",
                &["enter", &name, "--", "pacman", "-Qlq", id],
            )
        }
        Source::Deb => {
            let name = container_of(Source::Deb, id).unwrap_or_else(|| "lpm-deb".into());
            output("distrobox", &["enter", &name, "--", "dpkg", "-L", id])
        }
        Source::Rpm => {
            let name = container_of(Source::Rpm, id).unwrap_or_else(|| "lpm-rpm".into());
            output("distrobox", &["enter", &name, "--", "rpm", "-ql", id])
        }
        _ => None,
    };
    listing.unwrap_or_default()
}

/// Pliki pakietu w `/usr/bin`, żeby wiedzieć, co uruchomić.
fn binaries(listing: &str) -> Vec<String> {
    listing
        .lines()
        .filter_map(|l| {
            l.strip_prefix("/usr/bin/")
                .or_else(|| l.strip_prefix("/usr/games/"))
        })
        .filter(|name| safe(name))
        .map(str::to_string)
        .collect()
}

/// Wiersz `Exec=` z pliku `.desktop` bez znaczników typu `%U`.
fn exec_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let (mut word, mut quoted) = (String::new(), false);
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            ' ' if !quoted => words.push(std::mem::take(&mut word)),
            c => word.push(c),
        }
    }
    words.push(word);
    words.retain(|w| !w.is_empty() && !(w.len() == 2 && w.starts_with('%')));
    words
}

/// Polecenie i to, czy potrzebuje terminala; `None`, gdy to nie jest widoczny program.
fn desktop_entry(text: &str) -> Option<(Vec<String>, bool)> {
    let main: Vec<&str> = text
        .lines()
        .skip_while(|l| l.trim() != "[Desktop Entry]")
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .collect();
    let value = |key: &str| main.iter().find_map(|l| l.strip_prefix(key));
    if value("NoDisplay=") == Some("true") {
        return None;
    }
    let words = exec_words(value("Exec=")?);
    (!words.is_empty()).then(|| (words, value("Terminal=") == Some("true")))
}

/// Wpis z menu należący do pakietu; najpierw ten, który ma w nazwie jego nazwę.
fn menu_entry(listing: &str, id: &str) -> Option<(Vec<String>, bool)> {
    let mut paths: Vec<&str> = listing
        .lines()
        .filter(|l| l.starts_with("/usr/share/applications/") && l.ends_with(".desktop"))
        .collect();
    let short = id.trim_end_matches("-bin").trim_end_matches("-git");
    paths.sort_by_key(|p| (!p.to_lowercase().contains(short), p.len()));
    paths
        .iter()
        .find_map(|p| desktop_entry(&std::fs::read_to_string(p).ok()?))
}

/// Który z plików to „ten program”.
pub fn pick_binary(id: &str, found: &[String]) -> Result<String, String> {
    if found.iter().any(|b| b == id) {
        return Ok(id.to_string());
    }
    match found {
        [] => Err(format!("{id} nie ma programu do uruchomienia")),
        [only] => Ok(only.clone()),
        many => Err(format!(
            "{id} ma kilka programów, uruchom jeden z nich: {}",
            many.join(", ")
        )),
    }
}

/// Polecenie uruchamiające zainstalowany program i to, czy potrzebuje terminala.
pub fn run(env: &Env, source: Source, id: &str, extra: &[String]) -> Result<(Step, bool), String> {
    checked(id)?;
    let (mut command, terminal) = match source {
        Source::Flatpak => (step(&["flatpak", "run", id]), false),
        Source::Snap => (step(&["snap", "run", id]), false),
        Source::AppImage => {
            let file = crate::appimage::Paths::current()?.file(id);
            (vec![file.display().to_string()], false)
        }
        _ => {
            let listing = files(env, source, id);
            // to, co uruchamia menu, jest pewniejsze niż zgadywanie po plikach
            let found = match menu_entry(&listing, id) {
                Some(entry) => entry,
                None => (vec![pick_binary(id, &binaries(&listing))?], true),
            };
            let (words, terminal) = found;
            let container_name = match source {
                Source::Deb | Source::Rpm => container_of(source, id),
                Source::Arch | Source::Aur if !env.arch => container_of(source, id),
                _ => None,
            };
            match container_name {
                Some(name) => {
                    let words: Vec<&str> = words.iter().map(String::as_str).collect();
                    (in_container(&name, &words), true)
                }
                None => (words, terminal),
            }
        }
    };
    command.extend_from_slice(extra);
    Ok((command, terminal))
}

/// Czy pakiet nadal jest zainstalowany (ktoś mógł go usunąć poza lpm). `None`: nie da się sprawdzić.
pub fn still_installed(env: &Env, source: Source, id: &str) -> Option<bool> {
    match source {
        Source::Flatpak => Some(install::installed().iter().any(|(i, _)| i == id)),
        Source::Ostree if env.ostree => Some(system::layered().iter().any(|p| p == id)),
        Source::Arch | Source::Aur if env.arch => Some(output("pacman", &["-Qq", id]).is_some()),
        Source::Snap if env.snap => Some(output("snap", &["list", id]).is_some()),
        _ => None,
    }
}

/// Uruchamia jedno polecenie i zwraca jego kod wyjścia (bez przerywania przy niezerowym kodzie).
pub fn execute_status(step: &Step, label: &str) -> Result<Option<i32>, String> {
    Ok(crate::term::run(label, step, false)?.code)
}

/// Uruchamia kroki po kolei; `label` to nazwa całej czynności.
pub fn execute(steps: &[Step], label: &str) -> Result<(), String> {
    for step in steps {
        let label = crate::term::label_for(step, label);
        if let Some(error) = crate::term::run(&label, step, false)?.error {
            return Err(error);
        }
    }
    Ok(())
}

/// Co jeszcze zniknie razem z pakietem. Tylko odczyt, na niby.
pub fn also_removed(env: &Env, source: Source, id: &str, inside: Option<&str>) -> Vec<String> {
    let inside = inside.map(str::to_string).or_else(|| match source {
        Source::Deb | Source::Rpm => container_of(source, id),
        Source::Arch | Source::Aur if !env.arch => container_of(source, id),
        _ => None,
    });
    let query: Vec<&str> = match source {
        Source::Arch | Source::Aur => vec!["pacman", "-Rs", "--print", "--print-format", "%n", id],
        Source::Deb => vec!["apt-get", "-s", "remove", id],
        Source::Rpm => vec!["sudo", "dnf", "remove", "--assumeno", id],
        _ => return Vec::new(),
    };
    let out = match inside {
        Some(name) => {
            let mut args = vec!["enter", name.as_str(), "--"];
            args.extend(&query);
            Command::new("distrobox").args(args).output()
        }
        None => Command::new(query[0]).args(&query[1..]).output(),
    };
    let Ok(out) = out else { return Vec::new() };
    parse_removed(source, &String::from_utf8_lossy(&out.stdout))
        .into_iter()
        .filter(|name| name != id)
        .collect()
}

fn parse_removed(source: Source, out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            match source {
                Source::Deb => (words.next()? == "Remv").then(|| words.next())?,
                Source::Rpm => {
                    let name = words.next()?;
                    matches!(words.next()?, "x86_64" | "noarch" | "i686" | "aarch64")
                        .then_some(name)
                }
                _ => {
                    let name = words.next()?;
                    words.next().is_none().then_some(name)
                }
            }
            .map(str::to_string)
        })
        .collect()
}

/// Ile trzeba pobrać: liczba składników i bajty. Na razie tylko pacman tego komputera.
pub fn download_size(env: &Env, source: Source, id: &str) -> Option<(usize, u64)> {
    if source != Source::Arch || !env.arch {
        return None;
    }
    let out = output("pacman", &["-S", "--needed", "--print", "--print-format", "%s", id])?;
    let sizes: Vec<u64> = out.lines().filter_map(|l| l.trim().parse().ok()).collect();
    (!sizes.is_empty()).then(|| (sizes.len(), sizes.iter().sum()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_what_a_removal_would_take() {
        use super::parse_removed;
        use crate::demo::Source;
        assert_eq!(parse_removed(Source::Deb, "Reading...\nRemv vlc [3.0]\n"), ["vlc"]);
        assert_eq!(parse_removed(Source::Arch, "krita\nmlt\n"), ["krita", "mlt"]);
        assert_eq!(
            parse_removed(Source::Rpm, "Removing:\n vlc x86_64 1:3.0 fedora 1 M\n"),
            ["vlc"]
        );
    }

    use super::*;

    fn arch_host() -> Env {
        Env {
            arch: true,
            aur_helper: Some("paru"),
            ..Env::default()
        }
    }

    fn line(steps: &[Step]) -> String {
        steps
            .iter()
            .map(|s| s.join(" "))
            .collect::<Vec<_>>()
            .join(" ; ")
    }

    #[test]
    fn native_pacman_and_aur_on_arch() {
        let v = |source| Variant::new(source, "htop", "1", 0);
        assert_eq!(
            line(&install(&arch_host(), &v(Source::Arch)).unwrap()),
            "sudo pacman -S --needed htop"
        );
        assert_eq!(
            line(&install(&arch_host(), &v(Source::Aur)).unwrap()),
            "paru -S htop"
        );
        assert_eq!(
            line(&remove(&arch_host(), Source::Arch, "htop").unwrap()),
            "sudo pacman -Rs htop"
        );
    }

    #[test]
    fn unavailable_sources_and_bad_names_are_refused() {
        let env = arch_host();
        for source in [Source::Ostree, Source::Snap, Source::Deb, Source::Windows] {
            assert!(install(&env, &Variant::new(source, "htop", "1", 0)).is_err());
        }
        assert!(install(&env, &Variant::new(Source::Arch, "--noconfirm", "1", 0)).is_err());
        assert!(run(&env, Source::Flatpak, "a b", &[]).is_err());
    }

    #[test]
    fn reads_menu_entries() {
        let text = "[Desktop Entry]\nName=X\nExec=\"/opt/My App/x\" --new %U\n[Desktop Action a]\nExec=other\n";
        assert_eq!(
            desktop_entry(text).unwrap(),
            (
                vec!["/opt/My App/x".to_string(), "--new".to_string()],
                false
            )
        );
        assert!(desktop_entry("[Desktop Entry]\nNoDisplay=true\nExec=x\n").is_none());
    }

    #[test]
    fn picks_the_program_to_run() {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(pick_binary("htop", &list(&["x", "htop"])).unwrap(), "htop");
        assert_eq!(pick_binary("neovim", &list(&["nvim"])).unwrap(), "nvim");
        assert!(pick_binary("tools", &list(&["a", "b"])).is_err());
        assert!(pick_binary("lib", &[]).is_err());
    }
}
