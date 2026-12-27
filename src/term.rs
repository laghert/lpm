//! Wygląd w terminalu i ciche uruchamianie narzędzi pod spodem. Bez `--debug` użytkownik widzi
//! tylko lpm: nazwę etapu, postęp i czas. Pełne wyjście trafia do dziennika.

use std::collections::VecDeque;
use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

static DEBUG: AtomicBool = AtomicBool::new(false);
static JSON: AtomicBool = AtomicBool::new(false);
static LOG_STARTED: AtomicBool = AtomicBool::new(false);

const PINK: &str = "1;38;2;255;143;208";
const GREEN: &str = "38;2;120;220;150";
const AMBER: &str = "38;2;245;196;81";
const DIM: &str = "38;2;128;120;156";
const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
/// Ile wierszy wyjścia pamiętamy na wypadek błędu.
const KEEP: usize = 12;

pub fn init(debug: bool, json: bool) {
    DEBUG.store(debug, Ordering::Relaxed);
    JSON.store(json, Ordering::Relaxed);
}

pub fn debug() -> bool {
    DEBUG.load(Ordering::Relaxed)
}

fn json() -> bool {
    JSON.load(Ordering::Relaxed)
}

pub fn paint(code: &str, text: &str) -> String {
    if std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

/// Wiersz na wyjście. Zamknięty potok (`lpm … | head`) to nie błąd, więc bez `println!`.
pub fn out(line: &str) {
    let _ = writeln!(std::io::stdout(), "{line}");
}

/// Bez nowego wiersza i od razu na ekran (animacje).
pub fn show(text: &str) {
    let mut stdout = std::io::stdout();
    let _ = write!(stdout, "{text}");
    let _ = stdout.flush();
}

pub fn step(text: &str) {
    out(&format!("{} {}", paint(PINK, "◆"), paint("1", text)));
}

pub fn done(text: &str) {
    out(&format!("{} {}", paint(GREEN, "✓"), paint("1", text)));
}

pub fn note(text: &str) {
    out(&format!("  {}", paint(DIM, text)));
}

pub fn warn(text: &str) {
    out(&format!("  {}", paint(AMBER, &format!("! {text}"))));
}

/// Po jednym kroku „✓ Zainstalowano” mówi to samo co wiersz etapu, więc ten znika.
pub fn forget_stage(steps: usize) {
    if steps == 1 && !debug() && !json() && std::io::stdout().is_terminal() {
        print!("\x1b[1A\x1b[2K");
    }
}

fn log_path() -> Option<PathBuf> {
    crate::registry::RegistryPaths::current().map(|p| p.state_dir.join("last.log"))
}

/// Dziennik ostatniego uruchomienia: pierwszy wpis czyści poprzedni.
fn log(line: &str) {
    let Some(path) = log_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let fresh = !LOG_STARTED.swap(true, Ordering::Relaxed);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(!fresh)
        .truncate(fresh)
        .open(path)
    {
        let _ = writeln!(file, "{line}");
    }
}

/// W cichym trybie nikt nie odpowie narzędziu na pytanie, więc zgodę (udzieloną już w lpm)
/// dopisujemy do polecenia. Instalacja przez apt nie może przy tym po cichu niczego usunąć.
pub fn unattended(argv: &[String]) -> Vec<String> {
    let mut out = argv.to_vec();
    let has = |w: &str| argv.iter().any(|a| a == w);
    let program = argv.iter().find(|w| {
        matches!(
            w.as_str(),
            "flatpak" | "pacman" | "paru" | "yay" | "apt-get" | "dnf" | "rpm-ostree"
        )
    });
    let mut add = |flag: &str| {
        if !out.iter().any(|a| a == flag) {
            out.push(flag.to_string());
        }
    };
    match program.map(String::as_str) {
        Some("flatpak") if has("install") || has("update") || has("uninstall") => {
            add("--assumeyes");
            add("--noninteractive");
        }
        Some("pacman" | "yay") => add("--noconfirm"),
        Some("paru") => {
            add("--noconfirm");
            add("--skipreview");
        }
        Some("apt-get") => {
            add("-y");
            if has("install") {
                add("--no-remove");
            }
        }
        Some("dnf") => add("-y"),
        // `upgrade` i `refresh-md` nie znają tego przełącznika
        Some("rpm-ostree") if has("install") || has("uninstall") => add("--assumeyes"),
        _ => {}
    }
    out
}

/// Nazwa etapu dla człowieka zamiast polecenia.
pub fn label_for(argv: &[String], fallback: &str) -> String {
    let has = |w: &str| argv.iter().any(|a| a == w);
    if has("distrobox") && has("create") {
        "Przygotowuję środowisko (pierwszy raz trwa kilka minut)".into()
    } else if (has("apt-get") && has("update")) || has("makecache") || has("refresh-md") {
        "Odświeżam listy".into()
    } else {
        fallback.into()
    }
}

/// Postęp wyczytany z wiersza: „45%” albo „(2/4)”.
pub fn progress(line: &str) -> Option<String> {
    line.split_whitespace().rev().find_map(|word| {
        if let Some(number) = word.strip_suffix('%') {
            return number.parse::<u8>().ok().map(|n| format!("{n}%"));
        }
        let inner = word.trim_matches(|c| "()[]".contains(c));
        let (a, b) = inner.split_once('/')?;
        let (a, b): (u32, u32) = (a.parse().ok()?, b.parse().ok()?);
        (inner != word && a <= b).then(|| format!("{a}/{b}"))
    })
}

fn clean(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // sekwencja ANSI kończy się literą
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else if !c.is_control() {
            out.push(c);
        }
    }
    out.trim_end().to_string()
}

