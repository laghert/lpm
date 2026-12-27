//! Własny indeks katalogów Flatpaka. `flatpak search` za każdym razem czyta kilkadziesiąt
//! megabajtów XML (ok. 1,5 s); tutaj robimy to raz po każdej zmianie katalogu i szukamy
//! w małym pliku.

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub id: String,
    pub name: String,
    pub version: String,
    pub summary: String,
    pub remote: String,
    /// Wtyczki i dodatki, po programach.
    addon: bool,
    /// Po tym dodatkowo szukamy: nazwa i opis po angielsku, słowa kluczowe.
    extra: String,
}

/// Katalog jednego repozytorium na dysku.
struct Catalog {
    remote: String,
    /// `user` albo `system`.
    scope: &'static str,
    dir: PathBuf,
}

fn installations() -> Vec<(&'static str, PathBuf)> {
    let mut found = Vec::new();
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    if let Some(data) = data {
        found.push(("user", data.join("flatpak")));
    }
    found.push(("system", PathBuf::from("/var/lib/flatpak")));
    found
}

/// Repozytoria z pliku `repo/config`, które wolno przeglądać.
fn listed(config: &str) -> Vec<String> {
    let mut remotes: Vec<(String, bool)> = Vec::new();
    let mut inside = false;
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            let name = line
                .strip_prefix("[remote \"")
                .and_then(|l| l.strip_suffix("\"]"));
            inside = name.is_some();
            if let Some(name) = name {
                remotes.push((name.to_string(), true));
            }
        } else if inside
            && matches!(line, "xa.noenumerate=true" | "xa.disable=true")
            && let Some(last) = remotes.last_mut()
        {
            last.1 = false;
        }
    }
    remotes
        .into_iter()
        .filter_map(|(name, shown)| shown.then_some(name))
        .collect()
}

fn catalogs() -> Vec<Catalog> {
    let mut found = Vec::new();
    for (scope, base) in installations() {
        let Ok(config) = fs::read_to_string(base.join("repo/config")) else {
            continue;
        };
        for remote in listed(&config) {
            let dir = base
                .join("appstream")
                .join(&remote)
                .join(std::env::consts::ARCH)
                .join("active");
            if dir.join("appstream.xml").is_file() || dir.join("appstream.xml.gz").is_file() {
                found.push(Catalog { remote, scope, dir });
            }
        }
    }
    found
}

/// Zmienia się, gdy Flatpak podmieni katalog (`active` to dowiązanie do nowego).
fn stamp(dir: &Path) -> String {
    let real = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let size = |name: &str| fs::metadata(real.join(name)).map_or(0, |m| m.len());
    format!(
        "2 {} {} {}",
        real.display(),
        size("appstream.xml"),
        size("appstream.xml.gz")
    )
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
        .replace('\t', " ")
}

/// `<tag>tekst</tag>` albo `<tag xml:lang="pl">tekst</tag>`: język i tekst.
fn element<'a>(line: &'a str, tag: &str) -> Option<(Option<&'a str>, &'a str)> {
    let rest = line.strip_prefix('<')?.strip_prefix(tag)?;
    let (attributes, rest) = rest.split_once('>')?;
    if !(attributes.is_empty() || attributes.starts_with(' ')) {
        return None;
    }
    let text = rest.split_once("</")?.0;
    let lang = attributes
        .split("xml:lang=\"")
        .nth(1)
        .and_then(|a| a.split('"').next());
    Some((lang, text))
}

