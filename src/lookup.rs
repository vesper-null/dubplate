//! "Look up" in the tag editor: what MusicBrainz knows about a song (found by its sound through
//! AcoustID, or by its artist and title), or Discogs when MusicBrainz knows nothing, as
//! suggestions for its tags.
//!
//! Nothing is written here. The page shows each release the song is on beside what the song
//! says, the user ticks what to take, and the tag editor writes it. A genre is only ever
//! suggested unticked (puppi3's analyzer and the DJ apps write it), a comment never is, and a
//! title that only adds a mix name ("(Extended Mix)") to the one found is left as it is.
//!
//! What's sent: the song's artist and title, its length, and with an AcoustID key a fingerprint
//! of its first two minutes. Requests say only "dubplate/<version>".

use crate::genres::{base, phrase, Fail, Http};
use crate::paths;
use crate::tagedit::Values;
use crate::text::norm;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

/// the most songs one lookup takes (MusicBrainz answers about one question a second)
pub const MOST: usize = 200;
/// the fields a lookup suggests, in the editor's order
const FIELDS: [&str; 8] = ["title", "artist", "album", "albumartist", "genre", "year", "track", "label"];
/// suggested, but never ticked by dubplate: puppi3's analyzer and the DJ apps write the genre
const UNTICKED: [&str; 1] = ["genre"];
/// how much of a song the fingerprint hears (as AcoustID's own fpcalc does)
const FP_SECS: u64 = 120;
/// releases offered for each song
const OFFER: usize = 5;

/// a lookup being stopped
static STOP: AtomicBool = AtomicBool::new(false);

/// one field the song would change
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Change {
    pub f: &'static str,
    pub old: String,
    pub new: String,
    /// ticked to begin with (never a genre)
    pub tick: bool,
}

/// one release the song is on, as a suggestion
#[derive(Serialize, Clone, Debug, Default)]
pub struct Cand {
    /// "MusicBrainz" or "Discogs"
    pub src: &'static str,
    /// "sound" (AcoustID) or "tags" (artist and title)
    pub by: &'static str,
    /// how sure the place is, 0-100
    pub score: u32,
    /// the release as the page shows it: "Album · 2005 · CD · GB"
    pub what: String,
    /// its page online
    pub url: String,
    pub changes: Vec<Change>,
    /// the MusicBrainz release whose front cover the Cover Art Archive may have ("": none)
    pub art: String,
    #[serde(skip)]
    values: BTreeMap<&'static str, String>,
    /// the release's id there, to ask for its label
    #[serde(skip)]
    id: String,
    #[serde(skip)]
    rank: i64,
    #[serde(skip)]
    year: u32,
}

/// what was found for one song
#[derive(Serialize, Clone, Debug, Default)]
pub struct Song {
    pub path: String,
    pub name: String,
    pub cands: Vec<Cand>,
    /// why nothing was found, when something went wrong
    pub why: String,
    /// it has cover art in its tags already
    pub cover: bool,
}

/// the user's keys (Settings → Look up, and the Discogs token from Settings → Genres)
pub struct Keys {
    pub acoustid: Option<String>,
    pub discogs: Option<String>,
}

pub fn keys() -> Keys {
    Keys { acoustid: crate::discover::setting_str("acoustid_key"), discogs: crate::discover::setting_str("discogs_token") }
}

/// an AcoustID application key, as AcoustID makes them (letters and digits)
pub fn key_ok(k: &str) -> bool {
    (6..=40).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// stop the lookup that's running (the songs looked up so far are kept)
pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
}

/// look up every song (`each` is told which one is next): {songs, stopped} or {error}
pub fn look_all(paths: &[String], keys: &Keys, each: &mut dyn FnMut(usize, &str)) -> Value {
    STOP.store(false, Ordering::SeqCst);
    let mut http = Http::new(&STOP);
    // the labels of a song's first few releases, or just the first one's when there are many songs
    let labels = if paths.len() == 1 { 3 } else { 1 };
    let mut songs: Vec<Song> = Vec::new();
    for (i, p) in paths.iter().enumerate() {
        if STOP.load(Ordering::SeqCst) {
            return json!({"ok": true, "songs": songs, "stopped": true});
        }
        each(i, p);
        match look(&mut http, keys, p, labels) {
            Ok(s) => songs.push(s),
            // a key that isn't accepted: no use asking for the other songs
            Err(e) => return json!({"error": e, "songs": songs}),
        }
        // the place is down or busy (each song already waited about half a minute for it)
        if songs.len() >= 3 && songs[songs.len() - 3..].iter().all(|s| s.cands.is_empty() && unreachable(&s.why)) {
            let why = songs[songs.len() - 1].why.clone();
            return json!({"error": format!("{why}: try again later."), "songs": songs});
        }
    }
    json!({"ok": true, "songs": songs, "stopped": false})
}