/// Wiersze dzielone też na `\r`, bo tak rysują się paski postępu.
fn forward(mut source: impl Read + Send + 'static, stdout: bool, tx: Sender<(bool, String)>) {
    std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        let mut line = Vec::new();
        while let Ok(n @ 1..) = source.read(&mut buffer) {
            for &byte in &buffer[..n] {
                if byte == b'\n' || byte == b'\r' {
                    if !line.is_empty() {
                        let _ = tx.send((stdout, clean(&String::from_utf8_lossy(&line))));
                        line.clear();
                    }
                } else {
                    line.push(byte);
                }
            }
        }
        if !line.is_empty() {
            let _ = tx.send((stdout, clean(&String::from_utf8_lossy(&line))));
        }
    });
}

/// Hasło pytamy sami, zanim ruszy animacja. Do końca kroku podtrzymujemy zgodę `sudo`.
struct Sudo(Option<Sender<()>>);

impl Sudo {
    fn prepare(argv: &[String]) -> Result<Self, String> {
        if !matches!(argv[0].as_str(), "sudo" | "paru" | "yay") {
            return Ok(Sudo(None));
        }
        let cached = Command::new("sudo")
            .args(["-n", "-v"])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !cached {
            let status = Command::new("sudo")
                .args(["-v", "-p", "  Hasło administratora: "])
                .status()
                .map_err(|e| format!("sudo: {e}"))?;
            if !status.success() {
                return Err("brak uprawnień administratora".into());
            }
        }
        let (tx, rx) = channel::<()>();
        std::thread::spawn(move || {
            while rx.recv_timeout(Duration::from_secs(50)) == Err(RecvTimeoutError::Timeout) {
                let _ = Command::new("sudo")
                    .args(["-n", "-v"])
                    .stderr(Stdio::null())
                    .status();
            }
        });
        Ok(Sudo(Some(tx)))
    }
}

impl Drop for Sudo {
    fn drop(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(());
        }
    }
}

/// Klatka wskaźnika dla chwili, w której zaczęło się czekanie.
pub fn spin(since: Instant) -> &'static str {
    SPIN[(since.elapsed().as_millis() / 80) as usize % SPIN.len()]
}

const BAR: usize = 24;

/// Udział 0..=1 z „45%” albo „2/4”.
pub fn fraction(progress: &str) -> Option<f32> {
    if let Some(percent) = progress.strip_suffix('%') {
        return Some(percent.parse::<f32>().ok()? / 100.0);
    }
    let (a, b) = progress.split_once('/')?;
    let (a, b): (f32, f32) = (a.parse().ok()?, b.parse().ok()?);
    (b > 0.0).then(|| (a / b).min(1.0))
}

/// Co właśnie się dzieje, wyczytane z wiersza narzędzia.
fn phase(line: &str) -> Option<&'static str> {
    let l = line.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|w| l.contains(w));
    // od końca pracy do początku: „checking downloaded files” to sprawdzanie
    Some(if any(&["hook", "haczyk", "post-transaction"]) {
        "kończenie"
    } else if any(&["check", "sprawdz", "verify", "weryfik"]) {
        "sprawdzanie"
    } else if any(&["download", "pobier", "retriev", "fetch"]) {
        "pobieranie"
    } else if any(&["install", "instal", "unpack", "rozpakow"]) {
        "instalowanie"
    } else if any(&["remov", "usuw"]) {
        "usuwanie"
    } else {
        return None;
    })
}

