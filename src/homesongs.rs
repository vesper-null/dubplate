// dubplate - copy a list of songs out of a music library
// Copyright (C) 2026 vesper-null
// SPDX-License-Identifier: AGPL-3.0-or-later
// This program is free software under the GNU Affero General Public License v3 or later; see LICENSE.

//! Sticks anywhere (docs/settings.html#home-and-guests). A guest makes a stick with the home's
//! analysis of each song: its beat grid, key, waveforms and the DJ apps' cue points, as the home
//! makes them for its own sticks. So a stick comes out the same whichever computer made it, and
//! a song keeps its id on the stick (crate::home::song_key): the same stick goes into both.
//!
//! A song the guest doesn't have (a laptop away from the music folder) comes from the home: the
//! file itself, or an MP3 320 made there with the converter MP3 sticks get (so the home's
//! analysis is of that very file). Both are kept here for the next stick, as are the home's
//! analyses: away from the home, a guest still makes sticks of what it fetched before.

use crate::home::{self, Fail};
use crate::paths::{self, join};
use rbl_export::{CompatibilityFormat, SourceTrack};
use serde_json::{json, Map, Value};
use std::path::Path;

/// how much of the home's songs a guest keeps (the ones used longest ago go first)
const KEEP_BYTES: u64 = 20 << 30;

/// the analysis files a stick gets of a song
const ANLZ: [&str; 3] = ["DAT", "EXT", "2EX"];

fn s<'a>(b: &'a Value, k: &str) -> &'a str {
    b.get(k).and_then(Value::as_str).unwrap_or("")
}

fn convert_name(c: Option<CompatibilityFormat>) -> &'static str {
    match c {
        Some(CompatibilityFormat::Aiff) => "aiff",
        Some(CompatibilityFormat::Mp3) => "mp3",
        Some(CompatibilityFormat::Wav) => "wav",
        None => "none",
    }
}

fn short_hash(parts: &[&[u8]]) -> String {
    let mut h = sha1_smol::Sha1::new();
    for p in parts {
        h.update(p);
        h.update(b"\n");
    }
    h.digest().to_string()[..16].to_string()
}

