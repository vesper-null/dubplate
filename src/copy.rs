//! Copying (never moves, deletes or overwrites), the memory of what was copied where,
//! and deck-ready USB copies (converting what CDJs/XDJs can't play).

use crate::library::MatchResult;
use crate::paths::{self, basename, dirname, join, longp, normcase, splitext, SEP, WINDOWS};
use regex::Regex;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::process::Command;
use std::sync::{Arc, LazyLock, Mutex};

static BAD_CHARS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"[<>:"/\\|?*\x00-\x1f]"#).unwrap());

/// Longest file name we create, in bytes. Most file systems allow 255; this leaves room for
/// " (2)" and keeps FAT32/exFAT sticks (255 UTF-16 characters) happy too.
const MAX_NAME: usize = 240;

/// Windows (and so FAT32 sticks used with it) refuses these names, with any extension
pub(crate) const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// make one file or folder name safe for USB sticks and Windows: no forbidden characters,
/// no trailing dots/spaces, no reserved names, not too long (the extension is kept)
pub fn safe(name: &str) -> String {
    let mut s = BAD_CHARS.replace_all(name, "_").into_owned();
    let trimmed = s.trim_end_matches(['.', ' ']).len();
    if trimmed < s.len() {
        s.truncate(trimmed);
        s.push('_');
    }
    // Windows reserves these names followed by any extension(s): "aux.live.mp3" too
    let first = s.split('.').next().unwrap_or("").trim();
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(first)) {
        s = format!("_{s}");
    }
    fit(&s, MAX_NAME)
}

/// shorten a name to at most `max` bytes, cutting the end of the name but keeping the extension
pub fn fit(name: &str, max: usize) -> String {
    if name.len() <= max {
        return name.to_string();
    }
    let (stem, ext) = splitext(name);
    // a long "extension" isn't one ("J.S. Bach: Mass in B minor, BWV 232 (…)"): cut the whole name
    let (stem, ext) = if ext.len() < 16 {
        (stem, ext)
    } else {
        (name, "")
    };
    let mut cut = max.saturating_sub(ext.len());
    while !stem.is_char_boundary(cut.min(stem.len())) {
        cut -= 1;
    }
    let stem = stem[..cut.min(stem.len())].trim_end_matches(['.', ' ']);
    format!("{stem}{ext}")
}

#[derive(Clone, Debug)]
pub struct Item {
    pub src: String,
    pub rel: String,
    /// position in the whole list (so numbers stay put when later runs copy the rest)
    pub n: Option<usize>,
}

/// -> [(src, dst)] in list order; never two sources to one destination
pub fn plan_copies(
    items: &[Item],
    dest: &str,
    folders: bool,
    number: bool,
) -> Vec<(String, String)> {
    let mut plan = Vec::new();
    let mut used: HashSet<String> = HashSet::new();
    let mut seen: HashSet<&str> = HashSet::new();
    let biggest = items
        .iter()
        .filter_map(|i| i.n)
        .max()
        .unwrap_or(0)
        .max(items.len());
    let width = biggest.to_string().len().max(3);
    for (k, it) in items.iter().enumerate() {
        if !seen.insert(it.src.as_str()) {
            continue;
        }
        let n = it.n.unwrap_or(k + 1);
        let mut name = basename(&it.src).to_string();
        if number {
            name = format!("{n:0width$} - {name}");
        }
        let name = safe(&name);
        let mut dst = if folders && !it.rel.is_empty() && !paths::is_absolute(&it.rel) {
            let sub: Vec<String> = dirname(&it.rel)
                .split(['/', '\\'])
                .filter(|p| !p.is_empty())
                .map(safe)
                .collect();
            join(&join(dest, &sub.join(&SEP.to_string())), &name)
        } else {
            join(dest, &name)
        };
        let (base, ext) = {
            let (b, e) = splitext(&dst);
            (b.to_string(), e.to_string())
        };
        let mut k2 = 2;
        while used.contains(&dst) {
            dst = format!("{base} ({k2}){ext}");
            k2 += 1;
        }
        used.insert(dst.clone());
        plan.push((it.src.clone(), dst));
    }
    plan
}

pub(crate) fn unique(dst: &str) -> String {
    let (base, ext) = splitext(dst);
    let mut k = 2;
    loop {
        let d = format!("{base} ({k}){ext}");
        if !paths::exists(&d) {
            return d;
        }
        k += 1;
    }
}

