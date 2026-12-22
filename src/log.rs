//! What went wrong, for "Copy a problem report" (Settings → Updates): the error messages the page
//! was given, what failed in a copy or a stick, and a crash's message, newest last. Kept in memory
//! for this run, and in problems.log in the cache folder (the older half goes when it passes
//! 256 KB), so a report made after a restart or a crash still has them. Nothing here is sent
//! anywhere: the report is copied for the user to paste where they choose, and it never holds a
//! password, a key or the home's address.

use regex::Regex;
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::Write;
use std::sync::{LazyLock, Mutex};

const FILE: &str = "problems.log";
const MAX_FILE: u64 = 256 * 1024;
/// lines a report shows, newest last
const SHOWN: usize = 80;
/// a message said again among the last few is counted, not repeated (a job asked about every second)
const SAME_WITHIN: usize = 12;

struct Line {
    at: String,
    text: String,
    times: u32,
}

static RECENT: Mutex<VecDeque<Line>> = Mutex::new(VecDeque::new());

thread_local! {
    /// the page's request this thread answers ("/api/rekordbox"), put before its errors
    static ASKED: RefCell<String> = const { RefCell::new(String::new()) };
}

fn file() -> String {
    crate::paths::join(&crate::paths::app_dir(), FILE)
}

fn now() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// the request this thread is answering, for the errors noted while it does
pub fn asked(path: &str) {
    ASKED.with(|a| *a.borrow_mut() = path.to_string());
}

/// one message on one line, at most 600 characters
fn one_line(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match s.char_indices().nth(600) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s,
    }
}

/// note a problem: kept for the report
pub fn note(msg: &str) {
    keep(msg, true)
}

fn keep(msg: &str, wait: bool) {
    // (not a crash's: its message is about dubplate's code, and settings aren't read in the middle of one)
    let words = if wait { hidden_words(&crate::discover::load_settings()) } else { Vec::new() };
    let msg = hide(&one_line(msg), &words);
    if msg.is_empty() {
        return;
    }
    let asked = ASKED.with(|a| a.borrow().clone());
    let text = if asked.is_empty() { msg } else { format!("{asked}: {msg}") };
    let at = now();
    {
        // (a crash while this lock is held must not wait for it)
        let mut r = match RECENT.try_lock() {
            Ok(r) => r,
            Err(_) if !wait => return,
            Err(_) => RECENT.lock().unwrap_or_else(|e| e.into_inner()),
        };
        if let Some(l) = r.iter_mut().rev().take(SAME_WITHIN).find(|l| l.text == text) {
            l.times += 1;
            return;
        }
        r.push_back(Line { at: at.clone(), text: text.clone(), times: 1 });
        while r.len() > SHOWN {
            r.pop_front();
        }
    }
    let f = file();
    if std::fs::metadata(&f).is_ok_and(|m| m.len() > MAX_FILE) {
        if let Ok(old) = std::fs::read(&f) {
            let _ = std::fs::write(&f, newer_half(&old));
        }
    }
    if let Ok(mut o) = std::fs::OpenOptions::new().create(true).append(true).open(&f) {
        let _ = writeln!(o, "{at}  {text}");
    }
}

/// the newer half of a log grown too big, from the start of a line (cut by bytes, never in the
/// middle of a letter like "é" or "→")
fn newer_half(old: &[u8]) -> &[u8] {
    let half = old.len() / 2;
    old[half..].iter().position(|&b| b == b'\n').map_or(&[][..], |i| &old[half + i + 1..])
}

/// a crash (a bug) is noted too, besides what Rust prints in dubplate's window
pub fn on_crash() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        before(info);
        let place = info.location().map(|l| format!(" ({}:{})", l.file(), l.line())).unwrap_or_default();
        let what = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        keep(&format!("dubplate hit a bug: {what}{place}"), false);
    }));
}

