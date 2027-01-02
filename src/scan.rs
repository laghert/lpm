//! Wszystko, co już jest zainstalowane, obojętne kto to zrobił. Czytane od nowa przy każdym
//! użyciu, więc nie ma czego synchronizować.

use crate::backend::{Env, output};
use crate::demo::Source;
use crate::{appimage, history, registry, stale, system};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq)]
pub struct Installed {
    /// Nazwa dla człowieka.
    pub name: String,
    pub source: Source,
    pub id: String,
    pub version: String,
    /// Zainstalowany celowo, a nie jako zależność.
    pub explicit: bool,
    /// Zainstalowany przez lpm.
    pub ours: bool,
}

impl Installed {
    /// Inne nazwy, pod którymi ktoś może go szukać.
    fn aliases(&self) -> Vec<String> {
        let id = self.id.to_lowercase();
        let mut all = vec![id.clone(), self.name.to_lowercase()];
        all.push(self.name.to_lowercase().replace(' ', "-"));
        if self.source == Source::AppImage {
            all.push(appimage::short_name(&self.id));
        } else if self.source == Source::Flatpak {
            all.extend(id.rsplit('.').next().map(str::to_string));
        } else {
            // telegram-desktop → telegram, discord-bin → discord
            for suffix in ["-desktop", "-bin", "-git"] {
                all.extend(id.strip_suffix(suffix).map(str::to_string));
            }
        }
        all
    }
}

fn item(source: Source, id: &str, name: &str, version: &str, explicit: bool) -> Installed {
    Installed {
        name: name.to_string(),
        source,
        id: id.to_string(),
        version: version.to_string(),
        explicit,
        ours: false,
    }
}

fn flatpaks(out: &str) -> Vec<Installed> {
    out.lines()
        .filter_map(|line| {
            let mut c = line.split('\t');
            let (id, name, version) = (c.next()?, c.next()?, c.next().unwrap_or(""));
            Some(item(Source::Flatpak, id, name, version, true))
        })
        .collect()
}

/// `pacman -Q`: nazwa i wersja. `foreign` to pakiety spoza repozytoriów, czyli głównie z AUR.
fn pacman(all: &str, explicit: &str, foreign: &str) -> Vec<Installed> {
    let names = |text: &str| -> HashSet<String> { text.lines().map(str::to_string).collect() };
    let (explicit, foreign) = (names(explicit), names(foreign));
    all.lines()
        .filter_map(|line| {
            let (id, version) = line.split_once(' ')?;
            let source = if foreign.contains(id) {
                Source::Aur
            } else {
                Source::Arch
            };
            Some(item(source, id, id, version, explicit.contains(id)))
        })
        .collect()
}

pub fn scan(env: &Env) -> Vec<Installed> {
    // każdy menedżer pytamy w osobnym wątku: razem trwa to tyle, co najwolniejszy
    let ask = |wanted: bool, program: &'static str, args: &'static [&'static str]| {
        wanted.then(|| std::thread::spawn(move || output(program, args).unwrap_or_default()))
    };
    let answer = |job: Option<std::thread::JoinHandle<String>>| {
        job.and_then(|j| j.join().ok()).unwrap_or_default()
    };
    let flatpak = ask(
        true,
        "flatpak",
        &["list", "--app", "--columns=application,name,version"],
    );
    let layered = env.ostree.then(|| std::thread::spawn(system::layered));
    let snap = ask(env.snap, "snap", &["list"]);
    let all = ask(env.arch, "pacman", &["-Q"]);
    let explicit = ask(env.arch, "pacman", &["-Qeq"]);
    let foreign = ask(env.arch, "pacman", &["-Qmq"]);

    let mut found = flatpaks(&answer(flatpak));
    found.extend(
        layered
            .and_then(|j| j.join().ok())
            .unwrap_or_default()
            .iter()
            .map(|p| item(Source::Ostree, p, p, "", true)),
    );
    found.extend(answer(snap).lines().skip(1).filter_map(|line| {
        let mut c = line.split_whitespace();
        let (name, version) = (c.next()?, c.next()?);
        Some(item(Source::Snap, name, name, version, true))
    }));
    found.extend(pacman(&answer(all), &answer(explicit), &answer(foreign)));
    found.extend(
        appimage::installed()
            .iter()
            .map(|id| item(Source::AppImage, id, id, "", true)),
    );
    // to, co lpm sam zainstalował; kontenerów nie skanujemy, więc te wpisy bierzemy z pamięci,
    // ale pomijamy te, o których już teraz wiadomo, że są nieaktualne (bez budzenia kontenerów)
    let reg = registry::load_default().unwrap_or_default();
    let gone = stale::find(&reg.apps, false);
    for entry in history::load().into_iter().rev() {
        if gone
            .iter()
            .any(|g| g.package == entry.id && family(g.source) == family(entry.source))
        {
            continue;
        }
        let same = |i: &Installed| i.id == entry.id && family(i.source) == family(entry.source);
        match found.iter_mut().find(|i| same(i)) {
            Some(i) => {
                if i.source == Source::AppImage {
                    i.name = entry.name.clone();
                }
                i.ours = true;
                i.explicit = true;
            }
            None if matches!(entry.source, Source::Deb | Source::Rpm)
                || (matches!(entry.source, Source::Arch | Source::Aur) && !env.arch) =>
            {
                let mut i = item(entry.source, &entry.id, &entry.name, "", true);
                i.ours = true;
                found.push(i);
            }
            None => {}
        }
    }
    found.sort_by_key(|i| (i.source, i.name.to_lowercase()));
    found
}

