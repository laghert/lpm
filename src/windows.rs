//! Wpisy w menu dla programów Windows zainstalowanych w Bottles.
//!
//! Bottles wyłącza `winemenubuilder` i nie tworzy wpisów na hoście, więc robi to `lpm`:
//! po instalatorze pyta Bottles o listę programów i dopasowuje do niej pliki `.desktop`.

use crate::pkgfile::{BOTTLE, BOTTLES_FLATPAK};
use crate::registry::RegistryPaths;
use std::path::{Path, PathBuf};

const PREFIX: &str = "lpm-windows-";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Nazwa, pod którą Bottles uruchamia program (`run -p`).
    pub name: String,
    pub executable: String,
    /// Katalog programu na hoście.
    pub folder: PathBuf,
}

/// Wpis utworzony przy tym odświeżeniu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    pub desktop: String,
    pub title: String,
}

/// Odpowiedź `bottles-cli --json programs`: przed JSON-em są linie dziennika.
fn parse(output: &str) -> Option<Vec<Program>> {
    let list = output
        .lines()
        .find_map(|l| serde_json::from_str::<Vec<serde_json::Value>>(l.trim()).ok())?;
    Some(
        list.iter()
            .filter(|p| p["removed"].as_bool() != Some(true))
            .filter_map(|p| {
                Some(Program {
                    name: p["name"].as_str()?.to_string(),
                    executable: p["executable"].as_str()?.to_string(),
                    folder: PathBuf::from(p["folder"].as_str()?),
                })
            })
            .collect(),
    )
}

fn programs() -> Option<Vec<Program>> {
    let out = std::process::Command::new("flatpak")
        .args(["run", "--command=bottles-cli", BOTTLES_FLATPAK])
        .args(["--json", "programs", "-b", BOTTLE])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse(&String::from_utf8_lossy(&out.stdout))
}

/// Dopasowuje menu do listy z Bottles. Gdy listy nie da się odczytać, niczego nie rusza.
pub fn refresh(paths: &RegistryPaths) -> Vec<Created> {
    programs()
        .and_then(|list| sync(paths, &list).ok())
        .unwrap_or_default()
}

fn slug(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_alphanumeric() || "._-".contains(c) { c } else { '-' })
        .collect()
}

fn sync(paths: &RegistryPaths, list: &[Program]) -> std::io::Result<Vec<Created>> {
    let menu = paths.applications();
    std::fs::create_dir_all(&menu)?;
    let wanted: Vec<String> = list
        .iter()
        .map(|p| format!("{PREFIX}{}.desktop", slug(&p.name)))
        .collect();
    for entry in std::fs::read_dir(&menu)?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(PREFIX) && name.ends_with(".desktop") && !wanted.contains(&name) {
            std::fs::remove_file(entry.path())?;
        }
    }

    let mut created = Vec::new();
    for (program, file) in list.iter().zip(&wanted) {
        let desktop = menu.join(file);
        if desktop.exists() {
            continue;
        }
        let title = title(program);
        let icon = std::fs::read(program.folder.join(&program.executable))
            .ok()
            .and_then(|exe| icon_from_exe(&exe))
            .and_then(|(ext, data)| {
                let path = paths.icons().join(format!("windows-{}.{ext}", slug(&program.name)));
                std::fs::create_dir_all(paths.icons()).ok()?;
                std::fs::write(&path, data).ok()?;
                Some(path.display().to_string())
            })
            .unwrap_or_else(|| "application-x-executable".into());
        std::fs::write(&desktop, entry(program, &title, &icon))?;
        created.push(Created {
            desktop: desktop.display().to_string(),
            title,
        });
    }
    Ok(created)
}

/// Argument w `Exec=`: cudzysłów i jego znaki specjalne, a potem zasady samego klucza.
fn quote(arg: &str) -> String {
    let mut out = String::from("\"");
    for c in arg.chars() {
        match c {
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn entry(program: &Program, title: &str, icon: &str) -> String {
    let clean = |s: &str| s.chars().filter(|c| !c.is_control()).collect::<String>();
    format!(
        "[Desktop Entry]\nType=Application\nName={}\nExec=flatpak run --command=bottles-cli {BOTTLES_FLATPAK} run -b {BOTTLE} -p {}\nIcon={}\nTerminal=false\nCategories=Utility;\nStartupWMClass={}\n",
        clean(title),
        quote(&program.name),
        clean(icon),
        clean(&program.executable.to_lowercase()),
    )
}

/// Nazwa skrótu (np. „GIMP 3.2.8”) wskazującego na program; bez skrótu nazwa pliku `.exe`.
fn title(program: &Program) -> String {
    let folder = program.folder.display().to_string();
    let Some((root, _)) = folder.split_once("/drive_c/") else {
        return program.name.clone();
    };
    let drive = Path::new(root).join("drive_c");
    let mut links = Vec::new();
    collect_links(&drive.join("ProgramData/Microsoft/Windows/Start Menu"), &mut links);
    for user in std::fs::read_dir(drive.join("users")).into_iter().flatten().flatten() {
        let user = user.path();
        collect_links(&user.join("AppData/Roaming/Microsoft/Windows/Start Menu"), &mut links);
        collect_links(&user.join("Desktop"), &mut links);
    }
    links
        .iter()
        .filter_map(|link| {
            let stem = link.file_stem()?.to_str()?;
            let data = std::fs::read(link).ok()?;
            points_to(&data, &program.executable).then(|| stem.to_string())
        })
        .find(|stem| !stem.to_lowercase().contains("uninstall"))
        .unwrap_or_else(|| program.name.clone())
}

fn collect_links(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    paths.sort();
    for path in paths {
        // bez wchodzenia w dowiązania: Wine dowiązuje katalogi z hosta
        if path.is_dir() && !path.is_symlink() {
            collect_links(&path, out);
        } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
            out.push(path);
        }
    }
}

/// Czy w pliku `.lnk` jest ścieżka kończąca się `\plik.exe` (ANSI albo UTF-16).
fn points_to(link: &[u8], executable: &str) -> bool {
    let needle = format!("\\{executable}");
    let ansi = needle.as_bytes().to_vec();
    let wide: Vec<u8> = needle.encode_utf16().flat_map(u16::to_le_bytes).collect();
    [ansi, wide]
        .iter()
        .any(|n| link.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n)))
}