/// a setting that could let someone in, or says where the home is
fn secret(k: &str) -> bool {
    let k = k.to_ascii_lowercase();
    ["key", "secret", "token", "password", "login", "cookie", "url", "address", "access", "server"].iter().any(|w| k.contains(w))
}

/// what a report never shows, wherever it turns up in a message: those settings' values, and the
/// host names in the addresses among them ("dubplate.example.com")
fn hidden_words(s: &Map<String, Value>) -> Vec<String> {
    fn strings(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(t) => out.push(t.trim().trim_end_matches('/').to_string()),
            Value::Array(a) => a.iter().for_each(|x| strings(x, out)),
            Value::Object(m) => m.values().for_each(|x| strings(x, out)),
            _ => {}
        }
    }
    let mut w = Vec::new();
    for (_, v) in s.iter().filter(|(k, _)| secret(k)) {
        strings(v, &mut w);
    }
    for t in w.clone() {
        if let Some((_, rest)) = t.split_once("://") {
            let host = rest.split(['/', '?', '#']).next().unwrap_or("");
            let host = host.rsplit_once('@').map_or(host, |x| x.1);
            w.push(host.to_string());
            w.extend(host.rsplit_once(':').map(|x| x.0.to_string()));
        }
    }
    // (short ones would take ordinary words with them)
    w.retain(|t| t.chars().count() >= 6);
    w.sort_by_key(|t| std::cmp::Reverse(t.len()));
    w.dedup();
    w
}