/// Czy o ten program chodzi, gdy ktoś wpisze `wanted`.
pub fn answers_to(source: Source, id: &str, name: &str, wanted: &str) -> bool {
    let wanted = wanted.to_lowercase();
    item(source, id, name, "", true).aliases().contains(&wanted)
}

/// Pacman i AUR to ta sama baza pakietów.
pub fn family(source: Source) -> Source {
    if source == Source::Aur {
        Source::Arch
    } else {
        source
    }
}

/// Dokładnie ta nazwa (albo jej zwykła odmiana). Zainstalowane przez lpm idą pierwsze.
pub fn matching<'a>(all: &'a [Installed], name: &str) -> Vec<&'a Installed> {
    let wanted = name.to_lowercase();
    let exact: Vec<&Installed> = all
        .iter()
        .filter(|i| i.id.to_lowercase() == wanted)
        .collect();
    let mut found = if exact.is_empty() {
        all.iter()
            .filter(|i| i.aliases().contains(&wanted))
            .collect()
    } else {
        exact
    };
    found.sort_by_key(|i| (!i.ours, !i.explicit));
    found
}

/// Fragment nazwy wśród programów zainstalowanych celowo; tylko do uruchamiania.
pub fn loose<'a>(all: &'a [Installed], name: &str) -> Vec<&'a Installed> {
    let wanted = name.to_lowercase();
    if wanted.len() < 3 {
        return Vec::new();
    }
    all.iter()
        .filter(|i| i.explicit && i.aliases().iter().any(|a| a.contains(&wanted)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Installed> {
        let mut all = flatpaks("org.telegram.desktop\tTelegram\t6.0\n");
        all.extend(pacman(
            "telegram-desktop 6.1\nvisual-studio-code-bin 1\nlibfoo 2\n",
            "telegram-desktop\nvisual-studio-code-bin\n",
            "visual-studio-code-bin\n",
        ));
        all
    }

    #[test]
    fn finds_by_human_names() {
        let all = sample();
        let ids = |name| {
            matching(&all, name)
                .iter()
                .map(|i| i.id.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids("telegram"),
            ["org.telegram.desktop", "telegram-desktop"]
        );
        assert_eq!(ids("org.telegram.desktop"), ["org.telegram.desktop"]);
        assert_eq!(ids("visual-studio-code"), ["visual-studio-code-bin"]);
        assert!(ids("tele").is_empty());
        assert_eq!(loose(&all, "studio").len(), 1);
        assert!(loose(&all, "libfoo").is_empty());
    }

    #[test]
    fn knows_dependencies_and_aur() {
        let all = sample();
        let libfoo = all.iter().find(|i| i.id == "libfoo").unwrap();
        assert!(!libfoo.explicit);
        assert_eq!(
            all.iter()
                .find(|i| i.id == "visual-studio-code-bin")
                .unwrap()
                .source,
            Source::Aur
        );
    }
}
