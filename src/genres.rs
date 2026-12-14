//! Checking songs' genres online, only when the user turns it on (Settings → Genres):
//! MusicBrainz (no account needed), Discogs (with the user's own token) and Last.fm (with the
//! user's own API key). Genres are looked up per artist and per album, kept in dubplate's own
//! folder (genre-check.json) and never written into the songs' files. Only artist and album
//! names are sent.
//!
//! Also what genres are the same ("Psy-Trance", "Psychedelic Trance", "psytrance") and when
//! two genres agree ("Rock" and "gothic rock"), for "songs that fit" and the Library's
//! "genre differs".

use crate::paths::{self, join};
use crate::text::norm;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// where genres are checked: (id, name), in the order their genres are trusted
pub const SOURCES: [(&str, &str); 3] = [("mb", "MusicBrainz"), ("dc", "Discogs"), ("lf", "Last.fm")];

pub(crate) fn source_name(id: &str) -> &'static str {
    match id {
        "lb" => "ListenBrainz",
        "ac" => "AcoustID",
        _ => SOURCES.iter().find(|s| s.0 == id).map_or("?", |s| s.1),
    }
}

// ---------------------------------------------------------------------------- what's a genre

/// genre names that mean the same, by key (see `key`); each becomes the first of its line.
/// Only names that can't mean anything else: "Psychedelic" alone can be rock too, so it's left
/// to the online check.
const SAME: &[&[&str]] = &[
    &["psytrance", "psy", "psychedelictrance"],
    &["goatrance", "goa"],
    &["darkpsytrance", "darkpsy", "darkpsychedelictrance"],
    &["forestpsytrance", "forestpsy"],
    &["progressivepsytrance", "progressivepsy", "progpsy", "progressivepsychedelictrance"],
    &["fullonpsytrance", "fullon", "fullonpsy"],
    &["hitechpsytrance", "hitech", "hitechpsy"],
    &["drumandbass", "dnb", "dandb", "drumnbass"],
    &["randb", "rnb"],
    &["ebm", "electronicbodymusic"],
    &["idm", "intelligentdancemusic"],
];

/// genres close enough that a song tagged with one isn't "tagged wrong" when the other is found
/// online (by key)
const FAMILIES: &[&[&str]] = &[&[
    "psytrance",
    "goatrance",
    "darkpsytrance",
    "forestpsytrance",
    "progressivepsytrance",
    "fullonpsytrance",
    "hitechpsytrance",
    "psychedelic",
]];

/// a genre's key: without case, accents, spaces and dashes, and with names that mean the same
/// made one ("Psy-Trance", "Psychedelic Trance" → "psytrance")
pub fn key(name: &str) -> String {
    Genre::new(name).key
}

/// the MusicBrainz genre list: tags from MusicBrainz and Last.fm only count when they're one of
/// these ("seen live" and "favourites" aren't genres)
static VOCAB: LazyLock<HashSet<String>> = LazyLock::new(|| {
    include_str!("genres.txt").lines().filter(|l| !l.starts_with('#')).map(key).filter(|k| !k.is_empty()).collect()
});

pub fn is_genre(name: &str) -> bool {
    VOCAB.contains(&key(name))
}

/// a genre ready to compare: its key and its words
#[derive(Clone, Debug, PartialEq)]
pub struct Genre {
    pub key: String,
    words: Vec<String>,
}

impl Genre {
    pub fn new(name: &str) -> Genre {
        let n = norm(name);
        let key: String = n.split_whitespace().collect();
        let key = SAME.iter().find(|line| line.contains(&key.as_str())).map_or(key, |line| line[0].to_string());
        Genre { key, words: n.split_whitespace().map(str::to_string).collect() }
    }

    /// whether two genres agree: the same, close (Goa trance and psytrance), or one is the other
    /// said more exactly ("Rock" and "gothic rock", "Psychedelic" and "psychedelic rock")
    pub fn agrees(&self, o: &Genre) -> bool {
        self.is_kind_of(o) || o.is_kind_of(self)
    }

    /// whether this genre is `o`, close to it, or `o` said more exactly ("gothic rock" is a kind
    /// of "Rock"; "Rock" isn't a kind of "gothic rock")
    pub fn is_kind_of(&self, o: &Genre) -> bool {
        let (ka, kb) = (self.key.as_str(), o.key.as_str());
        if ka.is_empty() || kb.is_empty() {
            return false;
        }
        if ka == kb || FAMILIES.iter().any(|f| f.contains(&ka) && f.contains(&kb)) {
            return true;
        }
        let by_words = o.words.len() < self.words.len() && (self.words.ends_with(&o.words) || self.words.starts_with(&o.words));
        // "Psytrance" is a kind of "Trance" as "Psy-Trance" is (but "Trap" isn't a kind of "Rap")
        by_words || (kb.len() >= 4 && ka.len() >= kb.len() + 3 && ka.ends_with(kb))
    }
}

#[cfg(test)]
fn agree(a: &str, b: &str) -> bool {
    Genre::new(a).agrees(&Genre::new(b))
}

// ---------------------------------------------------------------------------- what was found

/// what one place said about an artist or an album
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
struct Found {
    /// its genres, the most telling first; none: it was looked up, and nothing was found
    #[serde(default)]
    g: Vec<String>,
    /// when (seconds since 1970)
    #[serde(default)]
    at: u64,
}