/// a message without what it mustn't show: `words` (in any case), a password in an address
/// ("https://me:pw@…") and a key or token in an address's query ("?api_key=…")
fn hide(line: &str, words: &[String]) -> String {
    static LOGIN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(://)[^/\s@]+@").unwrap());
    static QUERY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)([?&](?:api_?key|key|token|secret|password|pass|client|auth|sig|signature)=)[^&\s#]+").unwrap());
    let mut t = line.to_string();
    if !words.is_empty() {
        let any = words.iter().map(|w| regex::escape(w)).collect::<Vec<_>>().join("|");
        if let Ok(r) = Regex::new(&format!("(?i){any}")) {
            t = r.replace_all(&t, "(hidden)").into_owned();
        }
    }
    let t = LOGIN.replace_all(&t, "${1}(hidden)@");
    QUERY.replace_all(&t, "${1}(hidden)").into_owned()
}

/// settings as a report shows them: what could let someone in, or say where the home is, only as "(set)"
fn shown_settings(s: &Map<String, Value>) -> Vec<String> {
    let mut keys: Vec<&String> = s.keys().collect();
    keys.sort();
    keys.into_iter()
        .filter(|k| !matches!(s[k.as_str()], Value::Null))
        .map(|k| {
            let v = &s[k.as_str()];
            let shown = if secret(k) {
                match v {
                    Value::String(t) if t.is_empty() => "\"\"".to_string(),
                    _ => "(set)".to_string(),
                }
            } else {
                let t = v.to_string();
                match t.char_indices().nth(300) {
                    Some((i, _)) => format!("{}…", &t[..i]),
                    None => t,
                }
            };
            format!("  {k}: {shown}")
        })
        .collect()
}

/// the problems noted, newest last: this run's, and before it the file's from earlier runs
fn problems() -> Vec<String> {
    let r = RECENT.lock().unwrap_or_else(|e| e.into_inner());
    let this_run: Vec<String> = r
        .iter()
        .map(|l| if l.times > 1 { format!("{}  {} (×{})", l.at, l.text, l.times) } else { format!("{}  {}", l.at, l.text) })
        .collect();
    let first = r.front().map(|l| format!("{}  {}", l.at, l.text));
    drop(r);
    let mut earlier: Vec<String> = std::fs::read_to_string(file())
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    // the file's copy of this run's lines is already in this_run
    if let Some(f) = first {
        if let Some(i) = earlier.iter().rposition(|l| *l == f) {
            earlier.truncate(i);
        }
    } else if earlier.len() > SHOWN {
        earlier.drain(..earlier.len() - SHOWN);
    }
    let room = SHOWN.saturating_sub(this_run.len());
    if earlier.len() > room {
        earlier.drain(..earlier.len() - room);
    }
    earlier.into_iter().chain(this_run).collect()
}

/// the server's half of a problem report (the page adds what it knows: the browser, the
/// library, the page's own errors)
pub fn report(settings: &Map<String, Value>, songs: usize) -> String {
    let mut o = Vec::new();
    o.push(format!("dubplate problem report, {}", now()));
    o.push(format!(
        "version {} on {} {}{}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        if crate::docker::on() { " (in Docker)" } else { "" }
    ));
    let role = if crate::home::guest().is_some() {
        "a guest of a home".to_string()
    } else if crate::home::has_password() {
        let v = crate::home::view();
        let n = v["guests"].as_array().map_or(0, Vec::len);
        format!("a home, with {n} guest{}", if n == 1 { "" } else { "s" })
    } else {
        "on its own".to_string()
    };
    o.push(format!("this dubplate: {role}"));
    let (ff, _) = crate::copy::ffmpeg_path();
    o.push(format!("ffmpeg: {}", if ff.is_some() { "found" } else { "not found" }));
    o.push(format!("songs in the library: {songs}"));
    o.push(format!("data folder: {}", crate::paths::data_dir()));
    o.push(format!("cache folder: {}", crate::paths::app_dir()));
    o.push(String::new());
    o.push("settings (passwords, keys and addresses only as “(set)”):".into());
    o.extend(shown_settings(settings));
    o.push(String::new());
    let p = problems();
    if p.is_empty() {
        o.push("problems noted: none".into());
    } else {
        o.push(format!("problems noted, newest last ({} kept in {}):", p.len(), file()));
        // (again: a line noted before a key or address was set, or in a crash, has it as it was)
        let words = hidden_words(settings);
        o.extend(p.into_iter().map(|l| format!("  {}", hide(&l, &words))));
    }
    without_user(&o.join("\n"), &crate::paths::home())
}

/// a report without the user's name in it: their home folder as "~", and their name as
/// "<you>" where it's a folder of its own elsewhere (/media/<name>/STICK, C:\Users\<name>).
/// A name that's also an ordinary folder's ("music", "home") or very short is left: replacing
/// it would scramble the report.
fn without_user(text: &str, home: &str) -> String {
    let home = home.trim_end_matches(['/', '\\']);
    let mut t = text.to_string();
    if home.len() > 3 {
        if let Ok(r) = Regex::new(&format!(r#"(?im){}([/\\\s"',):;]|$)"#, regex::escape(home))) {
            t = r.replace_all(&t, "~${1}").into_owned();
        }
    }
    let user = home.rsplit(['/', '\\']).next().unwrap_or_default();
    let ordinary = ["root", "home", "users", "user", "music", "media", "admin", "dj"];
    if user.chars().count() >= 3 && !ordinary.contains(&user.to_lowercase().as_str()) {
        if let Ok(r) = Regex::new(&format!(r#"(?im)([/\\]){}([/\\\s"',):;]|$)"#, regex::escape(user))) {
            t = r.replace_all(&t, |c: &regex::Captures| format!("{}<you>{}", &c[1], &c[2])).into_owned();
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_leaves_out_the_users_name() {
        let t = "folder: /home/shiv/Music\nstick /media/shiv/XDJ and /run/media/Shiv\nC:\\Users\\Shiv\\Music\\a.mp3\n/shiva/ and /shivers stay, /home/shivers too";
        assert_eq!(
            without_user(t, "/home/shiv/"),
            "folder: ~/Music\nstick /media/<you>/XDJ and /run/media/<you>\nC:\\Users\\<you>\\Music\\a.mp3\n/shiva/ and /shivers stay, /home/shivers too"
        );
        assert_eq!(without_user("C:\\Users\\Shiv\\Music, c:\\users\\shiv\\x", "C:\\Users\\Shiv"), "~\\Music, ~\\x");
        assert_eq!(without_user("/home/music/a and /media/music/b", "/home/music"), "~/a and /media/music/b");
    }

    #[test]
    fn a_report_hides_what_lets_someone_in() {
        let s: Map<String, Value> = serde_json::from_str(
            r#"{"music": "/home/me/Music", "slskd_key": "abc123", "slskd_url": "http://slskd:5030",
                "home_url": "https://dubplate.example.com", "home_access_secret": "zzz", "home_key": "kkk",
                "public_address": "https://dubplate.example.com", "acoustid_key": "", "analysis_auto": true,
                "discogs_token": "t0k9", "lastfm_key": "lk", "extra_folders": ["/mnt/a"], "gone": null}"#,
        )
        .unwrap();
        let shown = shown_settings(&s).join("\n");
        for secret in ["abc123", "example.com", "zzz", "kkk", "t0k9", "lk\"", "slskd:5030"] {
            assert!(!shown.contains(secret), "{secret} shown:\n{shown}");
        }
        assert!(shown.contains("  music: \"/home/me/Music\""), "{shown}");
        assert!(shown.contains("  slskd_key: (set)"), "{shown}");
        assert!(shown.contains("  acoustid_key: \"\""), "{shown}");
        assert!(shown.contains("  analysis_auto: true"), "{shown}");
        assert!(shown.contains("  extra_folders: [\"/mnt/a\"]"), "{shown}");
        assert!(!shown.contains("gone"), "{shown}");
    }

    #[test]
    fn a_message_never_shows_a_key_or_the_home() {
        let s: Map<String, Value> = serde_json::from_str(
            r#"{"home_url": "https://Dubplate.Example.com/", "home_key": "k3y-k3y-k3y-k3y", "slskd_url": "http://192.168.1.20:5030",
                "lastfm_key": "lk", "music": "/home/me/Music", "extra_folders": ["/mnt/a"]}"#,
        )
        .unwrap();
        let w = hidden_words(&s);
        let said = [
            ("https://dubplate.example.com can't be reached (refused)", "(hidden) can't be reached (refused)"),
            ("couldn't look up dubplate.example.com:443", "couldn't look up (hidden):443"),
            ("http://192.168.1.20:5030 answered, but doesn't look like slskd", "(hidden) answered, but doesn't look like slskd"),
            ("192.168.1.20 refused", "(hidden) refused"),
            ("sent k3y-k3y-k3y-k3y", "sent (hidden)"),
            ("https://me:pa55@nas.lan/x failed", "https://(hidden)@nas.lan/x failed"),
            ("GET https://ws.audioscrobbler.com/2.0/?method=x&api_key=abcdef&format=json", "GET https://ws.audioscrobbler.com/2.0/?method=x&api_key=(hidden)&format=json"),
            // the music folder and short values stay (a key of 2 letters would take words with it)
            ("can't open /home/me/Music/lk.flac", "can't open /home/me/Music/lk.flac"),
        ];
        for (line, want) in said {
            assert_eq!(hide(line, &w), want);
        }
    }

    #[test]
    fn a_log_grown_too_big_loses_its_older_half_from_a_line_start() {
        // the middle falls inside "→" (3 bytes): cut at the next line, never in a letter
        let old = "older lineaa\nabc →→→→ x\nnewest\n";
        let half = old.len() / 2;
        assert!(!old.is_char_boundary(half));
        assert_eq!(std::str::from_utf8(newer_half(old.as_bytes())).unwrap(), "newest\n");
        assert_eq!(newer_half(b"no line end at all"), b"");
    }

    #[test]
    fn long_and_many_line_messages_become_one_short_line() {
        assert_eq!(one_line("  couldn't\n  write\tthe stick  "), "couldn't write the stick");
        let long = "é".repeat(700);
        let l = one_line(&long);
        assert_eq!(l.chars().count(), 601);
        assert!(l.ends_with('…'));
    }
}