/// Kolor paska w miejscu `t`: fiolet, róż, błękit.
fn gradient(t: f32) -> (u8, u8, u8) {
    let (from, to, t) = if t < 0.5 {
        ((130, 90, 230), (255, 143, 208), t * 2.0)
    } else {
        ((255, 143, 208), (110, 190, 255), (t - 0.5) * 2.0)
    };
    let mix = |a: i32, b: i32| (a as f32 + (b - a) as f32 * t.clamp(0.0, 1.0)) as u8;
    (mix(from.0, to.0), mix(from.1, to.1), mix(from.2, to.2))
}

/// Pasek postępu; bez znanego udziału biega po nim światło.
fn bar(part: Option<f32>, elapsed: Duration) -> String {
    let color = std::env::var_os("NO_COLOR").is_none();
    let head = (elapsed.as_millis() / 60) as usize % (BAR * 2);
    let head = if head < BAR { head } else { BAR * 2 - 1 - head };
    let mut out = String::new();
    for i in 0..BAR {
        let lit = match part {
            Some(p) => (i as f32) < p * BAR as f32,
            None => i.abs_diff(head) < 4,
        };
        let symbol = if lit { "━" } else { "─" };
        if color {
            let (r, g, b) = if lit {
                gradient(i as f32 / BAR as f32)
            } else {
                (62, 52, 100)
            };
            out.push_str(&format!("\x1b[38;2;{r};{g};{b}m{symbol}"));
        } else {
            out.push_str(symbol);
        }
    }
    if color {
        out.push_str("\x1b[0m");
    }
    out
}

fn clock(since: Instant) -> String {
    let s = since.elapsed().as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

/// Kod wyjścia i to, co program wypisał na standardowe wyjście.
pub struct Outcome {
    pub code: Option<i32>,
    pub lines: Vec<String>,
    /// Czytelny powód, gdy się nie udało.
    pub error: Option<String>,
}

/// Uruchamia jedno polecenie. `capture`: wywołujący potrzebuje wierszy wyjścia.
pub fn run(label: &str, argv: &[String], capture: bool) -> Result<Outcome, String> {
    if argv.is_empty() {
        return Err("puste polecenie".into());
    }
    if debug() && !json() {
        return run_raw(argv, capture);
    }
    let argv = unattended(argv);
    let _sudo = Sudo::prepare(&argv)?;
    log(&format!("$ {}", argv.join(" ")));
    let mut child = Command::new(&argv[0])
        .args(&argv[1..])
        // pytanie, którego nikt nie zobaczy, ma się skończyć błędem, a nie wiszeniem
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{}: {e}", argv[0]))?;
    let (tx, rx) = channel();
    if let Some(out) = child.stdout.take() {
        forward(out, true, tx.clone());
    }
    if let Some(err) = child.stderr.take() {
        forward(err, false, tx);
    }

    let live = !json() && std::io::stdout().is_terminal();
    if !json() && !live {
        println!("◆ {label}…");
    }
    let started = Instant::now();
    let (mut lines, mut tail) = (Vec::new(), VecDeque::new());
    let mut detail = String::new();
    let mut stage = "";
    let mut take = |(stdout, line): (bool, String), detail: &mut String, stage: &mut &str| {
        if line.is_empty() {
            return;
        }
        log(&line);
        if json() {
            crate::api::emit(serde_json::json!({ "event": "log", "line": line }));
        }
        if let Some(now) = phase(&line)
            && now != *stage
        {
            // licznik należał do poprzedniego etapu
            *stage = now;
            detail.clear();
        }
        if let Some(p) = progress(&line) {
            *detail = p;
        }
        tail.push_back(line.clone());
        if tail.len() > KEEP {
            tail.pop_front();
        }
        if stdout && capture {
            lines.push(line);
        }
    };
    let status = loop {
        match rx.recv_timeout(Duration::from_millis(80)) {
            Ok(line) => take(line, &mut detail, &mut stage),
            Err(RecvTimeoutError::Disconnected) => std::thread::sleep(Duration::from_millis(20)),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if live {
            let part = fraction(&detail);
            let percent = part.map_or("    ".into(), |p| format!("{:>3}%", (p * 100.0) as u8));
            // bez zawijania: w wąskim terminalu wiersz ma się uciąć, nie rozsypać
            print!(
                "\r\x1b[2K\x1b[?7l{} {label}  {} {percent}  {}\x1b[?7h",
                paint(PINK, spin(started)),
                bar(part, started.elapsed()),
                paint(DIM, &format!("{}  {stage}", clock(started)))
            );
            let _ = std::io::stdout().flush();
        }
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
    };
    // program już skończył, ale czytniki mogą mieć ostatnie wiersze
    let drain = Instant::now();
    while drain.elapsed() < Duration::from_secs(1) {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(line) => take(line, &mut detail, &mut stage),
            Err(_) => break,
        }
    }
    let ok = status.success();
    if live {
        let mark = if ok {
            paint(GREEN, "✓")
        } else {
            paint(AMBER, "✗")
        };
        println!("\r\x1b[2K{mark} {label}  {}", paint(DIM, &clock(started)));
    }
    let error = (!ok).then(|| {
        if !json() && !live {
            tail.iter().for_each(|l| println!("  {l}"));
        }
        let reason = reason(tail.iter().map(String::as_str))
            .unwrap_or_else(|| status.to_string());
        let log = log_path().map(|p| p.display().to_string()).unwrap_or_default();
        format!("{label}: nie udało się ({reason})\n  pełny dziennik: {log}, podgląd na żywo: --debug")
    });
    Ok(Outcome {
        code: status.code(),
        lines,
        error,
    })
}

/// Najbardziej mówiący wiersz: ostatni z „błąd”, a bez takiego po prostu ostatni.
fn reason<'a>(tail: impl DoubleEndedIterator<Item = &'a str> + Clone) -> Option<String> {
    let telling = |l: &&str| {
        let l = l.to_lowercase();
        ["error", "błąd", "e:", "failed", "conflict", "konflikt"]
            .iter()
            .any(|w| l.contains(w))
    };
    tail.clone()
        .rev()
        .find(telling)
        .or_else(|| { tail }.next_back())
        .map(|l| l.trim().to_string())
}