fn parse(reader: impl BufRead, remote: &str, lang: &str, out: &mut Vec<App>) {
    let mut app: Option<App> = None;
    let (mut name, mut summary) = (None, None);
    let mut keywords = false;
    for line in reader.lines().map_while(Result::ok) {
        let indent = line.len() - line.trim_start().len();
        let line = line.trim();
        // Flatpak potrafi napisać „</component><component …>” w jednym wierszu
        let (closes, rest) = match line.strip_prefix("</component>") {
            Some(rest) => (true, rest),
            None => (false, line),
        };
        if closes
            && let Some(mut done) = app.take()
            && crate::backend::safe(&done.id)
        {
            if let Some(local) = name.take() {
                done.extra.push_str(&format!(" {}", done.name));
                done.name = local;
            }
            if let Some(local) = summary.take() {
                done.extra.push_str(&format!(" {}", done.summary));
                done.summary = local;
            }
            done.extra = done.extra.trim().to_lowercase();
            out.push(done);
        }
        if rest.starts_with("<component ") || rest == "<component>" {
            app = Some(App {
                id: String::new(),
                name: String::new(),
                version: String::new(),
                summary: String::new(),
                remote: remote.to_string(),
                addon: rest.contains("type=\"addon\""),
                extra: String::new(),
            });
            (name, summary, keywords) = (None, None, false);
            continue;
        }
        let Some(current) = app.as_mut() else {
            continue;
        };
        if indent == 4 {
            keywords = line == "<keywords>";
            if let Some((l, text)) = element(line, "name") {
                match l {
                    None => current.name = unescape(text),
                    Some(l) if l == lang => name = Some(unescape(text)),
                    _ => {}
                }
            } else if let Some((l, text)) = element(line, "summary") {
                match l {
                    None => current.summary = unescape(text),
                    Some(l) if l == lang => summary = Some(unescape(text)),
                    _ => {}
                }
            } else if let Some((_, text)) = element(line, "id") {
                current.id = text.to_string();
            } else if let Some(bundle) = line.strip_prefix("<bundle type=\"flatpak\">") {
                // `app/ID/arch/gałąź`: to ten identyfikator rozumie flatpak
                if let Some(id) = bundle.split('/').nth(1) {
                    current.id = id.to_string();
                }
            }
        } else if keywords && let Some((None, text)) = element(line, "keyword") {
            current.extra.push(' ');
            current.extra.push_str(&unescape(text));
        } else if current.version.is_empty() && line.starts_with("<release ") {
            current.version = line
                .split(" version=\"")
                .nth(1)
                .and_then(|v| v.split('"').next())
                .map(unescape)
                .unwrap_or_default();
        }
    }
}

fn read_catalog(dir: &Path, remote: &str, lang: &str) -> Result<Vec<App>, String> {
    let mut apps = Vec::new();
    let plain = dir.join("appstream.xml");
    if plain.is_file() {
        let file = fs::File::open(plain).map_err(|e| e.to_string())?;
        parse(BufReader::new(file), remote, lang, &mut apps);
    } else {
        let mut child = Command::new("gzip")
            .args(["-dcq", "--"])
            .arg(dir.join("appstream.xml.gz"))
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("gzip: {e}"))?;
        let out = child.stdout.take().ok_or("brak wyjścia z gzip")?;
        parse(BufReader::new(out), remote, lang, &mut apps);
        if !child.wait().map_err(|e| e.to_string())?.success() {
            return Err("nie udało się rozpakować katalogu".into());
        }
    }
    Ok(apps)
}

fn to_line(a: &App) -> String {
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\n",
        u8::from(a.addon),
        a.id,
        a.name,
        a.version,
        a.summary,
        a.extra
    )
}

fn from_line(line: &str, remote: &str) -> Option<App> {
    let mut c = line.splitn(6, '\t');
    Some(App {
        addon: c.next()? == "1",
        id: c.next()?.to_string(),
        name: c.next()?.to_string(),
        version: c.next()?.to_string(),
        summary: c.next()?.to_string(),
        extra: c.next()?.to_string(),
        remote: remote.to_string(),
    })
}

/// Dwuliterowy język do nazw i opisów.
fn language() -> String {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty()))
        .map(|s| s.chars().take_while(|c| c.is_ascii_alphabetic()).collect())
        .unwrap_or_default()
}

fn indexed(catalog: &Catalog, cache: &Path, lang: &str) -> Result<Vec<App>, String> {
    let file = cache.join(format!(
        "flatpak-{}-{}-{lang}.tsv",
        catalog.scope, catalog.remote
    ));
    let stamp = stamp(&catalog.dir);
    if let Ok(text) = fs::read_to_string(&file)
        && let Some((head, body)) = text.split_once('\n')
        && head == stamp
    {
        return Ok(body
            .lines()
            .filter_map(|l| from_line(l, &catalog.remote))
            .collect());
    }
    let apps = read_catalog(&catalog.dir, &catalog.remote, lang)?;
    let mut text = stamp + "\n";
    apps.iter().for_each(|a| text.push_str(&to_line(a)));
    // bez zapisu też da się szukać, tylko następnym razem wolniej
    let tmp = file.with_extension(format!("tmp-{}", std::process::id()));
    if fs::create_dir_all(cache).is_ok() && fs::write(&tmp, text).is_ok() {
        let _ = fs::rename(&tmp, &file);
    }
    Ok(apps)
}