/// everything looked up so far, kept in genre-check.json
#[derive(Serialize, Deserialize, Default)]
pub struct Cache {
    /// by artist (`text::norm` of the name), then by place
    #[serde(default)]
    artists: HashMap<String, HashMap<String, Found>>,
    /// by "artist|album" (both `text::norm`ed), then by place
    #[serde(default)]
    albums: HashMap<String, HashMap<String, Found>>,
    #[serde(skip)]
    loaded: bool,
    /// the file is there but couldn't be read: it's never overwritten then
    #[serde(skip)]
    broken: bool,
}

/// a song's genres found online
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Online {
    /// the genres, the ones most places agree on first, each once (none: looked up, nothing found)
    pub genres: Vec<String>,
    /// the places that had some
    pub from: Vec<&'static str>,
    /// "album" when any came from the song's album, "artist" when all came from its artist
    pub level: &'static str,
    /// the genres, ready to compare
    #[serde(skip)]
    pub keyed: Vec<Genre>,
}

impl Cache {
    pub fn is_empty(&self) -> bool {
        self.artists.is_empty() && self.albums.is_empty()
    }

    /// what was found for a song by `artist` on `album` (both `text::norm`ed): from each place
    /// the album's genres when it had the album, else the artist's. None: never looked up.
    pub fn online(&self, artist: &str, album: &str) -> Option<Online> {
        if artist.is_empty() {
            return None;
        }
        let a = self.artists.get(artist);
        let b = if album.is_empty() { None } else { self.albums.get(&format!("{artist}|{album}")) };
        if a.is_none() && b.is_none() {
            return None;
        }
        let mut out = Online { genres: Vec::new(), from: Vec::new(), level: "artist", keyed: Vec::new() };
        // (genre, name, how many places, best position)
        let mut tally: Vec<(Genre, String, usize, usize)> = Vec::new();
        for (id, name) in SOURCES {
            let (found, on_album) = match (some(b, id), some(a, id)) {
                (Some(f), _) => (f, true),
                (None, Some(f)) => (f, false),
                (None, None) => continue,
            };
            out.from.push(name);
            if on_album {
                out.level = "album";
            }
            for (pos, g) in found.g.iter().enumerate() {
                let k = Genre::new(g);
                match tally.iter_mut().find(|t| t.0.key == k.key) {
                    Some(t) => {
                        t.2 += 1;
                        t.3 = t.3.min(pos);
                    }
                    None => tally.push((k, g.clone(), 1, pos)),
                }
            }
        }
        tally.sort_by_key(|t| (std::cmp::Reverse(t.2), t.3));
        tally.truncate(8);
        (out.keyed, out.genres) = tally.into_iter().map(|t| (t.0, t.1)).unzip();
        Some(out)
    }

    fn entry(&mut self, k: &str, album: bool) -> &mut HashMap<String, Found> {
        if album { self.albums.entry(k.to_string()) } else { self.artists.entry(k.to_string()) }.or_default()
    }

    fn has(&self, k: &str, album: bool, src: &str) -> bool {
        if album { self.albums.get(k) } else { self.artists.get(k) }.is_some_and(|m| m.contains_key(src))
    }
}

/// what one place found, when it found any genres
fn some<'a>(m: Option<&'a HashMap<String, Found>>, id: &str) -> Option<&'a Found> {
    m.and_then(|m| m.get(id)).filter(|f| !f.g.is_empty())
}

/// whether a song's own genres (`mine`, its tag's or its DJ app's) say something else than the
/// ones found online: it has genres, some were found, and none of its agrees with any of those
pub fn differs(mine: &[Genre], online: &Online) -> bool {
    !mine.is_empty() && !online.keyed.is_empty() && !mine.iter().any(|m| online.keyed.iter().any(|o| m.agrees(o)))
}

/// the genres found online for songs, worked out once per album (or artist) while going through
/// the library, and songs' own genres ready to compare, once per tag
#[derive(Default)]
pub struct Memo {
    online: HashMap<String, Option<Online>>,
    tags: HashMap<String, Vec<Genre>>,
}

impl Memo {
    /// as `Cache::online`
    pub fn online(&mut self, c: &Cache, artist: &str, album: &str) -> Option<&Online> {
        if c.is_empty() || artist.is_empty() {
            return None;
        }
        self.online.entry(format!("{artist}|{album}")).or_insert_with(|| c.online(artist, album)).as_ref()
    }

    /// a song's genres found online (as `online`), and whether its own genre tag (`split`
    /// makes the names) says something else (`differs`)
    pub fn song(&mut self, c: &Cache, artist: &str, album: &str, tag: &str, split: impl FnOnce(&str) -> Vec<String>) -> (Option<&Online>, bool) {
        if c.is_empty() || artist.is_empty() {
            return (None, false);
        }
        let o = self.online.entry(format!("{artist}|{album}")).or_insert_with(|| c.online(artist, album)).as_ref();
        let Some(o) = o.filter(|o| !o.keyed.is_empty()) else { return (o, false) };
        if !self.tags.contains_key(tag) {
            let g = split(tag).iter().map(|n| Genre::new(n)).collect();
            self.tags.insert(tag.to_string(), g);
        }
        (Some(o), differs(&self.tags[tag], o))
    }
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);

fn cache_file() -> String {
    join(&paths::app_dir(), "genre-check.json")
}