fn u16_at(d: &[u8], at: usize) -> Option<usize> {
    let b = d.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(b.try_into().ok()?) as usize)
}

fn u32_at(d: &[u8], at: usize) -> Option<usize> {
    let b = d.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(b.try_into().ok()?) as usize)
}

/// Największa ikona z zasobów pliku PE: `png` albo jednoobrazkowe `ico`.
fn icon_from_exe(d: &[u8]) -> Option<(&'static str, Vec<u8>)> {
    let pe = u32_at(d, 0x3c)?;
    if d.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let sections = u16_at(d, pe + 6)?;
    let optional = pe + 24;
    let directories = optional + if u16_at(d, optional)? == 0x20b { 112 } else { 96 };
    let resources_rva = u32_at(d, directories + 16)?;
    let table = optional + u16_at(d, pe + 20)?;
    let offset = |rva: usize| {
        (0..sections).find_map(|i| {
            let s = table + i * 40;
            let start = u32_at(d, s + 12)?;
            let size = u32_at(d, s + 16)?;
            (rva >= start && rva - start < size).then(|| u32_at(d, s + 20).map(|raw| raw + rva - start))?
        })
    };
    let base = offset(resources_rva)?;

    // Drzewo zasobów: typ → nazwa → język. `None` bierze pierwszy wpis.
    let child = |dir: usize, id: Option<usize>| {
        let count = u16_at(d, dir + 12)? + u16_at(d, dir + 14)?;
        (0..count).find_map(|i| {
            let e = dir + 16 + i * 8;
            id.is_none_or(|id| u32_at(d, e) == Some(id))
                .then(|| u32_at(d, e + 4))?
        })
    };
    let resource = |kind: usize, name: Option<usize>| {
        let mut at = child(base, Some(kind))?;
        at = child(base + (at & 0x7fff_ffff), name)?;
        at = child(base + (at & 0x7fff_ffff), None)?;
        let start = offset(u32_at(d, base + at)?)?;
        let size = u32_at(d, base + at + 4)?;
        d.get(start..start.checked_add(size)?)
    };

    let group = resource(14, None)?;
    let best = (0..u16_at(group, 4)?)
        .filter_map(|i| group.get(6 + i * 14..20 + i * 14))
        .max_by_key(|e| {
            let width = if e[0] == 0 { 256 } else { e[0] as usize };
            (width, u16_at(e, 6))
        })?;
    let image = resource(3, Some(u16_at(best, 12)?))?;
    if image.starts_with(b"\x89PNG") {
        return Some(("png", image.to_vec()));
    }
    let mut ico = vec![0, 0, 1, 0, 1, 0];
    ico.extend_from_slice(&best[..8]);
    ico.extend_from_slice(&u32::try_from(image.len()).ok()?.to_le_bytes());
    ico.extend_from_slice(&22u32.to_le_bytes());
    ico.extend_from_slice(image);
    Some(("ico", ico))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_follows_the_bottle() {
        let home = std::env::temp_dir().join(format!("lpm-windows-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let paths = RegistryPaths::under(&home);
        let drive = home.join("bottle/drive_c");
        let folder = drive.join("Programs/GIMP 3/bin");
        let start = drive.join("users/u/AppData/Roaming/Microsoft/Windows/Start Menu/Programs");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&start).unwrap();
        let link: Vec<u8> = "C:\\bin\\gimp-3.exe"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        std::fs::write(start.join("GIMP 3.2.8.lnk"), link).unwrap();

        let output = format!(
            "19:57:17 (INFO) Catalog loaded\n[{{\"name\":\"gimp-3\",\"executable\":\"gimp-3.exe\",\"folder\":\"{}\"}}]",
            folder.display()
        );
        let list = parse(&output).unwrap();
        let created = sync(&paths, &list).unwrap();
        assert_eq!(created[0].title, "GIMP 3.2.8");
        let text = std::fs::read_to_string(&created[0].desktop).unwrap();
        assert!(text.contains("run -b Amethyst -p \"gimp-3\"\n"), "{text}");

        assert!(sync(&paths, &list).unwrap().is_empty());
        sync(&paths, &[]).unwrap();
        assert!(!Path::new(&created[0].desktop).exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn broken_exe_has_no_icon() {
        assert_eq!(icon_from_exe(b""), None);
        assert_eq!(icon_from_exe(&[0xff; 256]), None);
    }
}