/// why a song wasn't found says the place couldn't be reached, or was busy
fn unreachable(why: &str) -> bool {
    why.starts_with("Couldn't reach") || why.ends_with(" is busy")
}

/// look one song up. Err: a key wasn't accepted
fn look(http: &mut Http, keys: &Keys, path: &str, labels: usize) -> Result<Song, String> {
    let mut song = Song { path: path.to_string(), name: paths::basename(path).to_string(), ..Default::default() };
    let now = match crate::tagedit::read(path) {
        Ok(v) => v,
        Err(e) => {
            song.why = e;
            return Ok(song);
        }
    };
    let first = |f: &str| now.get(f).and_then(|v| v.first()).map(|s| s.trim().to_string()).unwrap_or_default();
    let (mut artist, mut title) = (first("artist"), first("title"));
    if title.is_empty() || artist.is_empty() {
        if let Some((a, t)) = from_name(&song.name) {
            if artist.is_empty() {
                artist = a;
            }
            if title.is_empty() {
                title = t;
            }
        }
    }
    let hint = Hint { album: norm(&first("album")), title: norm(&title), secs: length(path) };
    let mut cands = Vec::new();
    let mut why = Vec::new();
    let fail = |e: Fail, why: &mut Vec<String>| match e {
        Fail::Auth(e) => Err(e),
        Fail::Other(e) => {
            why.push(e);
            Ok(())
        }
    };
    if let Some(key) = &keys.acoustid {
        match fingerprint(path) {
            Ok((fp, secs)) => match acoustid(http, key, &fp, hint.secs.unwrap_or(secs)) {
                Ok(v) => cands = from_acoustid(&v, &hint),
                Err(e) => fail(e, &mut why)?,
            },
            Err(e) => why.push(e),
        }
    }
    if cands.is_empty() && !title.is_empty() && !artist.is_empty() {
        let url = base("mb");
        let q = format!("recording:{} AND artist:{}", phrase(&title), phrase(&artist));
        match http.get("mb", &|a| a.get(&format!("{url}/ws/2/recording/")).query("query", &q).query("limit", "10").query("fmt", "json")) {
            Ok(v) => cands = v.map(|v| from_musicbrainz(&v, &hint)).unwrap_or_default(),
            Err(e) => fail(e, &mut why)?,
        }
    }
    if let (true, Some(token)) = (cands.is_empty() && !title.is_empty(), &keys.discogs) {
        match discogs(http, token, &artist, &title, &hint, labels) {
            Ok(c) => cands = c,
            Err(e) => fail(e, &mut why)?,
        }
    }
    cands = pick(cands);
    // of the releases as sure as each other, the one the song already agrees with most first
    let differ = |c: &Cand| changes(&now, &c.values).len();
    cands.sort_by_cached_key(|c| (std::cmp::Reverse(c.rank), differ(c)));
    for c in cands.iter_mut().filter(|c| c.src == "MusicBrainz" && crate::coverart::release_ok(&c.id)) {
        c.art = c.id.clone();
    }
    // labels (and the album's artist) come from the release itself
    for c in cands.iter_mut().filter(|c| c.src == "MusicBrainz" && !c.id.is_empty()).take(labels) {
        let (url, id) = (base("mb"), c.id.clone());
        match http.get("mb", &|a| a.get(&format!("{url}/ws/2/release/{id}")).query("inc", "labels artist-credits").query("fmt", "json")) {
            Ok(Some(r)) => release_details(c, &r),
            Ok(None) => {}
            Err(e) => fail(e, &mut why)?,
        }
    }
    for c in &mut cands {
        c.changes = changes(&now, &c.values);
    }
    if cands.is_empty() {
        song.why = why.into_iter().next().unwrap_or_default();
    }
    song.cands = cands;
    song.cover = crate::library::embedded_cover(path).is_some();
    Ok(song)
}

/// what the song says, to rank what's found
struct Hint {
    /// its album and title (normalised)
    album: String,
    title: String,
    /// its length in seconds
    secs: Option<u64>,
}

/// "01 - Artist - Title.mp3" → (artist, title)
fn from_name(name: &str) -> Option<(String, String)> {
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    let mut parts: Vec<&str> = stem.split(" - ").map(str::trim).collect();
    if parts.len() > 2 && parts[0].chars().all(|c| c.is_ascii_digit()) {
        parts.remove(0);
    }
    match parts.as_slice() {
        [a, t, ..] if !a.is_empty() && !t.is_empty() => Some((a.to_string(), parts[1..].join(" - "))),
        _ => None,
    }
}