/// what was found so far. (Take this before the analysis store when both are needed.)
pub fn cache() -> MutexGuard<'static, Cache> {
    let mut c = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if !c.loaded {
        c.loaded = true;
        match std::fs::read(cache_file()) {
            Ok(b) => match serde_json::from_slice::<Cache>(&b) {
                Ok(read) => {
                    c.artists = read.artists;
                    c.albums = read.albums;
                }
                Err(_) => c.broken = true,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => c.broken = true,
        }
    }
    c
}

pub(crate) fn save() {
    let bytes = {
        let c = cache();
        if c.broken {
            return;
        }
        serde_json::to_vec(&*c).ok()
    };
    if let Some(b) = bytes {
        let _ = std::fs::create_dir_all(paths::app_dir());
        let _ = paths::write_atomic(&cache_file(), &b);
    }
}

// ---------------------------------------------------------------------------- settings

/// the places turned on in Settings → Genres, with the user's token or key
pub fn enabled() -> Vec<(&'static str, String)> {
    let mut on = Vec::new();
    if crate::discover::load_settings().get("genre_mb").and_then(Value::as_bool) == Some(true) {
        on.push(("mb", String::new()));
    }
    if let Some(t) = crate::discover::setting_str("discogs_token") {
        on.push(("dc", t));
    }
    if let Some(k) = crate::discover::setting_str("lastfm_key") {
        on.push(("lf", k));
    }
    on
}

/// a Discogs personal access token, as Discogs makes them (letters and numbers)
pub fn token_ok(t: &str) -> bool {
    (20..=80).contains(&t.len()) && t.chars().all(|c| c.is_ascii_alphanumeric())
}

/// a Last.fm API key: 32 hexadecimal digits
pub fn lastfm_key_ok(k: &str) -> bool {
    k.len() == 32 && k.chars().all(|c| c.is_ascii_hexdigit())
}

// ---------------------------------------------------------------------------- asking

/// why a lookup didn't work
#[derive(Debug, PartialEq)]
pub(crate) enum Fail {
    /// the place doesn't accept the user's token or key: no use asking it again
    Auth(String),
    /// this one lookup didn't work
    Other(String),
}

/// each place's address (an environment variable can point one elsewhere, for tests)
pub(crate) fn base(src: &str) -> String {
    let (var, url) = match src {
        "mb" => ("DUBPLATE_MUSICBRAINZ_URL", "https://musicbrainz.org"),
        "lb" => ("DUBPLATE_LISTENBRAINZ_URL", "https://api.listenbrainz.org"),
        "dc" => ("DUBPLATE_DISCOGS_URL", "https://api.discogs.com"),
        "ac" => ("DUBPLATE_ACOUSTID_URL", "https://api.acoustid.org"),
        _ => ("DUBPLATE_LASTFM_URL", "https://ws.audioscrobbler.com"),
    };
    std::env::var(var).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| url.into())
}

/// a name as one exact phrase in a MusicBrainz search
pub(crate) fn phrase(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// an album name without what editions add: "Album (Deluxe Edition)" → "Album"
fn plain_album(s: &str) -> &str {
    let s = s.trim();
    match [" (", " ["].iter().filter_map(|p| s.find(p)).min() {
        Some(i) if i > 0 => &s[..i],
        _ => s,
    }
}

/// when each place may be asked next: one pace for the whole program (the genre check and "songs
/// you don't have" can ask at the same time)
static NEXT_ASK: LazyLock<Mutex<HashMap<&'static str, Instant>>> = LazyLock::new(Default::default);

pub(crate) struct Http {
    agent: ureq::Agent,
    /// set when the job asking is stopped: busy places aren't waited for then
    stop: &'static AtomicBool,
}

impl Http {
    pub(crate) fn new(stop: &'static AtomicBool) -> Http {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(20))
            // MusicBrainz asks every program to say what it is; only its name and version are sent
            .user_agent(&format!("dubplate/{}", env!("CARGO_PKG_VERSION")))
            .build();
        Http { agent, stop }
    }

    /// one request, no sooner than the place allows (MusicBrainz and Discogs: about one a
    /// second; ListenBrainz: 30 in 10 seconds); busy answers are tried again a few times.
    /// None: not found.
    pub(crate) fn get(&mut self, src: &'static str, make: &dyn Fn(&ureq::Agent) -> ureq::Request) -> Result<Option<Value>, Fail> {
        let gap = Duration::from_millis(match src {
            "lf" => 250,
            "lb" | "ac" => 350, // AcoustID: three a second
            _ => 1100,
        });
        for wait in [3, 8, 20, 0] {
            let wait_turn = {
                let mut next = NEXT_ASK.lock().unwrap_or_else(PoisonError::into_inner);
                let now = Instant::now();
                let at = next.get(src).map_or(now, |t| (*t).max(now));
                next.insert(src, at + gap);
                at - now
            };
            std::thread::sleep(wait_turn);
            let (code, body) = match make(&self.agent).call() {
                Ok(r) => match r.into_json::<Value>() {
                    Ok(v) => (200, v),
                    // (a page cut short, or a proxy's): not "nothing found"
                    Err(_) => return Err(Fail::Other(format!("{} sent an answer dubplate couldn't read", source_name(src)))),
                },
                Err(ureq::Error::Status(c, r)) => (c, r.into_json::<Value>().unwrap_or(Value::Null)),
                // only the kind of problem: the error itself names the address, which holds the
                // Last.fm key
                Err(ureq::Error::Transport(t)) => return Err(Fail::Other(format!("Couldn't reach {}: {}", source_name(src), t.kind()))),
            };
            let lf_error = body.get("error").and_then(Value::as_u64);
            let busy = code == 429 || code == 503 || lf_error == Some(29);
            if busy && wait > 0 && !self.stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_secs(wait));
                continue;
            }
            return answer(src, code, body);
        }
        Err(Fail::Other(format!("{} is busy", source_name(src))))
    }
}