/// Wszystkie programy ze wszystkich katalogów. Puste, gdy żadnego katalogu nie ma.
pub fn load() -> Result<Vec<App>, String> {
    let cache = crate::index::cache_dir()?;
    let lang = language();
    let mut apps: Vec<App> = Vec::new();
    let mut seen = std::collections::HashMap::new();
    for catalog in catalogs() {
        for app in indexed(&catalog, &cache, &lang)? {
            // to samo w kilku repozytoriach: jedna pozycja, najlepiej z Flathuba
            match seen.get(&app.id) {
                Some(&i) => {
                    if app.remote == "flathub" {
                        apps[i] = app;
                    }
                }
                None => {
                    seen.insert(app.id.clone(), apps.len());
                    apps.push(app);
                }
            }
        }
    }
    Ok(apps)
}

/// Im mniej, tym lepiej; `None`: nie pasuje.
fn score(app: &App, query: &str) -> Option<u8> {
    let name = app.name.to_lowercase();
    let id = app.id.to_lowercase();
    let last = id.rsplit('.').next().unwrap_or(&id);
    if name == query || last == query || id == query {
        Some(0)
    } else if name.starts_with(query) {
        Some(1)
    } else if name.contains(query) {
        Some(2)
    } else if id.contains(query) {
        Some(3)
    } else if app.summary.to_lowercase().contains(query) {
        Some(4)
    } else {
        app.extra.contains(query).then_some(5)
    }
}

pub fn search<'a>(apps: &'a [App], query: &str, limit: usize) -> Vec<&'a App> {
    let q = query.trim().to_lowercase();
    let mut found: Vec<(u8, &App)> = apps
        .iter()
        .filter_map(|a| score(a, &q).map(|s| (s, a)))
        .collect();
    found.sort_by_key(|(s, a)| (*s, a.addon, a.name.len()));
    found.into_iter().take(limit).map(|(_, a)| a).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<components>
  <component type="desktop-application">
    <id>org.videolan.VLC</id>
    <name xml:lang="de">Falsch</name>
    <name>VLC</name>
    <summary>Media player</summary>
    <summary xml:lang="pl">Odtwarzacz &amp; reszta</summary>
    <description>
      <p>x</p>
    </description>
    <keywords>
      <keyword>video</keyword>
    </keywords>
    <bundle type="flatpak">app/org.videolan.VLC/x86_64/stable</bundle>
    <releases>
      <release type="stable" version="3.0.24"/>
      <release type="stable" version="3.0.23"/>
    </releases>
  </component><component type="addon">
    <id>org.videolan.VLC.Plugin.x</id>
    <name>Plugin for VLC</name>
    <summary>Addon</summary>
  </component>
</components>
"#;

    fn apps() -> Vec<App> {
        let mut out = Vec::new();
        parse(XML.as_bytes(), "flathub", "pl", &mut out);
        out
    }

    #[test]
    fn reads_catalog_in_the_users_language() {
        let apps = apps();
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "VLC");
        assert_eq!(apps[0].summary, "Odtwarzacz & reszta");
        assert_eq!(apps[0].version, "3.0.24");
        assert_eq!(
            from_line(to_line(&apps[0]).trim_end_matches('\n'), "flathub").unwrap(),
            apps[0]
        );
    }

    #[test]
    fn finds_by_name_keyword_and_english_text() {
        let apps = apps();
        assert_eq!(search(&apps, "vlc", 9)[0].id, "org.videolan.VLC");
        assert_eq!(search(&apps, "video", 9)[0].id, "org.videolan.VLC");
        assert_eq!(search(&apps, "media player", 9).len(), 1);
        assert!(search(&apps, "gimp", 9).is_empty());
    }

    #[test]
    fn hidden_remotes_are_skipped() {
        let config =
            "[core]\nx=1\n[remote \"flathub\"]\nurl=a\n[remote \"origin\"]\nxa.noenumerate=true\n";
        assert_eq!(listed(config), ["flathub"]);
    }
}