/// a song's length in seconds, from its header
fn length(path: &str) -> Option<u64> {
    let f = lofty::read_from_path(paths::longp(path)).ok()?;
    let s = lofty::prelude::AudioFile::properties(&f).duration().as_secs();
    (s > 0).then_some(s)
}

// ---------------------------------------------------------------------------- AcoustID

/// the song's fingerprint as AcoustID takes it, and its length in seconds as the decoder sees it
/// (only what was heard, when it can't tell)
fn fingerprint(path: &str) -> Result<(String, u64), String> {
    let mut stream = rbl_audio::MonoStream::open(std::path::Path::new(&paths::longp(path))).map_err(|e| format!("can't read the audio ({e})"))?;
    let rate = stream.sample_rate();
    let config = rusty_chromaprint::Configuration::preset_test2();
    let mut printer = rusty_chromaprint::Fingerprinter::new(&config);
    printer.start(rate, 1).map_err(|_| "can't read the audio".to_string())?;
    let want = FP_SECS * u64::from(rate);
    let mut heard = 0u64;
    while heard < want {
        let Some((chunk, _)) = stream.next_frames() else { break };
        let take = chunk.len().min(usize::try_from(want - heard).unwrap_or(usize::MAX));
        let pcm: Vec<i16> = chunk[..take].iter().map(|x| (x.clamp(-1.0, 1.0) * 32767.0) as i16).collect();
        printer.consume(&pcm);
        heard += take as u64;
    }
    printer.finish();
    let fp = printer.fingerprint();
    if fp.is_empty() {
        return Err("the song is too short to recognise by its sound".into());
    }
    let packed = rusty_chromaprint::FingerprintCompressor::from(&config).compress(fp);
    let frames = stream.expected_frames().filter(|f| *f >= heard).unwrap_or(heard);
    Ok((base64url(&packed), frames / u64::from(rate.max(1))))
}

/// base64 as Chromaprint writes fingerprints: URL-safe, no padding
fn base64url(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(b.len() * 4 / 3 + 3);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for k in 0..=c.len() {
            out.push(A[(n >> (18 - 6 * k) & 63) as usize] as char);
        }
    }
    out
}

fn acoustid(http: &mut Http, key: &str, fp: &str, secs: u64) -> Result<Value, Fail> {
    let url = base("ac");
    let secs = secs.to_string();
    http.get("ac", &|a| {
        a.get(&format!("{url}/v2/lookup"))
            .query("client", key)
            .query("duration", &secs)
            .query("meta", "recordings releasegroups releases tracks compress")
            .query("fingerprint", fp)
    })
    .map(Option::unwrap_or_default)
}

/// the names in a credit, as written ("A feat. B")
fn credit(v: Option<&Value>) -> String {
    let mut s = String::new();
    for a in v.and_then(Value::as_array).into_iter().flatten() {
        s.push_str(a.get("name").and_then(Value::as_str).unwrap_or(""));
        s.push_str(a.get("joinphrase").and_then(Value::as_str).unwrap_or(""));
    }
    s.trim().to_string()
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("").trim()
}

/// a release found, before it's ranked
struct Found<'a> {
    src: &'static str,
    by: &'static str,
    score: u32,
    id: String,
    url: String,
    title: String,
    artist: String,
    album: String,
    albumartist: String,
    year: u32,
    track: String,
    label: String,
    genre: String,
    /// the format and country, for the page
    format: String,
    country: String,
    /// "Compilation", "DJ-mix", "Live" ...
    kinds: Vec<&'a str>,
    official: Option<bool>,
    /// its length in seconds, when known
    secs: Option<u64>,
}

impl Found<'_> {
    fn cand(self, h: &Hint) -> Cand {
        let mut rank = i64::from(self.score) * 10;
        if !h.album.is_empty() && norm(&self.album) == h.album {
            rank += 500; // the release the song says it's from, even a compilation
        }
        // a DJ's song is best matched to the record it came out on, not a mix CD or a hits album
        if self.kinds.iter().any(|k| ["compilation", "dj-mix", "live", "mixtape/street"].contains(&k.to_ascii_lowercase().as_str())) {
            rank -= 200;
        }
        if norm(&self.albumartist) == "various artists" {
            rank -= 100;
        }
        if self.official == Some(false) {
            rank -= 50;
        }
        if let (Some(a), Some(b)) = (h.secs, self.secs) {
            rank += match a.abs_diff(b) {
                0..=5 => 100,
                6..=30 => 0,
                _ => -150, // another mix
            };
        }
        if !h.title.is_empty() && !self.title.is_empty() && norm(&self.title) != h.title && !h.title.starts_with(&norm(&self.title)) {
            rank -= 100;
        }
        let mut what = vec![if self.album.is_empty() { "(no album)".to_string() } else { self.album.clone() }];
        if !self.albumartist.is_empty() && norm(&self.albumartist) != norm(&self.artist) {
            what.push(format!("by {}", self.albumartist));
        }
        what.extend([(self.year > 0).then(|| self.year.to_string()), Some(self.format), Some(self.country)].into_iter().flatten().filter(|s| !s.is_empty()));
        what.extend(self.kinds.iter().map(|k| k.to_string()));
        let mut values = BTreeMap::new();
        for (f, v) in [
            ("title", self.title),
            ("artist", self.artist),
            ("album", self.album),
            ("albumartist", self.albumartist),
            ("year", if self.year > 0 { self.year.to_string() } else { String::new() }),
            ("track", self.track),
            ("label", self.label),
            ("genre", self.genre),
        ] {
            if let Some(v) = fit(f, &v) {
                values.insert(f, v);
            }
        }
        Cand { src: self.src, by: self.by, score: self.score, what: what.join(" · "), url: self.url, changes: Vec::new(), values, id: self.id, rank, year: self.year, art: String::new() }
    }
}