/// what an answer means
fn answer(src: &str, code: u16, body: Value) -> Result<Option<Value>, Fail> {
    let name = source_name(src);
    // Last.fm says what went wrong in the answer itself
    match body.get("error").and_then(Value::as_u64) {
        Some(6) => return Ok(None), // no such artist / album
        Some(10 | 26) => return Err(Fail::Auth("Last.fm didn't accept your API key: check it in Settings → Genres.".into())),
        Some(n) if src == "lf" => {
            let msg = body.get("message").and_then(Value::as_str).unwrap_or("");
            return Err(Fail::Other(format!("Last.fm answered error {n} {msg}").trim().to_string()));
        }
        _ => {}
    }
    // AcoustID: {"status": "error", "error": {"code": 4, "message": "invalid API key"}}
    if src == "ac" {
        if let Some(e) = body.get("error").filter(|_| body.get("status").and_then(Value::as_str) == Some("error")) {
            return Err(match e.get("code").and_then(Value::as_u64) {
                Some(4) => Fail::Auth("AcoustID didn't accept your key: check it in Settings → Look up.".into()),
                _ => Fail::Other(format!("AcoustID answered: {}", e.get("message").and_then(Value::as_str).unwrap_or("an error"))),
            });
        }
    }
    match code {
        200 => Ok(Some(body)),
        401 | 403 if src == "dc" => Err(Fail::Auth("Discogs didn't accept your token: check it in Settings → Genres.".into())),
        400 | 404 => Ok(None),
        c => Err(Fail::Other(format!("{name} answered {c}"))),
    }
}

/// MusicBrainz tags that are genres, the most voted first: the ones with two votes or more when
/// there are any (one vote is often one person's guess)
fn mb_tags(v: &Value) -> Vec<String> {
    let mut tags: Vec<(u64, String)> = v
        .get("tags")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| Some((t.get("count")?.as_u64().unwrap_or(0), t.get("name")?.as_str()?.to_string())))
        .filter(|(_, n)| is_genre(n))
        .collect();
    tags.sort_by_key(|t| std::cmp::Reverse(t.0));
    if tags.iter().any(|t| t.0 >= 2) {
        tags.retain(|t| t.0 >= 2);
    }
    dedup(tags.into_iter().map(|t| t.1), 6)
}

/// each genre once (by key), at most `n`
pub(crate) fn dedup(names: impl IntoIterator<Item = String>, n: usize) -> Vec<String> {
    let mut seen = HashSet::new();
    names.into_iter().filter(|g| seen.insert(key(g))).take(n).collect()
}

/// the artist from a MusicBrainz artist search: the first with this very name that it's sure of
pub(crate) fn mb_find_artist<'a>(v: &'a Value, artist: &str) -> Option<&'a Value> {
    let want = norm(artist);
    v.get("artists")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|a| a.get("score").and_then(Value::as_u64).unwrap_or(0) >= 90 && a.get("name").and_then(Value::as_str).is_some_and(|n| norm(n) == want))
}

/// that artist's genres
fn mb_artist(v: &Value, artist: &str) -> Vec<String> {
    mb_find_artist(v, artist).map(mb_tags).unwrap_or_default()
}

/// a MusicBrainz artist search for this name
pub(crate) fn mb_artist_search(http: &mut Http, artist: &str) -> Result<Option<Value>, Fail> {
    let url = base("mb");
    http.get("mb", &|a| a.get(&format!("{url}/ws/2/artist/")).query("query", &format!("artist:{}", phrase(artist))).query("limit", "5").query("fmt", "json"))
}

/// the album from a MusicBrainz release group search: one by the artist with the album's name
fn mb_album(v: &Value, artist: &str, album: &str) -> Vec<String> {
    let (want_a, want_b, plain) = (norm(artist), norm(album), norm(plain_album(album)));
    v.get("release-groups")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|r| {
            let title = norm(r.get("title").and_then(Value::as_str).unwrap_or(""));
            let by = r.get("artist-credit").and_then(Value::as_array).into_iter().flatten().any(|c| {
                [c.get("name"), c.pointer("/artist/name")].into_iter().flatten().filter_map(Value::as_str).any(|n| norm(n) == want_a)
            });
            r.get("score").and_then(Value::as_u64).unwrap_or(0) >= 90 && by && (title == want_b || title == plain)
        })
        .map(mb_tags)
        .unwrap_or_default()
}

/// a Discogs search result's artist and title ("Artist - Title"; Discogs adds " (2)" to artists
/// that share a name, and "*" to name variations)
fn dc_title(r: &Value) -> (String, String) {
    let t = r.get("title").and_then(Value::as_str).unwrap_or("");
    let (a, b) = t.split_once(" - ").unwrap_or(("", t));
    let a = a.trim_end_matches('*');
    let a = match a.rfind(" (") {
        Some(i) if a.ends_with(')') && a[i + 2..a.len() - 1].chars().all(|c| c.is_ascii_digit()) => &a[..i],
        _ => a,
    };
    (norm(a), norm(b))
}