/// `--debug`: polecenie i jego wyjście tak, jak są.
fn run_raw(argv: &[String], capture: bool) -> Result<Outcome, String> {
    println!("{}", paint("38;2;166;74;203", &format!("$ {}", argv.join(" "))));
    let mut command = Command::new(&argv[0]);
    command.args(&argv[1..]);
    let mut lines = Vec::new();
    let failed = |e: std::io::Error| format!("{}: {e}", argv[0]);
    let status = if capture {
        let mut child = command.stdout(Stdio::piped()).spawn().map_err(failed)?;
        if let Some(out) = child.stdout.take() {
            use std::io::BufRead;
            for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                println!("{line}");
                lines.push(line);
            }
        }
        child.wait().map_err(failed)?
    } else {
        command.status().map_err(failed)?
    };
    Ok(Outcome {
        code: status.code(),
        lines,
        error: (!status.success()).then(|| format!("{} zakończył się błędem ({status})", argv[0])),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn unattended_adds_consent_only_where_it_is_understood() {
        assert_eq!(
            unattended(&argv("sudo pacman -S --needed krita")).last().unwrap(),
            "--noconfirm"
        );
        let apt = unattended(&argv("distrobox enter x -- sudo apt-get install a"));
        assert!(apt.contains(&"-y".to_string()) && apt.contains(&"--no-remove".to_string()));
        for untouched in ["sudo rpm-ostree upgrade", "rpm-ostree refresh-md", "snap refresh"] {
            assert_eq!(unattended(&argv(untouched)), argv(untouched), "{untouched}");
        }
        assert_eq!(unattended(&argv("pacman -S a --noconfirm")).len(), 4);
    }

    #[test]
    fn bar_follows_progress_and_stage() {
        assert_eq!(fraction("45%"), Some(0.45));
        assert_eq!(fraction("2/4"), Some(0.5));
        assert_eq!(phase("(1/4) checking keys"), Some("sprawdzanie"));
        assert_eq!(phase("Retrieving packages..."), Some("pobieranie"));
        assert_eq!(phase("installing krita..."), Some("instalowanie"));
    }

    #[test]
    fn reads_progress_and_the_reason() {
        assert_eq!(progress("(2/4) instalowanie krita"), Some("2/4".into()));
        assert_eq!(progress("Installing 45%"), Some("45%".into()));
        assert_eq!(progress("ścieżka usr/bin"), None);
        let tail = ["start", "error: cannot resolve", "koniec"];
        assert_eq!(reason(tail.into_iter()), Some("error: cannot resolve".into()));
        assert_eq!(clean("\x1b[31mczerwony\x1b[0m\t"), "czerwony");
    }
}