/// every release of every recording AcoustID matched
fn from_acoustid(v: &Value, h: &Hint) -> Vec<Cand> {
    let mut out = Vec::new();
    for res in v.get("results").and_then(Value::as_array).into_iter().flatten() {
        let score = (res.get("score").and_then(Value::as_f64).unwrap_or(0.0) * 100.0).round() as u32;
        if score < 50 {
            continue;
        }
        for rec in res.get("recordings").and_then(Value::as_array).into_iter().flatten() {
            let (title, artist) = (text(rec, "title"), credit(rec.get("artists")));
            if title.is_empty() {
                continue; // a fingerprint no one linked to a recording yet
            }
            let secs = rec.get("duration").and_then(Value::as_f64).map(|d| d.round() as u64);
            let base = |id: &str| Found {
                src: "MusicBrainz",
                by: "sound",
                score,
                id: id.to_string(),
                url: if id.is_empty() { format!("https://musicbrainz.org/recording/{}", text(rec, "id")) } else { format!("https://musicbrainz.org/release/{id}") },
                title: title.to_string(),
                artist: artist.clone(),
                album: String::new(),
                albumartist: String::new(),
                year: 0,
                track: String::new(),
                label: String::new(),
                genre: String::new(),
                format: String::new(),
                country: String::new(),
                kinds: Vec::new(),
                official: None,
                secs,
            };
            let groups = rec.get("releasegroups").and_then(Value::as_array).cloned().unwrap_or_default();
            if groups.is_empty() {
                out.push(base("").cand(h));
            }
            for g in &groups {
                let mut kinds: Vec<&str> = g.get("secondarytypes").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
                if let Some(t) = g.get("type").and_then(Value::as_str).filter(|t| *t != "Album") {
                    kinds.insert(0, t);
                }
                for rel in g.get("releases").and_then(Value::as_array).into_iter().flatten() {
                    let medium = rel.get("mediums").and_then(Value::as_array).and_then(|m| m.first());
                    let track = medium.and_then(|m| m.get("tracks")).and_then(Value::as_array).and_then(|t| t.first());
                    let mut f = base(text(rel, "id"));
                    f.album = Some(text(rel, "title")).filter(|t| !t.is_empty()).unwrap_or(text(g, "title")).to_string();
                    f.albumartist = credit(rel.get("artists").or(g.get("artists")));
                    f.year = rel.get("date").and_then(|d| d.get("year")).and_then(Value::as_u64).unwrap_or(0) as u32;
                    f.track = track.and_then(|t| t.get("position")).and_then(Value::as_u64).map(|n| n.to_string()).unwrap_or_default();
                    if let Some(t) = track {
                        // the song's name and artist on this release, where it differs
                        if !text(t, "title").is_empty() {
                            f.title = text(t, "title").to_string();
                        }
                        if t.get("artists").is_some() {
                            f.artist = credit(t.get("artists"));
                        }
                    }
                    f.format = medium.map(|m| text(m, "format").to_string()).unwrap_or_default();
                    f.country = text(rel, "country").to_string();
                    f.kinds.clone_from(&kinds);
                    out.push(f.cand(h));
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------- MusicBrainz

/// every release of the recordings a MusicBrainz search found, where it's sure enough
fn from_musicbrainz(v: &Value, h: &Hint) -> Vec<Cand> {
    let mut out = Vec::new();
    for rec in v.get("recordings").and_then(Value::as_array).into_iter().flatten() {
        let score = rec.get("score").and_then(Value::as_u64).unwrap_or(0) as u32;
        if score < 80 {
            continue;
        }
        let (title, artist) = (text(rec, "title"), credit(rec.get("artist-credit")));
        let secs = rec.get("length").and_then(Value::as_u64).map(|ms| (ms + 500) / 1000);
        for rel in rec.get("releases").and_then(Value::as_array).into_iter().flatten() {
            let rg = rel.get("release-group");
            let mut kinds: Vec<&str> = rg.and_then(|g| g.get("secondary-types")).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
            if let Some(t) = rg.and_then(|g| g.get("primary-type")).and_then(Value::as_str).filter(|t| *t != "Album") {
                kinds.insert(0, t);
            }
            let medium = rel.get("media").and_then(Value::as_array).and_then(|m| m.first());
            let track = medium.and_then(|m| m.get("track")).and_then(Value::as_array).and_then(|t| t.first());
            let id = text(rel, "id");
            out.push(
                Found {
                    src: "MusicBrainz",
                    by: "tags",
                    score,
                    id: id.to_string(),
                    url: format!("https://musicbrainz.org/release/{id}"),
                    title: track.map(|t| text(t, "title")).filter(|t| !t.is_empty()).unwrap_or(title).to_string(),
                    artist: artist.clone(),
                    album: text(rel, "title").to_string(),
                    albumartist: credit(rel.get("artist-credit")),
                    year: text(rel, "date").get(..4).and_then(|y| y.parse().ok()).unwrap_or(0),
                    track: track.map(|t| text(t, "number").to_string()).unwrap_or_default(),
                    label: String::new(),
                    genre: String::new(),
                    format: medium.map(|m| text(m, "format").to_string()).unwrap_or_default(),
                    country: text(rel, "country").to_string(),
                    kinds,
                    official: rel.get("status").and_then(Value::as_str).map(|s| s == "Official"),
                    secs,
                }
                .cand(h),
            );
        }
    }
    out
}

/// a MusicBrainz release's label and artist
fn release_details(c: &mut Cand, r: &Value) {
    let label = r
        .get("label-info")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|l| l.get("label").map(|l| text(l, "name")))
        .find(|n| !n.is_empty() && *n != "[no label]");
    if let Some(l) = label {
        c.values.insert("label", l.to_string());
    }
    let by = credit(r.get("artist-credit"));
    if !by.is_empty() {
        c.values.insert("albumartist", by);
    }
    // the release says whether the Cover Art Archive has its front cover
    if r.pointer("/cover-art-archive/front").and_then(Value::as_bool) == Some(false) {
        c.art.clear();
    }
}

// ---------------------------------------------------------------------------- Discogs

/// releases with the song on them, from a Discogs search; the first `details` are opened for the
/// song's own track number and artist
fn discogs(http: &mut Http, token: &str, artist: &str, title: &str, h: &Hint, details: usize) -> Result<Vec<Cand>, Fail> {
    let url = base("dc");
    let auth = format!("Discogs token={token}");
    let v = http.get("dc", &|a| {
        let r = a.get(&format!("{url}/database/search")).set("Authorization", &auth).query("type", "release").query("track", title).query("per_page", "8");
        if artist.is_empty() { r } else { r.query("artist", artist) }
    })?;
    let mut found: Vec<(Cand, String)> = v.map(|v| from_discogs_search(&v, h)).unwrap_or_default();
    for (c, id) in found.iter_mut().take(details) {
        if let Some(r) = http.get("dc", &|a| a.get(&format!("{url}/releases/{id}")).set("Authorization", &auth))? {
            discogs_details(c, &r, title);
        }
    }
    Ok(found.into_iter().map(|(c, _)| c).collect())
}

/// a Discogs artist's name without the " (2)" Discogs adds to tell artists apart, or the "*" of a
/// name variation
fn dc_name(a: &str) -> &str {
    let a = a.trim().trim_end_matches('*');
    let a = match a.rfind(" (") {
        Some(i) if a.ends_with(')') && a[i + 2..a.len() - 1].chars().all(|c| c.is_ascii_digit()) => &a[..i],
        _ => a,
    };
    a.trim_end_matches('*')
}

fn from_discogs_search(v: &Value, h: &Hint) -> Vec<(Cand, String)> {
    let list = |r: &Value, k: &str| r.get(k).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>();
    v.get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let id = r.get("id").and_then(Value::as_u64)?.to_string();
            let (by, album) = text(r, "title").split_once(" - ").unwrap_or(("", text(r, "title")));
            let styles = list(r, "style");
            let f = Found {
                src: "Discogs",
                by: "tags",
                score: 60,
                id: id.clone(),
                url: format!("https://www.discogs.com/release/{id}"),
                title: String::new(),
                artist: String::new(),
                album: album.to_string(),
                albumartist: dc_name(by).to_string(),
                year: r.get("year").and_then(|y| y.as_u64().or_else(|| y.as_str()?.parse().ok())).unwrap_or(0) as u32,
                track: String::new(),
                label: list(r, "label").into_iter().next().unwrap_or_default(),
                genre: styles.into_iter().next().or_else(|| list(r, "genre").into_iter().next()).unwrap_or_default(),
                format: list(r, "format").into_iter().next().unwrap_or_default(),
                country: text(r, "country").to_string(),
                kinds: Vec::new(),
                official: None,
                secs: None,
            };
            Some((f.cand(h), id))
        })
        .collect()
}

/// the song's own line on a Discogs release: its position, name and artist
fn discogs_details(c: &mut Cand, r: &Value, title: &str) {
    let names = |v: Option<&Value>| {
        let mut s = String::new();
        for a in v.and_then(Value::as_array).into_iter().flatten() {
            let n = Some(text(a, "anv")).filter(|n| !n.is_empty()).unwrap_or(text(a, "name"));
            s.push_str(dc_name(n));
            let j = text(a, "join");
            s.push_str(&match j {
                "" => String::new(),
                "," => ", ".into(),
                j => format!(" {j} "),
            });
        }
        s.trim().to_string()
    };
    let want = norm(title);
    let line = r
        .get("tracklist")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|t| t.get("type_").and_then(Value::as_str).is_none_or(|k| k == "track"))
        .find(|t| {
            let n = norm(text(t, "title"));
            !n.is_empty() && (n == want || want.starts_with(&n))
        });
    if let Some(t) = line {
        c.values.insert("title", text(t, "title").to_string());
        if let Some(n) = fit("track", text(t, "position")) {
            c.values.insert("track", n);
        }
        let by = names(t.get("artists"));
        let by = if by.is_empty() { names(r.get("artists")) } else { by };
        if !by.is_empty() {
            c.values.insert("artist", by);
        }
    }
    let rel_by = names(r.get("artists"));
    if !rel_by.is_empty() {
        c.values.insert("albumartist", rel_by);
    }
}

// ---------------------------------------------------------------------------- choosing

/// a value as the tag editor takes it, or none: a CD set's "1-03" is track 3; a side alone ("A",
/// "AA") isn't a track number
fn fit(f: &str, v: &str) -> Option<String> {
    let v = v.trim();
    let v = match (f, v.split_once('-')) {
        ("track", Some((disc, n))) if !disc.is_empty() && disc.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => n.trim_start_matches('0'),
        _ => v,
    };
    (!v.is_empty() && crate::tagedit::check_value(f, v).is_ok()).then(|| v.to_string())
}

/// the best releases first, each one once
fn pick(mut cands: Vec<Cand>) -> Vec<Cand> {
    cands.sort_by(|a, b| b.rank.cmp(&a.rank).then((a.year == 0).cmp(&(b.year == 0))).then(a.year.cmp(&b.year)));
    let mut seen = HashSet::new();
    cands.retain(|c| {
        let v = |f| norm(c.values.get(f).map_or("", String::as_str));
        seen.insert((v("album"), c.year, v("albumartist"), v("track"), v("title")))
    });
    cands.truncate(OFFER);
    cands
}

/// what taking this release would change in the song
fn changes(now: &Values, new: &BTreeMap<&'static str, String>) -> Vec<Change> {
    FIELDS
        .iter()
        .filter_map(|&f| {
            let new = new.get(f)?;
            let old = now.get(f).map(|v| v.join("; ")).unwrap_or_default();
            (!same(f, &old, new)).then(|| Change { f, old, new: new.clone(), tick: !UNTICKED.contains(&f) })
        })
        .collect()
}

/// does the song already say that? A date says its year; "03/12" is track 3; a title that adds
/// its mix name ("Song (Extended Mix)") is the song "Song"
fn same(f: &str, old: &str, new: &str) -> bool {
    let (old, new) = (old.trim(), new.trim());
    if old == new {
        return true;
    }
    match f {
        "year" => old.starts_with(new),
        "track" => {
            let num = |s: &str| s.split('/').next().and_then(|n| n.trim().parse::<u32>().ok());
            num(old).is_some() && num(old) == num(new)
        }
        "title" => old.len() > new.len() && old.get(..new.len()).is_some_and(|s| s.eq_ignore_ascii_case(new)) && [" (", " ["].iter().any(|p| old[new.len()..].starts_with(p)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint() -> Hint {
        Hint { album: String::new(), title: norm("Lower Your Eyelids to Die With the Sun"), secs: Some(637) }
    }

    #[test]
    fn base64_as_chromaprint() {
        assert_eq!(base64url(b""), "");
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(&[0xfb, 0xff, 0xbf]), "-_-_");
    }

    #[test]
    fn values_the_editor_takes() {
        assert_eq!(fit("track", "1-03").as_deref(), Some("3"));
        assert_eq!(fit("track", "A1").as_deref(), Some("A1"));
        assert_eq!(fit("track", " 7 ").as_deref(), Some("7"));
        assert_eq!(fit("track", "AA"), None);
        assert_eq!(fit("track", "CD1-2"), None);
        assert_eq!(fit("year", "0"), None);
        assert_eq!(fit("title", "  "), None);
    }

    #[test]
    fn busy_places() {
        assert!(unreachable("MusicBrainz is busy") && unreachable("Couldn't reach AcoustID: Dns"));
        assert!(!unreachable("") && !unreachable("can't read the audio (x)"));
    }

    #[test]
    fn names_from_the_file_name() {
        assert_eq!(from_name("Darude - Sandstorm.mp3"), Some(("Darude".into(), "Sandstorm".into())));
        assert_eq!(from_name("01 - Darude - Sandstorm (Extended).flac"), Some(("Darude".into(), "Sandstorm (Extended)".into())));
        assert_eq!(from_name("Sandstorm.mp3"), None);
    }

    #[test]
    fn what_counts_as_the_same() {
        assert!(same("year", "2005-01-24", "2005"));
        assert!(!same("year", "2004", "2005"));
        assert!(same("track", "03/12", "3"));
        assert!(!same("track", "A1", "1"));
        assert!(same("track", "A1", "A1"));
        assert!(same("title", "Sandstorm (Original Mix)", "Sandstorm"));
        assert!(same("title", "sandstorm [Extended]", "Sandstorm"));
        assert!(!same("title", "Sandstorm Remix", "Sandstorm"));
        assert!(!same("title", "Sandstorm (Extended Mix)", "Sandstorm (Radio Edit)"));
        assert!(!same("artist", "darude", "Darude"));
    }

    #[test]
    fn genre_is_never_ticked_and_comment_never_suggested() {
        let now: Values = [("genre".to_string(), vec!["Hardstyle".to_string()]), ("comment".to_string(), vec!["8A - Energy 7".to_string()])].into_iter().collect();
        let new: BTreeMap<&'static str, String> = [("genre", "Techno".to_string()), ("title", "Song".to_string()), ("comment", "x".to_string())].into_iter().collect();
        let ch = changes(&now, &new);
        assert_eq!(ch.iter().map(|c| (c.f, c.tick)).collect::<Vec<_>>(), vec![("title", true), ("genre", false)]);
    }

    // trimmed from a real AcoustID answer (meta=recordings releasegroups releases tracks compress)
    const AC: &str = r#"{"status":"ok","results":[{"id":"9ff43b6a","score":0.97,"recordings":[{"artists":[{"id":"x","name":"M83"}],"duration":637.333,"id":"cd2e7c47","title":"Lower Your Eyelids to Die With the Sun",
      "releasegroups":[
       {"artists":[{"id":"va","name":"Various Artists"}],"id":"g1","title":"Donkey Punch","type":"Album","secondarytypes":["Compilation","Soundtrack"],
        "releases":[{"country":"GB","date":{"day":28,"month":7,"year":2008},"id":"r1","medium_count":2,"mediums":[{"format":"CD","position":1,"track_count":16,"tracks":[{"artists":[{"id":"x","name":"M83"}],"id":"t1","position":16}]}],"track_count":23}]},
       {"artists":[{"id":"x","name":"M83"}],"id":"g2","title":"Before the Dawn Heals Us","type":"Album",
        "releases":[{"country":"FR","date":{"year":2005},"id":"r2","mediums":[{"format":"CD","position":1,"tracks":[{"id":"t2","position":15}]}]},
                    {"country":"US","date":{"year":2005},"id":"r3","mediums":[{"format":"CD","position":1,"tracks":[{"id":"t3","position":15}]}]}]}]},
      {"id":"empty"}]},
     {"id":"weak","score":0.2,"recordings":[{"title":"Something else","artists":[{"name":"Nobody"}]}]}]}"#;

    #[test]
    fn acoustid_answer() {
        let v: Value = serde_json::from_str(AC).unwrap();
        let c = pick(from_acoustid(&v, &hint()));
        // the album first (the compilation last), the same release in two countries once
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].values["album"], "Before the Dawn Heals Us");
        assert_eq!(c[0].values["albumartist"], "M83");
        assert_eq!(c[0].values["track"], "15");
        assert_eq!(c[0].values["year"], "2005");
        assert_eq!(c[0].url, "https://musicbrainz.org/release/r2");
        assert_eq!((c[0].by, c[0].score), ("sound", 97));
        assert_eq!(c[1].values["albumartist"], "Various Artists");
        assert!(c[1].what.contains("Compilation"), "{}", c[1].what);
        // the song's own album wins, even a compilation
        let h = Hint { album: norm("Donkey Punch"), ..hint() };
        assert_eq!(pick(from_acoustid(&v, &h))[0].values["album"], "Donkey Punch");
    }

    // shaped as MusicBrainz's recording search answers
    const MB: &str = r#"{"recordings":[
      {"id":"rec1","score":100,"title":"Sandstorm","length":222000,"artist-credit":[{"name":"Darude","artist":{"name":"Darude"}}],
       "releases":[
        {"id":"rel1","title":"Before the Storm","status":"Official","date":"2000-09-01","country":"FI","artist-credit":[{"name":"Darude"}],
         "release-group":{"primary-type":"Album"},"media":[{"position":1,"format":"CD","track":[{"id":"t","number":"3","title":"Sandstorm","length":222000}],"track-count":12,"track-offset":2}]},
        {"id":"rel2","title":"Club Hits 2000","status":"Official","date":"2000","artist-credit":[{"name":"Various Artists"}],
         "release-group":{"primary-type":"Album","secondary-types":["Compilation"]},"media":[{"format":"CD","track":[{"number":"7","title":"Sandstorm"}]}]}]},
      {"id":"rec2","score":40,"title":"Sandstorm (Remix)","releases":[{"id":"rel3","title":"Remixes"}]}]}"#;

    #[test]
    fn musicbrainz_answer() {
        let v: Value = serde_json::from_str(MB).unwrap();
        let h = Hint { album: String::new(), title: norm("Sandstorm (Original Mix)"), secs: Some(223) };
        let c = pick(from_musicbrainz(&v, &h));
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].values["album"], "Before the Storm");
        assert_eq!(c[0].values["track"], "3");
        assert_eq!(c[0].values["year"], "2000");
        assert_eq!(c[0].by, "tags");
        let mut c0 = c[0].clone();
        release_details(&mut c0, &serde_json::from_str(r#"{"label-info":[{"label":{"name":"[no label]"}},{"label":{"name":"Neo"}}],"artist-credit":[{"name":"Darude"}]}"#).unwrap());
        assert_eq!(c0.values["label"], "Neo");
        // the song's own title keeps its mix name; the rest is suggested
        let now: Values = [("title", "Sandstorm (Original Mix)"), ("artist", "Darude"), ("year", "2000-09-01")].iter().map(|(f, v)| (f.to_string(), vec![v.to_string()])).collect();
        let ch = changes(&now, &c0.values);
        assert_eq!(ch.iter().map(|c| c.f).collect::<Vec<_>>(), vec!["album", "albumartist", "track", "label"]);
    }

    #[test]
    fn discogs_answer() {
        let v: Value = serde_json::from_str(r#"{"results":[{"id":123,"title":"Headhunterz* (2) - Scrap Attack","year":"2008","label":["Scantraxx Recordz"],"style":["Hardstyle"],"genre":["Electronic"],"format":["Vinyl","12\""],"country":"Netherlands"}]}"#).unwrap();
        let mut c = from_discogs_search(&v, &hint());
        assert_eq!(c.len(), 1);
        let (c, id) = &mut c[0];
        assert_eq!(id, "123");
        assert_eq!(c.values["albumartist"], "Headhunterz");
        assert_eq!(c.values["label"], "Scantraxx Recordz");
        assert_eq!(c.values["genre"], "Hardstyle");
        discogs_details(c, &serde_json::from_str(r#"{"artists":[{"name":"Headhunterz (2)","join":""}],"tracklist":[{"position":"","type_":"heading","title":"Side A"},{"position":"A1","type_":"track","title":"Scrap Attack"},{"position":"B1","type_":"track","title":"Other","artists":[{"name":"X","join":"&"},{"name":"Y","join":""}]}]}"#).unwrap(), "Scrap Attack (Original Mix)");
        assert_eq!(c.values["track"], "A1");
        assert_eq!(c.values["title"], "Scrap Attack");
        assert_eq!(c.values["artist"], "Headhunterz");
        let now: Values = [("genre".to_string(), vec!["Hardstyle".to_string()])].into_iter().collect();
        assert!(changes(&now, &c.values).iter().all(|c| c.f != "genre"));
    }

    /// a lookup of a real song: DUBPLATE_LOOKTEST=<copy of a song> [DUBPLATE_ACOUSTID=<key>]
    /// cargo test --release lookup_live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn lookup_live() {
        let Ok(p) = std::env::var("DUBPLATE_LOOKTEST") else { return };
        let keys = Keys { acoustid: std::env::var("DUBPLATE_ACOUSTID").ok(), discogs: crate::discover::setting_str("discogs_token") };
        let r = look_all(&[p], &keys, &mut |_, p| eprintln!("looking up {p}"));
        eprintln!("{}", serde_json::to_string_pretty(&r).unwrap());
    }
}