/// are these two files the same? (size, then every byte: two edits of a song, clean and
/// explicit, can be the same size, start and end and differ only in the middle)
fn same_file(a: &str, b: &str) -> bool {
    use std::io::Read;
    let (Ok(sa), Ok(sb)) = (paths::getsize(a), paths::getsize(b)) else {
        return false;
    };
    if sa != sb {
        return false;
    }
    let (Ok(mut fa), Ok(mut fb)) = (std::fs::File::open(a), std::fs::File::open(b)) else {
        return false;
    };
    let (mut x, mut y) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    let mut left = sa;
    while left > 0 {
        let n = left.min(1 << 20) as usize;
        if fa.read_exact(&mut x[..n]).is_err() || fb.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] {
            return false;
        }
        left -= n as u64;
    }
    true
}

static PART: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// the existing file at dst, or at one of its "dst (2)", "dst (3)"… names, that is this same song
fn already_there(src: &str, dst: &str) -> Option<String> {
    already_there_as(dst, &|d| same_file(src, d))
}

/// the existing file at dst, or at one of its "dst (2)", "dst (3)"… names, that `same` says is
/// this song
fn already_there_as(dst: &str, same: &dyn Fn(&str) -> bool) -> Option<String> {
    if !paths::exists(dst) {
        return None;
    }
    if same(dst) {
        return Some(dst.to_string());
    }
    let (base, ext) = splitext(dst);
    for k in 2.. {
        let d = format!("{base} ({k}){ext}");
        if !paths::exists(&d) {
            return None;
        }
        if same(&d) {
            return Some(d);
        }
    }
    None
}

/// the file holds exactly these bytes
fn same_bytes(b: &[u8], file: &str) -> bool {
    paths::getsize(file).is_ok_and(|n| n == b.len() as u64) && std::fs::read(paths::longp(file)).is_ok_and(|d| d == b)
}

/// An earlier conversion at dst, or at one of its "dst (2)", "dst (3)"… names: deck-ready and as
/// long as the song (`secs`, within 0.1 s: decoding can trim a lossy file's padding). The names
/// carry the song's place in the set and its file name, so the same length there is this song.
fn converted_there(dst: &str, secs: f64) -> Option<String> {
    if secs <= 0.0 {
        return None;
    }
    let (base, ext) = splitext(dst);
    for k in 1.. {
        let d = if k == 1 { dst.to_string() } else { format!("{base} ({k}){ext}") };
        if !paths::exists(&d) {
            return None;
        }
        if probe(&d).is_some_and(|i| i.secs > 0.0 && (i.secs - secs).abs() <= 0.1 && deck_playable(&d, &i)) {
            return Some(d);
        }
    }
    None
}

/// what `transfer` would do with (src, dst), without doing it: "there" (already there, left
/// alone), "convert" (for older decks, on a stick) or "copy". Looks inside the song only for a stick.
pub fn preview_one(src: &str, dst: &str, usb_format: Option<&str>, small_art: bool) -> &'static str {
    if already_there(src, dst).is_some() {
        return "there";
    }
    // there with its smaller cover (only made when a file of its name is there to compare)
    if small_art && paths::exists(dst) {
        // (as it would be made, without decoding it: a preview stays quick)
        if let Ok(Some(b)) = crate::tagedit::for_decks(src, src, false) {
            if already_there_as(dst, &|d| same_bytes(&b, d)).is_some() {
                return "there";
            }
        }
    }
    let Some(fmt) = usb_format else { return "copy" };
    let ext = splitext(src).1.to_lowercase();
    match probe(src) {
        Some(i) if deck_playable(src, &i) => "copy",
        None if matches!(ext.as_str(), ".mp3" | ".wav" | ".aif" | ".aiff") => "copy",
        i => {
            let to = format!("{}{}", splitext(dst).0, if fmt == "mp3" { ".mp3" } else { ".aiff" });
            if i.is_some_and(|i| converted_there(&to, i.secs).is_some()) {
                "there"
            } else {
                "convert"
            }
        }
    }
}

/// a temporary name next to dst, unique to this copy (finished copies are renamed to dst)
pub fn part_name(dst: &str) -> String {
    let n = PART.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    join(
        dirname(dst),
        &format!(".dubplate-{}-{n}.part", std::process::id()),
    )
}

/// Remove dubplate's own temporary files left in `dir` by a copy that was killed (power cut,
/// window closed mid-copy). Only ".dubplate-<n>-<n>.part" files over an hour old, so a copy
/// still running in another window is never touched.
pub fn clean_stale_parts(dir: &str) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let ours = name
            .strip_prefix(".dubplate-")
            .and_then(|r| r.strip_suffix(".part"))
            .is_some_and(|mid| {
                mid.split('-').count() == 2
                    && mid
                        .split('-')
                        .all(|x| !x.is_empty() && x.bytes().all(|c| c.is_ascii_digit()))
            });
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t < hour_ago);
        if ours && old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// move a finished temporary file to its name - never over an existing file
