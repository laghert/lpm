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

fn output(program: &str, args: &[&str]) -> Option<String> {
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
                self.arch && self.aur_helper.is_some(),
                "do AUR potrzebny jest system na Archu z paru albo yay",
            ),
            Source::Deb | Source::Rpm => (self.distrobox, "potrzebny distrobox i podman"),
            Source::Windows => (false, "programów dla Windows lpm jeszcze nie instaluje"),
        };
        ok.then_some(()).ok_or(why)
    }
}

/// Kontener dla źródła: nazwa i obraz.
fn container(source: Source) -> Option<(&'static str, &'static str)> {
    match source {
        Source::Deb => Some(("lpm-ubuntu", "docker.io/library/ubuntu:26.04")),
        Source::Rpm => Some(("lpm-fedora", "registry.fedoraproject.org/fedora:45")),
        Source::Arch => Some(("lpm-arch", "docker.io/library/archlinux:latest")),
        _ => None,
    }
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
        Source::Aur => vec![step(&[env.aur_helper.ok_or("brak paru i yay")?, "-S", id])],
        Source::Deb | Source::Rpm | Source::Arch => {
            let (name, image) = container(source).ok_or("brak kontenera")?;
            let mut steps = Vec::new();
            if !exists(name) {
                steps.push(step(&[
                    "distrobox",
                    "create",
                    "--yes",
                    "--name",
                    name,
                    "--image",
                    image,
                ]));
            }
            match source {
                Source::Deb => {
                    steps.push(in_container(name, &["sudo", "apt-get", "update"]));
                    steps.push(in_container(name, &["sudo", "apt-get", "install", id]));
                }
                Source::Rpm => steps.push(in_container(name, &["sudo", "dnf", "install", id])),
                // częściowa aktualizacja psuje Archa, więc zawsze razem z -yu
                _ => steps.push(in_container(
                    name,
                    &["sudo", "pacman", "-Syu", "--needed", id],
                )),
            }
            steps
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
        Source::Arch if env.arch => step(&["sudo", "pacman", "-Rs", id]),
        Source::Aur => step(&["sudo", "pacman", "-Rs", id]),
        Source::Deb => in_container("lpm-ubuntu", &["sudo", "apt-get", "remove", id]),
        Source::Rpm => in_container("lpm-fedora", &["sudo", "dnf", "remove", id]),
        Source::Arch => in_container("lpm-arch", &["sudo", "pacman", "-Rs", id]),
        Source::Windows => return Err("tego lpm nie usuwa".into()),
    }])
}

/// Pliki pakietu w `/usr/bin`, żeby wiedzieć, co uruchomić.
fn binaries(env: &Env, source: Source, id: &str) -> Vec<String> {
    let listing = match source {
        Source::Ostree => output("rpm", &["-ql", id]),
        Source::Arch | Source::Aur if env.arch => output("pacman", &["-Qlq", id]),
        Source::Arch => output(
            "distrobox",
            &["enter", "lpm-arch", "--", "pacman", "-Qlq", id],
        ),
        Source::Deb => output(
            "distrobox",
            &["enter", "lpm-ubuntu", "--", "dpkg", "-L", id],
        ),
        Source::Rpm => output(
            "distrobox",
            &["enter", "lpm-fedora", "--", "rpm", "-ql", id],
        ),
        _ => None,
    };
    listing
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            l.strip_prefix("/usr/bin/")
                .or_else(|| l.strip_prefix("/usr/games/"))
        })
        .filter(|name| safe(name))
        .map(str::to_string)
        .collect()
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

/// Polecenie uruchamiające zainstalowany program.
pub fn run(env: &Env, source: Source, id: &str, extra: &[String]) -> Result<Step, String> {
    checked(id)?;
    let mut command = match source {
        Source::Flatpak => step(&["flatpak", "run", id]),
        Source::Snap => step(&["snap", "run", id]),
        _ => {
            let binary = pick_binary(id, &binaries(env, source, id))?;
            match source {
                Source::Deb => in_container("lpm-ubuntu", &[&binary]),
                Source::Rpm => in_container("lpm-fedora", &[&binary]),
                Source::Arch if !env.arch => in_container("lpm-arch", &[&binary]),
                _ => vec![binary],
            }
        }
    };
    command.extend_from_slice(extra);
    Ok(command)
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

/// Uruchamia kroki po kolei na zwykłym terminalu.
pub fn execute(steps: &[Step]) -> Result<(), String> {
    for step in steps {
        let (program, args) = step.split_first().ok_or("puste polecenie")?;
        println!("\x1b[38;2;166;74;203m$ {}\x1b[0m", step.join(" "));
        let status = Command::new(program)
            .args(args)
            .status()
            .map_err(|e| format!("{program}: {e}"))?;
        if !status.success() {
            return Err(format!("{program} zakończył się błędem ({status})"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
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
    fn picks_the_program_to_run() {
        let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(pick_binary("htop", &list(&["x", "htop"])).unwrap(), "htop");
        assert_eq!(pick_binary("neovim", &list(&["nvim"])).unwrap(), "nvim");
        assert!(pick_binary("tools", &list(&["a", "b"])).is_err());
        assert!(pick_binary("lib", &[]).is_err());
    }
}