/// a Discogs result's styles (the exact ones), then its genres (the broad ones)
fn dc_genres(r: &Value) -> impl Iterator<Item = String> + '_ {
    ["style", "genre"].into_iter().flat_map(move |f| r.get(f).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string))
}

/// the album from a Discogs search: the first result by the artist with the album's name
fn dc_album(v: &Value, artist: &str, album: &str) -> Vec<String> {
    let (want_a, want_b, plain) = (norm(artist), norm(album), norm(plain_album(album)));
    v.get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .find(|r| {
            let (a, b) = dc_title(r);
            a == want_a && (b == want_b || b == plain)
        })
        .map(|r| dedup(dc_genres(r), 6))
        .unwrap_or_default()
}

/// the artist from a Discogs search of their releases: the styles on at least a quarter of them
/// (most common first), and the broad genre on half of them or more
fn dc_artist(v: &Value, artist: &str) -> Vec<String> {
    let want = norm(artist);
    let theirs: Vec<&Value> = v.get("results").and_then(Value::as_array).into_iter().flatten().filter(|r| dc_title(r).0 == want).collect();
    if theirs.is_empty() {
        return Vec::new();
    }
    let n = theirs.len() as f32;
    let count = |field: &str| {
        let mut c: Vec<(String, usize)> = Vec::new();
        for r in &theirs {
            let mut once = HashSet::new();
            for g in r.get(field).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                if !once.insert(g) {
                    continue;
                }
                match c.iter_mut().find(|x| x.0 == g) {
                    Some(x) => x.1 += 1,
                    None => c.push((g.to_string(), 1)),
                }
            }
        }
        c.sort_by_key(|x| std::cmp::Reverse(x.1));
        c
    };
    let styles = count("style").into_iter().filter(|s| s.1 as f32 >= n * 0.25).take(5).map(|s| s.0);
    let genres = count("genre").into_iter().filter(|s| s.1 as f32 >= n * 0.5).take(1).map(|s| s.0);
    dedup(styles.chain(genres), 6)
}

/// Last.fm's top tags that are genres, tagged by enough people (Last.fm counts 0-100, the top
/// tag 100)
fn lf_tags(v: &Value) -> Vec<String> {
    let tags = v.pointer("/toptags/tag");
    // (one tag comes as an object, not a list)
    let list: Vec<&Value> = match tags {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(o @ Value::Object(_)) => vec![o],
        _ => Vec::new(),
    };
    let count = |t: &Value| t.get("count").and_then(|c| c.as_u64().or_else(|| c.as_str()?.parse().ok())).unwrap_or(0);
    dedup(list.into_iter().filter(|t| count(t) >= 20).filter_map(|t| t.get("name")?.as_str().map(str::to_string)).filter(|n| is_genre(n)), 6)
}

/// looks up an artist (album None) or an album at one place
fn lookup(http: &mut Http, src: &'static str, cred: &str, artist: &str, album: Option<&str>) -> Result<Vec<String>, Fail> {
    let url = base(src);
    let got = |r: Option<Value>, f: &dyn Fn(&Value) -> Vec<String>| r.map_or_else(Vec::new, |v| f(&v));
    match (src, album) {
        ("mb", None) => Ok(got(mb_artist_search(http, artist)?, &|v| mb_artist(v, artist))),
        ("mb", Some(b)) => {
            let q = format!("releasegroup:{} AND artist:{}", phrase(plain_album(b)), phrase(artist));
            let r = http.get(src, &|a| a.get(&format!("{url}/ws/2/release-group/")).query("query", &q).query("limit", "5").query("fmt", "json"))?;
            Ok(got(r, &|v| mb_album(v, artist, b)))
        }
        ("dc", album) => {
            let auth = format!("Discogs token={cred}");
            let search = |a: &ureq::Agent, kind: &str| {
                let r = a.get(&format!("{url}/database/search")).set("Authorization", &auth).query("type", kind).query("artist", artist);
                match album {
                    Some(b) => r.query("release_title", plain_album(b)).query("per_page", "10"),
                    None => r.query("per_page", "50"),
                }
            };
            let r = http.get(src, &|a| search(a, "master"))?;
            match album {
                None => Ok(got(r, &|v| dc_artist(v, artist))),
                Some(b) => {
                    let found = got(r, &|v| dc_album(v, artist, b));
                    if !found.is_empty() {
                        return Ok(found);
                    }
                    // not every release has a master
                    let r = http.get(src, &|a| search(a, "release"))?;
                    Ok(got(r, &|v| dc_album(v, artist, b)))
                }
            }
        }
        (_, album) => {
            let r = http.get(src, &|a| {
                let r = a.get(&format!("{url}/2.0/")).query("api_key", cred).query("format", "json").query("autocorrect", "1").query("artist", artist);
                match album {
                    Some(b) => r.query("method", "album.gettoptags").query("album", plain_album(b)),
                    None => r.query("method", "artist.gettoptags"),
                }
            })?;
            Ok(got(r, &lf_tags))
        }
    }
}

// ---------------------------------------------------------------------------- the job

#[derive(Serialize, Clone, Default)]
pub struct Job {
    /// "" never ran | running | done | stopped
    pub state: String,
    /// artists and albums to look up, done so far, and those some place had genres for
    pub total: usize,
    pub done: usize,
    pub found: usize,
    /// what's being looked up now
    pub now: String,
    /// what went wrong, once each
    pub errors: Vec<String>,
    /// seconds left, about
    pub eta: Option<u64>,
    /// artists and albums left out because they were checked before
    pub before: usize,
}