pub fn finish_part(part: &str, dst: &str) -> std::io::Result<String> {
    let mut target = if paths::exists(dst) {
        unique(dst)
    } else {
        dst.to_string()
    };
    let mut last = None;
    for attempt in 1..=10 {
        match paths::rename_noreplace(part, &target) {
            Ok(()) => {
                // on the stick under its new name before it counts as copied (on FAT32, Linux,
                // the renamed entry reads as an empty file until the file itself is synced)
                let fin = std::path::Path::new(&target);
                paths::sync_path(fin)?;
                if let Some(d) = fin.parent().filter(|d| !d.as_os_str().is_empty()) {
                    rbl_core::durable::sync_dir(d)?;
                }
                return Ok(target);
            }
            // a file with that name appeared a moment ago: never replace it, pick the next name
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => target = unique(dst),
            // Windows: antivirus / indexer still looking at the new file - wait and try again
            Err(e) if paths::transient(&e) => {
                std::thread::sleep(std::time::Duration::from_millis(100 * attempt));
                last = Some(e);
            }
            Err(e) => {
                last = Some(e);
                break;
            }
        }
    }
    let _ = std::fs::remove_file(part);
    Err(last.unwrap_or_else(|| std::io::Error::other("couldn't finish the copy")))
}

/// -> (copied | skipped | error, final destination, message). Never overwrites.
/// The copy is written to a temporary file and only renamed once it's complete and on the
/// disk, so an interrupted copy (full stick, pulled out, closed window) never leaves a
/// broken file under the song's name.
pub fn copy_one(src: &str, dst: &str) -> (&'static str, String, String) {
    copy_one_as(src, dst, false)
}

/// copy_one, with the song's cover art made small for older decks when `small_art` (the song in
/// the library stays as it is)
pub fn copy_one_as(src: &str, dst: &str, small_art: bool) -> (&'static str, String, String) {
    let mut part = String::new();
    // the song as it goes on the stick, when its cover is made smaller (None: as it is)
    let small = if small_art { crate::tagedit::for_decks(src, src, true).ok().flatten() } else { None };
    let mut go = || -> std::io::Result<(&'static str, String, String)> {
        std::fs::create_dir_all(dirname(dst))?;
        // already there, maybe as "x (2)" from an earlier run? then nothing to do (as it is, or
        // with its smaller cover)
        if let Some(same) = already_there_as(dst, &|d| same_file(src, d) || small.as_ref().is_some_and(|b| same_bytes(b, d))) {
            return Ok(("skipped", same, "already there".into()));
        }
        let dst = dst.to_string();
        let mut fi = std::fs::File::open(src)?;
        part = part_name(&dst);
        let mut fo = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)?;
        match &small {
            Some(b) => fo.write_all(b)?,
            None => {
                std::io::copy(&mut fi, &mut fo)?;
            }
        }
        fo.flush()?;
        fo.sync_all()?; // really on the stick before it counts as copied
        drop(fo);
        let fin = finish_part(&part, &dst)?;
        part.clear();
        // the song's own date, set on the finished file (a backdated temp file would look
        // like a leftover to clean_stale_parts)
        if let Ok(m) = fi.metadata().and_then(|m| m.modified()) {
            if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&fin) {
                let _ = f.set_modified(m); // FAT32 sticks may refuse; the music is copied fine
            }
        }
        Ok(("copied", fin, String::new()))
    };
    let r = go();
    if !part.is_empty() {
        let _ = std::fs::remove_file(&part);
    }
    r.unwrap_or_else(|e| ("error", dst.to_string(), crate::rekordbox::plain_or_cleaned(&e.to_string())))
}

// ---------------------------------------------------------------------------- USB sticks for CDJs / XDJs

/// What every Pioneer/AlphaTheta deck with a USB port plays (CDJ-900/2000, XDJ-1000 MK1 and newer).
/// FLAC/ALAC only arrived with the Nexus 2 generation; Opus/Ogg/WMA never. Hi-res (>48 kHz) isn't safe.
fn deck_safe(codec: &str, ext: &str) -> bool {
    match codec {
        "mp3" => ext == "mp3",
        "aac" => matches!(ext, "m4a" | "mp4" | "aac"),
        "pcm_s16le" | "pcm_s24le" => ext == "wav",
        "pcm_s16be" | "pcm_s24be" => matches!(ext, "aif" | "aiff"),
        _ => false,
    }
}