fn b64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            o.push(if i <= c.len() { T[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    o
}

/// a song's file version at the home: another one means the song changed there
fn file_version(path: &str) -> String {
    let m = std::fs::metadata(paths::longp(path)).ok();
    let t = m.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    format!("{}:{t}", m.map_or(0, |m| m.len()))
}

// ------------------------------------------------------------------------ the home's side

/// at the home: the song a guest names by its place in the music folder (only songs: a guest's
/// key gets nothing else out of it)
fn home_song(token: &str) -> Option<String> {
    home::home_path(token).filter(|p| paths::isfile(p) && paths::is_audio(p))
}

/// A song's analysis as a stick gets it, for a guest's stick: `{song, convert, want, have}`.
/// `want` "mp3": the guest will take the song as an MP3 320 made here (it doesn't have it), so
/// the analysis is of that. Sent in full unless the guest has this one already (`have`).
pub fn serve_track(b: &Value) -> Value {
    let token = s(b, "song");
    let Some(path) = home_song(token) else {
        return json!({"error": "The home doesn't have this song (any more)."});
    };
    let convert = match s(b, "convert") {
        "none" => None,
        c => match crate::rekordbox::parse_convert(c) {
            Some(c) => Some(c),
            None => return json!({"error": "Unknown format."}),
        },
    };
    let mp3 = s(b, "want") == "mp3";
    let conv = if mp3 { Some(CompatibilityFormat::Mp3) } else { convert };
    let prepare = |conv| match std::panic::catch_unwind(|| crate::rekordbox::prepare_one(&path, conv)) {
        Ok(r) => r,
        Err(_) => Err("The home couldn't analyse this file (it may be damaged).".to_string()),
    };
    let decoded = |p: &crate::rekordbox::Prepared| p.track.source_path != Path::new(&path);
    // a file the analyser can't decode goes on as a FLAC copy (made with the home's ffmpeg),
    // converted as the stick converts: that copy, not an MP3, is what the guest gets
    let p = match prepare(conv) {
        Ok(p) if mp3 && decoded(&p) => prepare(convert),
        r => r,
    };
    let p = match p {
        Ok(p) => p,
        Err(e) => return json!({ "error": e }),
    };
    let t = &p.track;
    let form = if decoded(&p) {
        "decoded"
    } else if mp3 && p.converted {
        "mp3"
    } else {
        "original"
    };
    let name = match form {
        "mp3" => format!("{}.mp3", Path::new(&path).file_stem().map_or_else(|| "song".into(), |x| x.to_string_lossy())),
        "decoded" => paths::basename(&t.source_path.to_string_lossy()).to_string(),
        _ => paths::basename(&path).to_string(),
    };
    let mut meta = t.clone();
    meta.analysis.clear();
    meta.source_path = token.into();
    let meta = serde_json::to_value(&meta).unwrap_or(Value::Null);
    let meta_bytes = serde_json::to_vec(&meta).unwrap_or_default();
    let mut parts: Vec<&[u8]> = vec![&meta_bytes];
    for (ext, bytes) in &t.analysis {
        parts.push(ext.as_bytes());
        parts.push(bytes);
    }
    let ver = short_hash(&parts);
    let size = std::fs::metadata(paths::longp(&path)).map_or(0, |m| m.len());
    let mut a = json!({"ver": ver, "form": form, "app": p.app, "moved": p.moved, "size": size, "name": name, "file": file_version(&path)});
    if s(b, "have") != ver {
        a["track"] = meta;
        a["anlz"] = Value::Object(t.analysis.iter().map(|(e, b)| (e.clone(), Value::from(b64(b)))).collect());
    }
    a
}

/// a song as a guest takes it (`form`: original | mp3 | decoded, as `serve_track` said): the file
/// to send, opened
pub fn song_file(token: &str, form: &str) -> Result<std::fs::File, String> {
    let path = home_song(token).ok_or("The home doesn't have this song (any more).")?;
    match form {
        "original" => std::fs::File::open(paths::longp(&path)).map_err(|e| e.to_string()),
        "mp3" => crate::rekordbox::converted_file(&path, CompatibilityFormat::Mp3),
        "decoded" => crate::rekordbox::decoded_file(&path),
        _ => Err("Unknown form.".into()),
    }
}

/// what the home knows of songs a guest doesn't have (`{songs: [place in the music folder]}`),
/// to show them in a set: {place: {artist, title, …, facts}}
pub fn serve_songs(b: &Value) -> Value {
    let Some(lib) = home::library() else { return json!({"songs": {}}) };
    let view = lib.view();
    let mut out = Map::new();
    for token in b.get("songs").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).take(5000) {
        let Some(path) = home::home_path(token) else { continue };
        let Some(f) = view.file(&path) else { continue };
        let facts = crate::analysis::facts_of(&path);
        out.insert(
            token.to_string(),
            json!({"rel": f.rel, "name": f.name, "ext": f.ext, "artist": f.artist, "album": f.album, "title": f.title, "size": f.size, "facts": facts}),
        );
    }
    json!({ "songs": out })
}

// ----------------------------------------------------------------------- the guest's side

fn dir() -> String {
    join(&paths::app_dir(), "from-home")
}

/// where a guest keeps the home's analysis of one song, for one kind of stick
fn kept_file(token: &str, convert: &str, want: &str) -> String {
    let h = short_hash(&[token.as_bytes(), convert.as_bytes(), want.as_bytes()]);
    join(&join(&dir(), "analysis"), &format!("{h}.json"))
}

/// where a guest keeps a song from the home, in one form
fn song_dir(token: &str, form: &str) -> String {
    join(&join(&dir(), "songs"), &short_hash(&[token.as_bytes(), form.as_bytes()]))
}

/// Settings → Home and guests, on a guest: songs it doesn't have come as MP3s (smaller)
fn mp3_wanted() -> bool {
    crate::discover::setting_str("home_songs").as_deref() == Some("mp3")
}

/// a song a guest's stick gets with the home's analysis
pub struct FromHome {
    pub track: SourceTrack,
    /// the DJ app whose beat grid and cue points it has (at the home)
    pub app: Option<String>,
    /// an MP3 whose DJ-app times moved a frame (crate::mp3)
    pub moved: bool,
    /// bytes of song fetched from the home for it (0: it was here)
    pub fetched: u64,
}

/// On a guest, what a stick gets of a song in the music folder: the home's analysis, with the
/// song from the home when it isn't here. None: not a guest, or a song outside the music folder
/// (analysed here as always). An error that's `away` with the song here: analyse it here.
pub fn track(path: &str, convert: Option<CompatibilityFormat>) -> Option<Result<FromHome, Fail>> {
    let h = home::guest()?;
    let token = home::song_token(path)?;
    Some(track_of(&h, &token, path, convert))
}

fn track_of(h: &home::Home, token: &str, path: &str, convert: Option<CompatibilityFormat>) -> Result<FromHome, Fail> {
    let here = paths::isfile(path);
    // a song that isn't here comes as an MP3 when the stick takes MP3s (or files as they are, and
    // you'd rather have MP3s from the home); a stick of AIFFs or WAVs gets it from the original
    let want = if !here && (matches!(convert, Some(CompatibilityFormat::Mp3)) || (convert.is_none() && mp3_wanted())) { "mp3" } else { "original" };
    let conv = convert_name(convert);
    let kept = kept_file(token, conv, want);
    let old: Option<Value> = std::fs::read(paths::longp(&kept)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let asked = if home::away() {
        Err(Fail { msg: "the home can't be reached".into(), away: true })
    } else {
        // a song the home hasn't analysed yet may take it a while (Cloudflare stops waiting
        // after 100 s): it goes on analysing, and keeps what it found, so asking again works
        let body = json!({"song": token, "convert": conv, "want": want, "have": old.as_ref().map_or("", |o| s(o, "ver"))});
        let mut tries = 0;
        loop {
            match home::ask_json(h, "/api/home/track", body.clone(), 0) {
                Err(f) if f.msg.starts_with(home::SLOW) && tries < 3 => tries += 1,
                r => break r,
            }
        }
    };
    let a = match asked {
        Ok(a) if a.get("track").is_some() => {
            let _ = std::fs::create_dir_all(paths::longp(&join(&dir(), "analysis")));
            let _ = paths::write_atomic(&kept, &serde_json::to_vec(&a).unwrap_or_default());
            a
        }
        // the same as the one kept here: what the home said about it now, with the kept track
        Ok(a) => {
            let Some(mut o) = old.filter(|o| s(o, "ver") == s(&a, "ver")) else {
                return Err(Fail { msg: "the home's answer was cut short".into(), away: false });
            };
            for k in ["form", "app", "moved", "size", "name", "file"] {
                o[k] = a.get(k).cloned().unwrap_or(Value::Null);
            }
            o
        }
        Err(f) if f.away => old.ok_or(f)?,
        Err(f) => return Err(f),
    };
    let form = s(&a, "form").to_string();
    let (source, fetched) = if form == "original" && here {
        // the home's analysis is of the home's file: this one, if it's the same size
        if std::fs::metadata(paths::longp(path)).map_or(0, |m| m.len()) != a.get("size").and_then(Value::as_u64).unwrap_or(0) {
            return Err(Fail { msg: "this computer's copy isn't the same file as the home's".into(), away: true });
        }
        (path.to_string(), 0)
    } else {
        fetch(h, token, &form, &a)?
    };
    let mut t: SourceTrack = serde_json::from_value(a.get("track").cloned().unwrap_or(Value::Null)).map_err(|e| Fail { msg: format!("the home's analysis can't be read ({e})"), away: false })?;
    for ext in ANLZ {
        let b = crate::server::decode_b64(a.get("anlz").and_then(|x| x.get(ext)).and_then(Value::as_str).unwrap_or(""));
        if b.is_empty() {
            return Err(Fail { msg: "the home's analysis is incomplete".into(), away: false });
        }
        t.analysis.push((ext.to_string(), b));
    }
    crate::rekordbox::as_file(&mut t, &source, form != "original");
    Ok(FromHome { track: t, app: a.get("app").and_then(Value::as_str).map(String::from), moved: a.get("moved").and_then(Value::as_bool).unwrap_or(false), fetched })
}

/// the song as the home sends it (`form`), kept here: fetched unless this version is kept already
fn fetch(h: &home::Home, token: &str, form: &str, a: &Value) -> Result<(String, u64), Fail> {
    let d = song_dir(token, form);
    let name = crate::copy::safe(paths::basename(s(a, "name")));
    let name = if name.is_empty() || name.starts_with('.') { format!("song.{}", if form == "mp3" { "mp3" } else { "flac" }) } else { name };
    let file = join(&d, &name);
    let version = join(&d, ".version");
    let want = s(a, "file");
    let have = std::fs::read_to_string(paths::longp(&version)).unwrap_or_default();
    // (away from the home, whatever version is kept: the analysis kept with it is of that one)
    if paths::isfile(&file) && (have == want || (home::away() && !have.is_empty())) {
        let _ = paths::write_atomic(&version, have.as_bytes()); // used now: kept longer
        return Ok((file, 0));
    }
    if home::away() {
        return Err(Fail { msg: "the song isn't on this computer and the home can't be reached".into(), away: true });
    }
    let path = format!("/api/home/song?song={}&form={form}", encode(token));
    let resp = match home::request(h, "GET", &path, 0).call() {
        Ok(r) => r,
        Err(e) => {
            return Err(match home::failed(h, e) {
                Ok(v) => Fail { msg: home::home_error(&v).unwrap_or_else(|| "the home didn't send the song".into()), away: false },
                Err(f) => f,
            })
        }
    };
    let expect: Option<u64> = resp.header("Content-Length").and_then(|l| l.parse().ok());
    std::fs::create_dir_all(paths::longp(&d)).map_err(|e| Fail { msg: format!("couldn't keep the song here ({e})"), away: false })?;
    // (its own part file: the same song may come twice at once, for two sticks)
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let part = join(&d, &format!(".part-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let n = (|| -> std::io::Result<u64> {
        let mut out = std::fs::File::create(paths::longp(&part))?;
        let n = std::io::copy(&mut resp.into_reader(), &mut out)?;
        out.sync_all()?;
        Ok(n)
    })();
    let n = match n {
        Ok(n) if expect.is_none_or(|e| e == n) && n > 0 => n,
        r => {
            let _ = std::fs::remove_file(paths::longp(&part));
            let why = r.map_or_else(|e| e.to_string(), |_| "it came cut short".into());
            return Err(Fail { msg: format!("the song didn't come whole from the home ({why})"), away: false });
        }
    };
    std::fs::rename(paths::longp(&part), paths::longp(&file)).map_err(|e| Fail { msg: format!("couldn't keep the song here ({e})"), away: false })?;
    let _ = paths::write_atomic(&version, want.as_bytes());
    // an older version of it, under another name, goes
    for e in std::fs::read_dir(paths::longp(&d)).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n != name && !n.starts_with('.') {
            let _ = std::fs::remove_file(e.path());
        }
    }
    prune();
    Ok((file, n))
}

/// a song's place in the music folder, as it goes in an address
fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~/:".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// the songs kept from the home: (folder, bytes, last used), most recently used first
fn kept_songs() -> Vec<(String, u64, std::time::SystemTime)> {
    let mut v = Vec::new();
    for e in std::fs::read_dir(paths::longp(&join(&dir(), "songs"))).into_iter().flatten().flatten() {
        let d = e.path().to_string_lossy().into_owned();
        let used = std::fs::metadata(e.path().join(".version")).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        let bytes = std::fs::read_dir(e.path()).into_iter().flatten().flatten().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum();
        v.push((d, bytes, used));
    }
    v.sort_by_key(|x| std::cmp::Reverse(x.2));
    v
}

/// keep at most KEEP_BYTES of songs from the home, but never one used in the last day (a big
/// stick being made needs all its songs until it's written)
fn prune() {
    let day_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
    let mut total = 0u64;
    for (d, bytes, used) in kept_songs() {
        total += bytes;
        if total > KEEP_BYTES && used < day_ago {
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

/// Settings → Home and guests, on a guest: what's kept of the home's songs
pub fn guest_view() -> Value {
    let k = kept_songs();
    json!({"kept": k.iter().map(|x| x.1).sum::<u64>(), "count": k.len(), "mp3": mp3_wanted()})
}

/// forget the songs and analyses kept from the home (they're fetched again when needed)
pub fn clear() -> Result<(), String> {
    for sub in ["songs", "analysis"] {
        match std::fs::remove_dir_all(paths::longp(&join(&dir(), sub))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("Couldn't empty {} ({e}).", join(&dir(), sub))),
            _ => {}
        }
    }
    Ok(())
}

/// On a guest, the songs of a set this computer doesn't have: found at the home (asked), or
/// among those fetched from it before. They show as found, with a note; their BPM, key and
/// loudness go into `facts`.
pub fn fill_missing(results: &mut [crate::library::MatchResult], reqs: &[crate::library::Request], facts: &mut Map<String, Value>) {
    let Some(h) = home::guest() else { return };
    let todo: Vec<(usize, String)> = results
        .iter()
        .zip(reqs)
        .enumerate()
        .filter(|(_, (r, q))| r.file.is_none() && !q.path.trim().is_empty() && !paths::isfile(q.path.trim()))
        .filter_map(|(i, (_, q))| Some((i, home::song_token(q.path.trim())?)))
        .collect();
    if todo.is_empty() {
        return;
    }
    let infos = if home::away() {
        Map::new()
    } else {
        let tokens: Vec<&str> = todo.iter().map(|(_, t)| t.as_str()).collect();
        home::ask_json(&h, "/api/home/songs", json!({ "songs": tokens }), 60).ok().and_then(|a| a.get("songs").and_then(Value::as_object).cloned()).unwrap_or_default()
    };
    for (i, token) in todo {
        let path = reqs[i].path.trim().to_string();
        let file = match infos.get(&token) {
            Some(x) => {
                if let Some(f) = x.get("facts").filter(|f| !f.is_null()) {
                    facts.insert(path.clone(), f.clone());
                }
                let g = |k: &str| s(x, k).to_string();
                crate::library::PubFile { path, rel: g("rel"), name: g("name"), ext: g("ext"), artist: g("artist"), album: g("album"), title: g("title"), size: x.get("size").and_then(Value::as_u64).unwrap_or(0), score: 1.0 }
            }
            // away from the home: one fetched before can still go on a stick
            None => {
                let Some(kept) = ["original", "mp3", "decoded"].iter().find_map(|form| {
                    let d = song_dir(&token, form);
                    std::fs::read_dir(paths::longp(&d)).ok()?.flatten().map(|e| e.path()).find(|p| p.is_file() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
                }) else {
                    continue;
                };
                let d = kept.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                let t = crate::library::file_info(&kept.to_string_lossy(), &d);
                let rel = token.trim_start_matches("dubplate-music:/").to_string();
                crate::library::PubFile { path, rel, name: t.name, ext: t.ext, artist: t.artist, album: t.album, title: t.title, size: t.size, score: 1.0 }
            }
        };
        let r = &mut results[i];
        r.status = "found".into();
        r.file = Some(file);
        r.note = "at the home: it comes from there when it goes on a stick".into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips() {
        for b in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar", &[0u8, 255, 128, 7, 9]] {
            assert_eq!(crate::server::decode_b64(&b64(b)), b);
        }
        assert_eq!(b64(b"foobar"), "Zm9vYmFy");
        assert_eq!(b64(b"fo"), "Zm8=");
    }

    #[test]
    fn places_go_in_an_address() {
        assert_eq!(encode("dubplate-music:/A b/Ç&d.flac"), "dubplate-music:/A%20b/%C3%87%26d.flac");
    }
}
