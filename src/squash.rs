//! Nazwa i ikona z AppImage bez uruchamiania go: czytamy doklejony system plików SquashFS.

use backhand::{FilesystemReader, InnerNode};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

/// Więcej nie czytamy: plik pochodzi z internetu.
const LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct Peek {
    pub name: Option<String>,
    pub icon: Option<PathBuf>,
}

/// SquashFS zaczyna się tam, gdzie kończy się program: za tablicą sekcji ELF.
fn offset(file: &mut std::fs::File) -> Option<u64> {
    let mut h = [0u8; 64];
    file.seek(SeekFrom::Start(0)).ok()?;
    file.read_exact(&mut h).ok()?;
    if &h[..4] != b"\x7fELF" || h[5] != 1 {
        return None;
    }
    let n16 = |at: usize| u64::from(u16::from_le_bytes([h[at], h[at + 1]]));
    let n32 = |at: usize| h[at..at + 4].try_into().ok().map(u32::from_le_bytes);
    match h[4] {
        1 => Some(u64::from(n32(0x20)?) + n16(0x2e) * n16(0x30)),
        2 => u64::from_le_bytes(h[0x28..0x30].try_into().ok()?)
            .checked_add(n16(0x3a) * n16(0x3c)),
        _ => None,
    }
}

/// Ścieżka wewnątrz obrazu po rozwinięciu `.` i `..`.
fn inside(base: &Path, link: &Path) -> PathBuf {
    let mut out = base.to_path_buf();
    for part in link.components() {
        match part {
            Component::RootDir => out = PathBuf::from("/"),
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(p) => out.push(p),
            _ => {}
        }
    }
    out
}

fn read(fs: &FilesystemReader, path: &Path) -> Option<Vec<u8>> {
    let mut path = path.to_path_buf();
    // dowiązania w obrazie, z limitem przeciw pętlom
    for _ in 0..8 {
        let node = fs.files().find(|n| n.fullpath == path)?;
        match &node.inner {
            InnerNode::File(f) => {
                let mut bytes = Vec::new();
                fs.file(f).reader().take(LIMIT).read_to_end(&mut bytes).ok()?;
                return Some(bytes);
            }
            InnerNode::Symlink(s) => path = inside(path.parent()?, &s.link),
            _ => return None,
        }
    }
    None
}

fn extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG") {
        Some("png")
    } else if bytes.windows(4).take(512).any(|w| w == b"<svg") {
        Some("svg")
    } else {
        None
    }
}

/// Ikona ląduje w `cache` pod nazwą zależną od ścieżki, rozmiaru i czasu pliku.
pub fn peek(source: &Path, cache: &Path) -> Peek {
    look(source, cache).unwrap_or_default()
}

fn look(source: &Path, cache: &Path) -> Option<Peek> {
    use std::hash::{Hash, Hasher};
    let mut file = std::fs::File::open(source).ok()?;
    let meta = file.metadata().ok()?;
    let start = offset(&mut file)?;
    let fs = FilesystemReader::from_reader_with_offset(BufReader::new(file), start).ok()?;
    let desktop = fs
        .files()
        .find(|n| {
            n.fullpath.parent() == Some(Path::new("/"))
                && n.fullpath.extension().is_some_and(|x| x == "desktop")
        })
        .and_then(|n| read(&fs, &n.fullpath))
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let value = |key: &str| desktop.lines().find_map(|l| l.strip_prefix(key));
    let name: Option<String> = value("Name=")
        .map(|n| n.chars().filter(|c| !c.is_control()).take(80).collect());

    let mut wanted = vec![PathBuf::from("/.DirIcon")];
    if let Some(icon) = value("Icon=").filter(|i| !i.contains('/')) {
        wanted.extend(["svg", "png"].map(|e| PathBuf::from(format!("/{icon}.{e}"))));
    }
    let icon = wanted.iter().find_map(|path| {
        let bytes = read(&fs, path)?;
        let ext = extension(&bytes)?;
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        (source, meta.len(), meta.modified().ok()).hash(&mut hash);
        let out = cache.join(format!("{:016x}.{ext}", hash.finish()));
        std::fs::create_dir_all(cache).ok()?;
        std::fs::write(&out, bytes).ok()?;
        Some(out)
    });
    Some(Peek { name, icon })
}

#[cfg(test)]
mod tests {
    use super::*;
    use backhand::{FilesystemWriter, NodeHeader};
    use std::io::Cursor;

    /// Minimalny „AppImage”: nagłówek ELF bez sekcji i za nim SquashFS.
    pub fn fake(path: &Path, name: &str) {
        let mut elf = [0u8; 64];
        elf[..6].copy_from_slice(b"\x7fELF\x02\x01");
        elf[0x28] = 64;
        let mut writer = FilesystemWriter::default();
        let header = NodeHeader::default();
        let desktop = format!("[Desktop Entry]\nName={name}\nIcon=app\n");
        writer
            .push_file(Cursor::new(desktop.into_bytes()), "app.desktop", header)
            .unwrap();
        writer
            .push_file(Cursor::new(b"\x89PNG ikona".to_vec()), "app.png", header)
            .unwrap();
        writer.push_symlink("app.png", ".DirIcon", header).unwrap();
        let mut image = Cursor::new(Vec::new());
        writer.write(&mut image).unwrap();
        let mut all = elf.to_vec();
        all.extend(image.into_inner());
        std::fs::write(path, all).unwrap();
    }

    #[test]
    fn reads_name_and_icon_without_running() {
        let dir = std::env::temp_dir().join(format!("lpm-squash-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("A.AppImage");
        fake(&file, "Przykład");
        let peek = peek(&file, &dir.join("cache"));
        assert_eq!(peek.name.as_deref(), Some("Przykład"));
        assert_eq!(std::fs::read(peek.icon.unwrap()).unwrap(), b"\x89PNG ikona");
        std::fs::write(&file, b"#!/bin/sh").unwrap();
        assert!(super::peek(&file, &dir).name.is_none());
        assert_eq!(inside(Path::new("/"), Path::new("../../x")), PathBuf::from("/x"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