#[derive(Debug, Clone)]
pub struct Probe {
    pub codec: String,
    pub rate: u32,
    pub bits: u32,
    /// the length in seconds, 0 when ffprobe doesn't say
    pub secs: f64,
}

fn find_tool(name: &str) -> Option<String> {
    let exe = if WINDOWS {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    // on a Mac, Homebrew's and MacPorts' folders too: a program opened from Finder may not have them
    let mac = ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"].map(std::path::PathBuf::from);
    let extra: &[std::path::PathBuf] = if cfg!(target_os = "macos") { &mac } else { &[] };
    for d in std::env::split_paths(&path).chain(extra.iter().cloned()) {
        let p = d.join(&exe);
        if p.is_file() {
            return Some(p.to_string_lossy().into_owned());
        }
    }
    if WINDOWS {
        // where `winget install Gyan.FFmpeg` puts it
        let la = std::env::var("LOCALAPPDATA").unwrap_or_default();
        let link = join(
            &join(&join(&la, "Microsoft"), "WinGet"),
            &format!("Links\\{exe}"),
        );
        if paths::isfile(&link) {
            return Some(link);
        }
        let pkgs = join(&la, "Microsoft\\WinGet\\Packages");
        if let Ok(rd) = std::fs::read_dir(&pkgs) {
            for p in rd
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("Gyan.FFmpeg"))
            {
                if let Ok(inner) = std::fs::read_dir(p.path()) {
                    for i in inner.flatten() {
                        let cand = i.path().join("bin").join(&exe);
                        if cand.is_file() {
                            return Some(cand.to_string_lossy().into_owned());
                        }
                    }
                }
            }
        }
    }
    None
}

pub fn ffmpeg_path() -> (Option<String>, Option<String>) {
    (find_tool("ffmpeg"), find_tool("ffprobe"))
}

pub fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window per file
    }
    cmd
}

pub fn probe(src: &str) -> Option<Probe> {
    let ffprobe = ffmpeg_path().1?;
    let out = quiet(Command::new(ffprobe).args([
        "-v",
        "error",
        "-select_streams",
        "a:0",
        "-show_entries",
        "stream=codec_name,sample_rate,bits_per_raw_sample,bits_per_sample:format=duration",
        "-of",
        "json",
    ]))
    .arg(format!("file:{}", longp(src)))
    .output()
    .ok()?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let s = v.get("streams")?.get(0)?;
    let num = |k: &str| {
        s.get(k).and_then(|x| {
            x.as_str()
                .and_then(|t| t.parse().ok())
                .or(x.as_u64().map(|n| n as u32))
        })
    };
    Some(Probe {
        codec: s
            .get("codec_name")
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string(),
        rate: num("sample_rate").unwrap_or(0),
        bits: num("bits_per_raw_sample")
            .filter(|b| *b > 0)
            .or_else(|| num("bits_per_sample"))
            .unwrap_or(0),
        secs: v
            .get("format")
            .and_then(|f| f.get("duration"))
            .and_then(|d| d.as_str())
            .and_then(|d| d.parse::<f64>().ok())
            .filter(|d| d.is_finite() && *d > 0.0)
            .unwrap_or(0.0),
    })
}

pub fn deck_playable(src: &str, info: &Probe) -> bool {
    let ext = splitext(src).1.to_lowercase();
    deck_safe(&info.codec, ext.trim_start_matches('.'))
        && matches!(info.rate, 44100 | 48000)
        && matches!(info.bits, 0 | 16 | 24)
}

/// deck-ready copy of src at dst (extension decided here). Never overwrites, never touches src.
/// the most useful line of ffmpeg's complaint, without its internal "[codec @ 0x5fe1…]" prefixes
pub(crate) fn ffmpeg_reason(stderr: &str) -> String {
    static PREFIX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\[[^\]]*\]\s*").unwrap());
    let lines: Vec<String> = stderr
        .lines()
        .map(|l| PREFIX.replace(l.trim(), "").trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    // the first line usually says what's wrong; later ones are "Task finished with error…"
    let best = lines
        .iter()
        .find(|l| !l.starts_with("Task finished") && !l.starts_with("Conversion failed"))
        .or(lines.first());
    let r: String = best
        .map(String::as_str)
        .unwrap_or("unknown error")
        .chars()
        .take(200)
        .collect();
    r
}

#[cfg(test)]
pub fn tests_reason(e: &str) -> String {
    ffmpeg_reason(e)
}