static JOB: LazyLock<Mutex<Job>> = LazyLock::new(Default::default);
static STOP: AtomicBool = AtomicBool::new(false);

pub fn job() -> Job {
    JOB.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
}

fn with_job(f: impl FnOnce(&mut Job)) {
    f(&mut JOB.lock().unwrap_or_else(PoisonError::into_inner));
}

/// one artist (album None) or album to look up
struct Ask {
    artist: String,
    album: Option<String>,
    /// its key in the cache
    key: String,
}

/// about how long one artist or album takes at the places turned on, in seconds
fn secs_each(on: &[(&str, String)]) -> f32 {
    on.iter().map(|(s, _)| if *s == "lf" { 0.3 } else { 1.2 }).sum()
}

/// what to look up for these songs (artist, album): each artist once, and each album, leaving
/// out what every place turned on was asked already (unless `again`). Also how many were.
fn asks_for(pairs: &[(String, String)], on: &[(&str, String)], c: &Cache, again: bool) -> (Vec<Ask>, usize) {
    let (mut asks, mut before) = (Vec::new(), 0);
    let mut seen = HashSet::new();
    for (artist, album) in pairs {
        let a = norm(artist);
        if a.is_empty() {
            continue;
        }
        for alb in [None, Some(album.as_str())] {
            let key = match alb {
                None => a.clone(),
                Some(b) if norm(b).is_empty() => continue,
                Some(b) => format!("{a}|{}", norm(b)),
            };
            if !seen.insert(key.clone()) {
                continue;
            }
            if !again && on.iter().all(|(s, _)| c.has(&key, alb.is_some(), s)) {
                before += 1;
                continue;
            }
            asks.push(Ask { artist: artist.trim().to_string(), album: alb.map(|b| b.trim().to_string()), key });
        }
    }
    (asks, before)
}

/// starts looking up these songs' genres (artist, album) in the background: how many artists and
/// albums, and about how many seconds that takes
pub fn start(pairs: &[(String, String)], again: bool) -> Result<Value, String> {
    let on = enabled();
    if on.is_empty() {
        return Err("Turn on at least one place to check genres in Settings → Genres.".into());
    }
    if cache().broken {
        return Err(format!("dubplate couldn't read {}, where it keeps the genres it found, so it couldn't keep new ones either. Move that file away (or delete it) and check again.", cache_file()));
    }
    {
        let mut j = JOB.lock().unwrap_or_else(PoisonError::into_inner);
        if j.state == "running" {
            return Err("Genres are being checked already: wait for that to finish, or stop it.".into());
        }
        *j = Job { state: "running".into(), ..Default::default() };
    }
    let (asks, before) = asks_for(pairs, &on, &cache(), again);
    let (n, secs) = (asks.len(), (asks.len() as f32 * secs_each(&on)).round() as u64);
    with_job(|j| {
        j.total = n;
        j.before = before;
        j.eta = Some(secs);
        if n == 0 {
            j.state = "done".into();
        }
    });
    if n > 0 {
        STOP.store(false, Ordering::SeqCst);
        std::thread::spawn(move || run(asks, on, again));
    }
    Ok(json!({"started": n, "secs": secs}))
}

pub(crate) fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// an artist's genres from one place: what was found before (genre-check.json), else asked now and
/// kept (`save` writes it down)
pub(crate) fn artist_genres(http: &mut Http, src: &'static str, cred: &str, artist: &str) -> Result<Vec<String>, Fail> {
    let k = norm(artist);
    if let Some(f) = cache().artists.get(&k).and_then(|m| m.get(src)) {
        return Ok(f.g.clone());
    }
    let g = lookup(http, src, cred, artist, None)?;
    cache().entry(&k, false).insert(src.to_string(), Found { g: g.clone(), at: now_secs() });
    Ok(g)
}