/// message for a file copied to a USB without being checked (no ffprobe)
pub const UNCHECKED: &str = "unchecked";

pub fn convert_one(src: &str, dst: &str, fmt: &str, small_art: bool) -> (&'static str, String, String) {
    let info = probe(src);
    if let Some(i) = &info {
        if deck_playable(src, i) {
            return copy_one_as(src, dst, small_art);
        }
    }
    let ffmpeg = ffmpeg_path().0;
    let ext = splitext(src).1.to_lowercase();
    if info.is_none() && matches!(ext.as_str(), ".mp3" | ".wav" | ".aif" | ".aiff") {
        // couldn't look inside (no ffprobe): these formats play on every deck as long as they're
        // ordinary 44.1/48 kHz files - copy them, and say they weren't checked
        let (st, fin, msg) = copy_one_as(src, dst, small_art);
        return (
            st,
            fin,
            if st == "copied" {
                UNCHECKED.into()
            } else {
                msg
            },
        );
    }
    let Some(ffmpeg) = ffmpeg else {
        return (
            "error",
            dst.into(),
            "this file needs converting for the decks, but ffmpeg isn't installed".into(),
        );
    };
    let dst = format!(
        "{}{}",
        splitext(dst).0,
        if fmt == "mp3" { ".mp3" } else { ".aiff" }
    );
    if let Err(e) = std::fs::create_dir_all(dirname(&dst)) {
        return ("error", dst, e.to_string());
    }
    // converted on an earlier run that dubplate doesn't remember (another computer)?
    if let Some(same) = info.as_ref().and_then(|i| converted_there(&dst, i.secs)) {
        return ("skipped", same, "already there".into());
    }
    let rate = info
        .as_ref()
        .map(|i| i.rate)
        .filter(|r| *r > 0)
        .unwrap_or(44100);
    let rate = if matches!(rate, 44100 | 48000) {
        rate
    } else if rate.is_multiple_of(48000) {
        48000
    } else {
        44100
    };
    let codec: Vec<&str> = if fmt == "mp3" {
        vec![
            "-c:a",
            "libmp3lame",
            "-b:a",
            "320k",
            "-id3v2_version",
            "3",
            "-f",
            "mp3",
        ]
    } else {
        let pcm = if info.as_ref().map(|i| i.bits).unwrap_or(16) > 16 {
            "pcm_s24be"
        } else {
            "pcm_s16be"
        };
        vec!["-c:a", pcm, "-write_id3v2", "1", "-f", "aiff"]
    };
    let part = part_name(&dst);
    let mut last_err = String::new();
    let mut ok = false;
    for art in [
        &[
            "-map",
            "0:v:0?",
            "-c:v",
            "copy",
            "-disposition:v",
            "attached_pic",
        ][..],
        &[][..],
    ] {
        // second try without cover art
        let out = quiet(Command::new(&ffmpeg).args(["-v", "error", "-nostdin", "-y", "-i"]))
            .arg(format!("file:{}", longp(src)))
            .args(["-map", "0:a:0"])
            .args(art)
            .args(["-ar", &rate.to_string(), "-ac", "2", "-map_metadata", "0"])
            .args(&codec)
            .arg(format!("file:{}", longp(&part)))
            .output();
        match out {
            Ok(o) if o.status.success() => {
                ok = true;
                break;
            }
            Ok(o) => last_err = ffmpeg_reason(&String::from_utf8_lossy(&o.stderr)),
            Err(e) => last_err = e.to_string(),
        }
    }
    if !ok {
        let _ = std::fs::remove_file(&part);
        return ("error", dst, format!("couldn't convert it - the file may be damaged or not really audio (ffmpeg: {last_err})"));
    }
    // its cover made small for older decks (ffmpeg carried the song's own over)
    if small_art {
        if let Ok(Some(b)) = crate::tagedit::for_decks(&part, &dst, true) {
            if let Err(e) = std::fs::write(&part, b) {
                let _ = std::fs::remove_file(&part);
                return ("error", dst, crate::rekordbox::plain_or_cleaned(&format!("couldn't write the file ({e})")));
            }
        }
    }
    // really on the stick before it counts as copied (syncing needs a writable handle on Windows)
    if let Err(e) = std::fs::OpenOptions::new()
        .write(true)
        .open(&part)
        .and_then(|f| f.sync_all())
    {
        let _ = std::fs::remove_file(&part);
        return (
            "error",
            dst,
            crate::rekordbox::plain_or_cleaned(&format!("couldn't finish writing the file ({e})")),
        );
    }
    match finish_part(&part, &dst) {
        Ok(fin) => {
            let from = info.map(|i| i.codec).unwrap_or_else(|| "?".into());
            ("converted", fin, format!("{from} → {}", fmt.to_uppercase()))
        }
        Err(e) => ("error", dst, crate::rekordbox::plain_or_cleaned(&e.to_string())),
    }
}

pub fn usb_folder(dest: &str, name: &str) -> String {
    let n = safe(name.trim());
    let n = n.trim_matches(|c| c == '.' || c == ' ');
    let n: String = if n.is_empty() {
        // a stick made by songcopy (dubplate's old name) keeps its folder, so a re-run
        // doesn't split the set across two folders
        if paths::isdir(&join(dest, "songcopy")) {
            "songcopy".into()
        } else {
            "dubplate".into()
        }
    } else {
        // cut, then trimmed again: the cut can end it in a space or dot, which Windows drops
        n.chars().take(80).collect::<String>().trim_end_matches(['.', ' ']).to_string()
    };
    join(dest, &n)
}

/// bytes needed; FLAC -> AIFF is roughly 1.7x, lossy -> AIFF a lot more
pub fn estimate_size(plan: &[(String, String)], usb_format: Option<&str>) -> u64 {
    plan.iter()
        .map(|(s, _)| {
            let size = paths::getsize(s).unwrap_or(0) as f64;
            let ext = splitext(s).1.to_lowercase();
            let f = match (usb_format, ext.as_str()) {
                (Some("aiff"), ".flac" | ".alac" | ".ape" | ".wv") => 1.8,
                (Some("aiff"), ".opus" | ".ogg" | ".wma") => 10.0,
                _ => 1.0,
            };
            (size * f) as u64
        })
        .sum()
}

// ---------------------------------------------------------------------------- remembering what was copied

/// What dubplate copied to each destination, so a re-run of the same list (after you've added the
/// missing songs to your library) only offers what's still to do. Kept in dubplate's own folder -
/// nothing extra is written into the destination. A song counts as copied only while its copy exists.
/// Same file as the Python version: copied.json = {destination: {source: copy}}.
pub struct Ledger;

static LEDGER_LOCK: Mutex<()> = Mutex::new(());

impl Ledger {
    fn file() -> String {
        paths::data_file("copied.json")
    }

    fn key(dest: &str) -> String {
        normcase(&paths::abspath(&paths::expanduser(dest)))
    }