fn run(asks: Vec<Ask>, on: Vec<(&'static str, String)>, again: bool) {
    let mut http = Http::new(&STOP);
    let started = Instant::now();
    // places that stopped working this time, and failures in a row at each
    let mut out: HashSet<&str> = HashSet::new();
    let mut misses: HashMap<&str, usize> = HashMap::new();
    let error = |m: String| {
        with_job(|j| {
            if !j.errors.contains(&m) && j.errors.len() < 6 {
                j.errors.push(m);
            }
        })
    };
    for (i, ask) in asks.iter().enumerate() {
        if STOP.load(Ordering::SeqCst) || out.len() == on.len() {
            break;
        }
        with_job(|j| j.now = ask.album.as_ref().map_or_else(|| ask.artist.clone(), |b| format!("{} – {b}", ask.artist)));
        let mut found = false;
        for (src, cred) in &on {
            if out.contains(src) || !again && cache().has(&ask.key, ask.album.is_some(), src) {
                continue;
            }
            match lookup(&mut http, src, cred, &ask.artist, ask.album.as_deref()) {
                Ok(g) => {
                    misses.remove(src);
                    found |= !g.is_empty();
                    cache().entry(&ask.key, ask.album.is_some()).insert(src.to_string(), Found { g, at: now_secs() });
                }
                Err(Fail::Auth(m)) => {
                    out.insert(src);
                    error(m);
                }
                Err(Fail::Other(m)) => {
                    let n = misses.entry(src).or_default();
                    *n += 1;
                    if *n >= 5 {
                        out.insert(src);
                        error(format!("{m} (stopped asking {} for now)", source_name(src)));
                    } else {
                        error(m);
                    }
                }
            }
        }
        with_job(|j| {
            j.done = i + 1;
            j.found += usize::from(found);
            let per = started.elapsed().as_secs_f64() / j.done as f64;
            j.eta = Some((per * (j.total - j.done) as f64).round() as u64);
        });
        if (i + 1) % 20 == 0 {
            save();
        }
    }
    save();
    with_job(|j| {
        j.state = if STOP.load(Ordering::SeqCst) { "stopped" } else { "done" }.into();
        j.now.clear();
        j.eta = None;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genre_names_that_mean_the_same() {
        assert_eq!(key("Psy-Trance"), "psytrance");
        assert_eq!(key("Psychedelic Trance"), "psytrance");
        assert_eq!(key("psytrance"), "psytrance");
        assert_eq!(key("Goa"), key("Goa Trance"));
        assert_eq!(key("Drum & Bass"), "drumandbass");
        assert_eq!(key("DnB"), "drumandbass");
        assert_eq!(key("Drum'n'Bass"), "drumandbass");
        // "Psychedelic" alone can be rock: not made psytrance
        assert_eq!(key("Psychedelic"), "psychedelic");
        assert!(is_genre("Psy-Trance") && is_genre("gothic rock") && is_genre("Goa"));
        assert!(!is_genre("seen live") && !is_genre("psychadelic") && !is_genre("favourites"));
    }

    #[test]
    fn genres_that_agree() {
        assert!(agree("Rock", "gothic rock"));
        assert!(agree("synth-pop", "Pop"));
        assert!(agree("Psychedelic", "psychedelic rock"));
        assert!(agree("Goa Trance", "psytrance"));
        assert!(agree("Psychedelic", "psytrance"));
        assert!(agree("Progressive Psytrance", "Psy-Trance"));
        assert!(!agree("Trap", "rap"));
        // a kind of a genre however it's spelt, never the other way round
        let kind = |a: &str, b: &str| Genre::new(a).is_kind_of(&Genre::new(b));
        assert!(kind("Psytrance", "Trance") && kind("Psy-Trance", "Trance") && kind("Goa", "trance") && kind("synthpop", "Synth Pop"));
        assert!(!kind("Trance", "Psytrance") && !kind("Rock", "gothic rock"));
        assert!(!agree("Electro", "electronic"));
        assert!(!agree("Electronic", "darkwave"));
        assert!(!agree("Techno", ""));
    }

    fn online(genres: &[&str]) -> Online {
        let names: Vec<String> = genres.iter().map(|g| g.to_string()).collect();
        Online { keyed: names.iter().map(|n| Genre::new(n)).collect(), genres: names, from: vec!["MusicBrainz"], level: "album" }
    }

    #[test]
    fn a_genre_differs_only_when_nothing_agrees() {
        let found = online(&["darkwave", "gothic rock"]);
        let g = |names: &[&str]| names.iter().map(|n| Genre::new(n)).collect::<Vec<_>>();
        assert!(!differs(&g(&["Electronic", "Rock"]), &found)); // broad, but right
        assert!(differs(&g(&["Psytrance"]), &found));
        assert!(!differs(&[], &found)); // no genre of its own: nothing to differ
        assert!(!differs(&g(&["Psytrance"]), &online(&[]))); // nothing found
    }

    fn cache_with(entries: &[(&str, bool, &str, &[&str])]) -> Cache {
        let mut c = Cache::default();
        for (k, album, src, g) in entries {
            c.entry(k, *album).insert(src.to_string(), Found { g: g.iter().map(|s| s.to_string()).collect(), at: 1 });
        }
        c
    }

    #[test]
    fn a_songs_genres_from_its_album_else_its_artist() {
        let c = cache_with(&[
            ("infected mushroom", false, "mb", &["electronic", "electronica"]),
            ("infected mushroom", false, "lf", &["psytrance", "electronic"]),
            ("infected mushroom|converting vegetarians", true, "mb", &["psytrance", "electronic", "experimental"]),
            ("infected mushroom|converting vegetarians", true, "dc", &["Psy-Trance", "Goa Trance", "Electronic"]),
            ("infected mushroom|converting vegetarians", true, "lf", &[]),
        ]);
        let o = c.online("infected mushroom", "converting vegetarians").unwrap();
        // Last.fm had nothing for the album: its artist genres count
        assert_eq!(o.from, vec!["MusicBrainz", "Discogs", "Last.fm"]);
        assert_eq!(o.level, "album");
        // named by all three places first
        assert_eq!(o.genres[..2], ["psytrance", "electronic"]);
        assert!(o.genres.contains(&"Goa Trance".to_string()) && o.genres.contains(&"experimental".to_string()));
        let o = c.online("infected mushroom", "another album").unwrap();
        assert_eq!((o.level, o.genres.len()), ("artist", 3));
        assert_eq!(c.online("someone else", ""), None);
        // looked up, nothing found
        let c = cache_with(&[("nobody", false, "mb", &[])]);
        assert_eq!(c.online("nobody", "").unwrap().genres.len(), 0);
    }

    #[test]
    fn only_what_wasnt_asked_yet() {
        let c = cache_with(&[("a", false, "mb", &["rock"]), ("a|x", true, "mb", &[])]);
        let pairs = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let p = pairs(&[("A", "X"), ("A", "Y"), ("A", ""), ("B", "Z"), ("", "W")]);
        let mb = [("mb", String::new())];
        let keys = |(asks, before): (Vec<Ask>, usize)| (asks.into_iter().map(|a| a.key).collect::<Vec<_>>(), before);
        assert_eq!(keys(asks_for(&p, &mb, &c, false)), (vec!["a|y".to_string(), "b".into(), "b|z".into()], 2));
        assert_eq!(keys(asks_for(&p, &mb, &c, true)).0, ["a", "a|x", "a|y", "b", "b|z"]);
        // another place turned on: asked there too
        assert_eq!(asks_for(&p, &[("mb", String::new()), ("lf", "k".into())], &c, false).0.len(), 5);
    }

    #[test]
    fn musicbrainz_answers() {
        let artists = json!({"artists": [
            {"name": "Infected Mushroom Tribute", "score": 95, "tags": [{"count": 9, "name": "pop"}]},
            {"name": "Infected Mushroom", "score": 100, "tags": [
                {"count": 13, "name": "electronic"}, {"count": 1, "name": "pop"}, {"count": 4, "name": "electronica"},
                {"count": 6, "name": "seen live"}, {"count": 2, "name": "psy-trance"}]}]});
        assert_eq!(mb_artist(&artists, "Infected Mushroom"), ["electronic", "electronica", "psy-trance"]);
        assert!(mb_artist(&artists, "Infected").is_empty());
        let groups = json!({"release-groups": [
            {"title": "Converting Vegetarians II", "score": 100, "artist-credit": [{"name": "Infected Mushroom"}], "tags": [{"count": 2, "name": "house"}]},
            {"title": "Converting Vegetarians", "score": 98, "artist-credit": [{"name": "Infected Mushroom"}], "tags": [
                {"count": 4, "name": "electronic"}, {"count": 5, "name": "psytrance"}, {"count": 2, "name": "psychedelic trance"},
                {"count": 1, "name": "goa trance"}, {"count": 4, "name": "psychadelic"}]}]});
        assert_eq!(mb_album(&groups, "Infected Mushroom", "Converting Vegetarians (Remastered)"), ["psytrance", "electronic"]);
        assert!(mb_album(&groups, "Someone Else", "Converting Vegetarians").is_empty());
        assert_eq!(phrase(r#"Say "Hi" \o/"#), r#""Say \"Hi\" \\o/""#);
    }

    #[test]
    fn discogs_answers() {
        let v = json!({"results": [
            {"title": "Infected Mushroom - Vicious Delicious", "style": ["Psy-Trance"], "genre": ["Electronic"]},
            {"title": "Infected Mushroom (2) - Converting Vegetarians", "style": ["Downtempo"], "genre": ["Electronic"]},
            {"title": "Infected Mushroom - Converting Vegetarians", "style": ["Psy-Trance", "Goa Trance"], "genre": ["Electronic", "Rock"]},
            {"title": "Infected Mushroom - Legend Of The Black Shawarma", "style": ["Psy-Trance", "Breakbeat"], "genre": ["Electronic"]},
            {"title": "Infected Mushroom* - Classical Mushroom", "style": ["Psy-Trance", "Psy-Trance"], "genre": ["Electronic"]},
            {"title": "Other Artist - Something", "style": ["Techno"], "genre": ["Electronic"]}]});
        // the first by the very artist, " (2)" and "*" left out
        assert_eq!(dc_album(&v, "Infected Mushroom", "Converting Vegetarians"), ["Downtempo", "Electronic"]);
        assert!(dc_album(&v, "Infected Mushroom", "Nope").is_empty());
        // over the artist's five: Psy-Trance on four, Breakbeat, Goa Trance and Downtempo on one (under a quarter)
        assert_eq!(dc_artist(&v, "Infected Mushroom"), ["Psy-Trance", "Electronic"]);
        assert!(dc_artist(&v, "Nobody").is_empty());
        assert_eq!(answer("dc", 401, Value::Null), Err(Fail::Auth("Discogs didn't accept your token: check it in Settings → Genres.".into())));
        assert_eq!(answer("dc", 404, Value::Null), Ok(None));
    }

    #[test]
    fn lastfm_answers() {
        let v = json!({"toptags": {"tag": [
            {"count": 100, "name": "psytrance"}, {"count": 60, "name": "electronic"}, {"count": 45, "name": "seen live"},
            {"count": 30, "name": "Psychedelic Trance"}, {"count": "25", "name": "goa"}, {"count": 5, "name": "rock"}]}});
        assert_eq!(lf_tags(&v), ["psytrance", "electronic", "goa"]);
        // one tag comes as an object
        assert_eq!(lf_tags(&json!({"toptags": {"tag": {"count": 100, "name": "techno"}}})), ["techno"]);
        assert_eq!(answer("lf", 400, json!({"error": 6, "message": "The artist you supplied could not be found"})), Ok(None));
        assert!(matches!(answer("lf", 403, json!({"error": 10, "message": "Invalid API key"})), Err(Fail::Auth(_))));
        assert!(matches!(answer("lf", 500, json!({"error": 8, "message": "Operation failed"})), Err(Fail::Other(_))));
        assert!(lastfm_key_ok("0123456789abcdef0123456789ABCDEF") && !lastfm_key_ok("0123"));
        assert!(token_ok("aBcDeFgHiJkLmNoPqRsTuVwXyZ0123456789abcd") && !token_ok("short") && !token_ok("has spaces in it but is long enough"));
    }
}