    fn load() -> HashMap<String, HashMap<String, String>> {
        std::fs::read_to_string(Self::file())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// everything remembered: {destination: {source: copy}}
    pub fn all() -> HashMap<String, HashMap<String, String>> {
        let _g = LEDGER_LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        Self::load()
    }

    pub fn record(dest: &str, pairs: &[(String, String)]) {
        if pairs.is_empty() {
            return;
        }
        let _g = LEDGER_LOCK.lock().unwrap();
        let mut d = Self::load();
        let m = d.entry(Self::key(dest)).or_default();
        // a copy made now under a name an older copy had (that one was deleted since): the
        // older record goes, so a copy never has two songs it came from
        let new_copies: HashSet<String> = pairs.iter().map(|(_, t)| normcase(t)).collect();
        let new_srcs: HashSet<&String> = pairs.iter().map(|(s, _)| s).collect();
        m.retain(|s, t| new_srcs.contains(s) || !new_copies.contains(&normcase(t)));
        for (s, t) in pairs {
            m.insert(s.clone(), t.clone());
        }
        if let Ok(j) = serde_json::to_vec(&d) {
            let _ = paths::write_atomic(&Self::file(), &j);
            LEDGER_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// -> {source: copy} for the sources already copied to dest (and still there)
    pub fn copied(dest: &str, srcs: &[String]) -> HashMap<String, String> {
        Self::copied_in(dest, None, srcs)
    }

    /// -> every copy of `src` dubplate made that's still there (the song panel's "where it is"),
    /// in path order
    pub fn where_is(src: &str) -> Vec<String> {
        let mut out: Vec<String> = Self::load().into_values().filter_map(|m| m.get(src).filter(|c| paths::exists(c)).cloned()).collect();
        out.sort();
        out.dedup();
        out
    }

    /// for a USB playlist folder: its own memory, plus what dubplate 2.1.0 recorded under the
    /// whole stick for songs that went into this folder
    pub fn copied_usb(stick: &str, folder: &str, srcs: &[String]) -> HashMap<String, String> {
        Self::copied_in(folder, Some(stick), srcs)
    }

    fn copied_in(dest: &str, legacy: Option<&str>, srcs: &[String]) -> HashMap<String, String> {
        let mut out = HashMap::new();
        if dest.trim().is_empty() {
            return out;
        }
        let dest = paths::abspath(&paths::expanduser(dest));
        let all = Self::load();
        let m = all.get(&Self::key(&dest));
        let old = legacy.and_then(|l| all.get(&Self::key(&paths::abspath(&paths::expanduser(l)))));
        let inside = format!("{}{SEP}", normcase(&dest));
        for s in srcs {
            let mut recorded = m.and_then(|m| m.get(s));
            if recorded.is_none_or(|d| !paths::exists(d)) {
                recorded = old
                    .and_then(|o| o.get(s))
                    .filter(|d| normcase(d).starts_with(&inside));
            }
            if let Some(d) = recorded.filter(|d| paths::exists(d)) {
                out.insert(s.clone(), d.clone());
                continue;
            }
            // copied before dubplate kept a record (or by hand): the same file right in dest
            let d = join(&dest, &safe(basename(s)));
            if same_file(s, &d) {
                out.insert(s.clone(), d);
            }
        }
        out
    }

    /// The folder `from` was renamed `to` (in dubplate's folder browser): what was copied into it,
    /// or into folders in it, is remembered at the new name. `to` wasn't there before the rename,
    /// so anything once remembered there is forgotten (a folder of that name since deleted).
    pub fn moved(from: &str, to: &str) {
        if normcase(from) == normcase(to) {
            return; // only the case changed, where case doesn't count: every path still works
        }
        let _g = LEDGER_LOCK.lock().unwrap();
        let mut d = Self::load();
        if d.is_empty() {
            return;
        }
        let re = |p: &str| crate::folders::under(p, from).map(|rest| format!("{to}{rest}"));
        let gone = |p: &str| crate::folders::under(p, to).is_some();
        let mut out: HashMap<String, HashMap<String, String>> = HashMap::with_capacity(d.len());
        for (k, m) in d.drain() {
            if gone(&k) {
                continue;
            }
            let m: HashMap<String, String> = m
                .into_iter()
                .filter(|(_, c)| !gone(c))
                .map(|(s, c)| (s, re(&c).unwrap_or(c)))
                .collect();
            let k = re(&k).map_or(k, |n| Self::key(&n));
            out.entry(k).or_default().extend(m);
        }
        if let Ok(j) = serde_json::to_vec(&out) {
            let _ = paths::write_atomic(&Self::file(), &j);
            LEDGER_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// which version of the record this is: changes when dubplate records a copy, and when the
    /// file changes otherwise (restored from a saved file)
    pub fn stamp() -> LedgerStamp {
        let m = std::fs::metadata(paths::longp(&Self::file())).ok();
        let t = m.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
        (LEDGER_GEN.load(std::sync::atomic::Ordering::SeqCst), m.map_or(0, |m| m.len()), t)
    }

    /// every copy dubplate made, wherever it is: {normcase(copy): the song it was copied from}
    pub fn copies() -> CopyMap {
        static MEMO: Mutex<Option<(LedgerStamp, CopyMap)>> = Mutex::new(None);
        let now = Self::stamp();
        let mut memo = MEMO.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, m)) = memo.as_ref().filter(|(st, _)| *st == now) {
            return m.clone();
        }
        let mut by_copy: HashMap<String, Vec<String>> = HashMap::new();
        for (src, copy) in Self::all().into_values().flatten() {
            if normcase(&src) != normcase(&copy) {
                by_copy.entry(normcase(&copy)).or_default().push(src);
            }
        }
        let mut m = HashMap::new();
        for (copy, mut srcs) in by_copy {
            srcs.sort();
            srcs.dedup();
            // recorded for more than one song (by a dubplate before 1.0.0-rc.3, when an older
            // copy was deleted and another song copied under its name): the one the copy is
            // still the size of, if only one is; else it's no one's copy
            if srcs.len() > 1 {
                let size = paths::getsize(&copy).ok();
                srcs.retain(|s| size.is_some() && paths::getsize(s).ok() == size);
            }
            if let [src] = &srcs[..] {
                m.insert(copy, src.clone());
            }
        }
        let m = Arc::new(m);
        *memo = Some((now, m.clone()));
        m
    }

    /// the songs a copy dubplate made was copied from, nearest first (a copy of a copy: its
    /// source, then that one's); empty when it isn't one of dubplate's copies
    pub fn sources(copies: &HashMap<String, String>, path: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut at = normcase(path);
        while let Some(src) = copies.get(&at) {
            if out.len() >= 8 || normcase(src) == normcase(path) || out.iter().any(|o| normcase(o) == normcase(src)) {
                break; // (a loop: a song copied back over where it came from)
            }
            out.push(src.clone());
            at = normcase(src);
        }
        out
    }

    /// the original song of a copy dubplate made: the song it came from (for a copy of a copy,
    /// the first one), or the nearest copy of it that still exists. None for a song dubplate didn't copy, and for a
    /// copy whose original is gone (that copy is the song now)
    pub fn original(path: &str) -> Option<String> {
        let copies = Self::copies();
        let chain = Self::sources(&copies, path);
        chain.iter().rev().find(|s| paths::exists(s)).cloned()
    }
}

/// {normcase(copy): the song it was copied from} (`Ledger::copies`)
pub type CopyMap = Arc<HashMap<String, String>>;

/// which version of the record of copies this is (`Ledger::stamp`)
pub type LedgerStamp = (u64, u64, u128);

static LEDGER_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Default, Serialize, Clone)]
pub struct Transfer {
    pub copied: usize,
    pub converted: usize,
    pub skipped: usize,
    /// copied to a USB without being checked (no ffprobe): WAV/AIFF the decks might not play
    pub unchecked: usize,
    pub errors: Vec<CopyError>,
    pub done: Vec<String>,
    #[serde(skip)]
    pub pairs: Vec<(String, String)>,
    /// the files this copy made (copied or converted, not those already there): an undo's list
    #[serde(skip)]
    pub made: Vec<String>,
}

#[derive(Serialize, Clone)]
pub struct CopyError {
    pub src: String,
    pub msg: String,
}

/// copy (or for a USB, copy/convert) every (src, dst). Saves to the memory as it goes,
/// so an interrupted copy still counts.
pub fn transfer(
    plan: &[(String, String)],
    dest_key: &str,
    usb_format: Option<&str>,
    small_art: bool,
    mut on_progress: impl FnMut(usize, &str),
) -> Transfer {
    let mut r = Transfer::default();
    let mut saved = 0;
    let dirs: HashSet<&str> = plan.iter().map(|(_, d)| dirname(d)).collect();
    for d in dirs {
        clean_stale_parts(d);
    }
    for (k, (s, d)) in plan.iter().enumerate() {
        on_progress(k + 1, s);
        let (st, fin, msg) = match usb_format {
            Some(f) => convert_one(s, d, f, small_art),
            None => copy_one_as(s, d, small_art),
        };
        match st {
            "error" => {
                r.errors.push(CopyError {
                    src: s.clone(),
                    msg,
                });
                continue;
            }
            "copied" => {
                r.copied += 1;
                if msg == UNCHECKED {
                    r.unchecked += 1;
                }
            }
            "converted" => r.converted += 1,
            _ => r.skipped += 1,
        }
        if st != "skipped" {
            r.made.push(fin.clone());
        }
        r.done.push(fin.clone());
        r.pairs.push((s.clone(), fin));
        if r.pairs.len() - saved >= 20 {
            Ledger::record(dest_key, &r.pairs[saved..]);
            saved = r.pairs.len();
        }
    }
    Ledger::record(dest_key, &r.pairs[saved..]);
    r
}

/// a cell a spreadsheet won't run as a formula: one that starts with = + - @ (or a tab or a
/// carriage return) gets a ' in front, as OWASP's CSV injection advice has it
pub fn csv_cell(s: &str) -> std::borrow::Cow<'_, str> {
    if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{s}").into()
    } else {
        s.into()
    }
}

pub fn write_missing_csv(path: &str, results: &[MatchResult]) -> std::io::Result<()> {
    let mut w = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_path(path)?;
    w.write_record(["Row", "Song", "Problem", "Closest thing in your library"])?;
    for r in results {
        let row = match &r.row {
            serde_json::Value::Null => String::new(),
            serde_json::Value::String(s) => s.clone(),
            v => v.to_string(),
        };
        match r.status.as_str() {
            "missing" => {
                let s = r
                    .suggestions
                    .first()
                    .map(|s| s.rel.clone())
                    .unwrap_or_default();
                w.write_record([&csv_cell(&row), &csv_cell(&r.label), "not found in library", &csv_cell(&s)])?;
            }
            "version" => {
                let s = r.file.as_ref().map(|f| f.rel.clone()).unwrap_or_default();
                w.write_record([
                    &csv_cell(&row),
                    &csv_cell(&r.label),
                    "only a different version in library",
                    &csv_cell(&s),
                ])?;
            }
            _ => {}
        }
    }
    w.flush()
}
