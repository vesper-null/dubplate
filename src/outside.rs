//! Songs that would fit a set from outside the library, only when the user turns it on
//! (Settings → Genres → Songs you don't have). ListenBrainz first (no account needed): the songs
//! of the artists its listeners play next to the set's artists. Last.fm (with the user's own API
//! key) when that finds few: the songs its listeners play next to the set's songs. Kept to the
//! set's genres, and only songs the library doesn't have. What's found is kept in dubplate's own
//! folder (outside.json) for a month. Only artist and song names, and MusicBrainz ids, are sent.

use crate::genres::{self, Fail, Genre, Http};
use crate::library::{Library, Request};
use crate::paths::{self, join};
use crate::text::{first_artist, norm};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

/// what was found is asked again after this long (seconds): who plays what changes slowly
const FRESH: u64 = 30 * 86_400;
/// the set's artists (and a song of each, at Last.fm) asked about, the most common in the set first
const SEEDS: usize = 5;
/// songs suggested at most
const WANT: usize = 12;
/// fewer than this from ListenBrainz: Last.fm too, when there's a key
const THIN: usize = 6;
/// songs by one artist at most
const PER_ARTIST: usize = 2;
/// recordings asked about in one ListenBrainz request
const BATCH: usize = 40;
/// Last.fm songs' artists whose genres are looked up at most
const LF_ARTISTS: usize = 20;

// ---------------------------------------------------------------------------- what was found

/// something found, and when (seconds since 1970)
#[derive(Serialize, Deserialize, Clone, Default)]
struct Kept<T> {
    v: T,
    at: u64,
}

impl<T> Kept<T> {
    fn fresh(&self, now: u64) -> bool {
        now.saturating_sub(self.at) < FRESH
    }
}

/// a song ListenBrainz's radio suggested, before its name is known
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Heard {
    /// its MusicBrainz recording id
    id: String,
    /// how many times ListenBrainz's listeners played it
    plays: u64,
}

/// a recording's names and genres (ListenBrainz's; they don't change, so they're kept). No title:
/// ListenBrainz didn't know it.
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
struct Song {
    #[serde(default)]
    artist: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    album: String,
    /// the recording's genres, then its album's, then its artists', the most voted first in each
    #[serde(default)]
    genres: Vec<String>,
}

/// a song Last.fm suggested
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Like {
    artist: String,
    title: String,
    /// how alike, 0 to 1
    alike: f32,
}

/// everything found so far, kept in outside.json
#[derive(Serialize, Deserialize, Default)]
struct Cache {
    /// MusicBrainz artist ids, by artist (`text::norm`); None: no artist by that very name
    #[serde(default)]
    ids: HashMap<String, Kept<Option<String>>>,
    /// ListenBrainz's radio, by artist id
    #[serde(default)]
    radio: HashMap<String, Kept<Vec<Heard>>>,
    /// by recording id
    #[serde(default)]
    songs: HashMap<String, Song>,
    /// Last.fm's similar songs, by "artist|title" (both `text::norm`ed)
    #[serde(default)]
    similar: HashMap<String, Kept<Vec<Like>>>,
    #[serde(skip)]
    loaded: bool,
    /// the file is there but couldn't be read: it's never overwritten then
    #[serde(skip)]
    broken: bool,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);

fn cache_file() -> String {
    join(&paths::app_dir(), "outside.json")
}

fn cache() -> MutexGuard<'static, Cache> {
    let mut c = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if !c.loaded {
        let read = match std::fs::read(cache_file()) {
            Ok(b) => serde_json::from_slice::<Cache>(&b).ok(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Cache::default()),
            Err(_) => None,
        };
        *c = read.unwrap_or_else(|| Cache { broken: true, ..Default::default() });
        c.loaded = true;
    }
    c
}

fn save() {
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

/// whether Settings → Genres → Songs you don't have is on
pub fn on() -> bool {
    crate::discover::load_settings().get("outside_on").and_then(Value::as_bool) == Some(true)
}

// ---------------------------------------------------------------------------- reading answers

/// ListenBrainz radio's answer: the songs of each similar artist (the asked one's too)
fn lb_radio(v: &Value) -> Vec<Heard> {
    let songs = v.as_object().into_iter().flat_map(|o| o.values()).flat_map(|l| l.as_array().into_iter().flatten());
    songs
        .filter_map(|r| Some(Heard { id: r.get("recording_mbid")?.as_str()?.to_string(), plays: r.get("total_listen_count").and_then(Value::as_u64).unwrap_or(0) }))
        .collect()
}

/// the genre tags of one level of a ListenBrainz recording ("recording", "release_group",
/// "artist"), the most voted first: the ones with two votes or more when there are any (one vote
/// is often one person's guess)
fn lb_tags(m: &Value, level: &str) -> Vec<String> {
    let mut tags: Vec<(u64, &str)> = m
        .pointer(&format!("/tag/{level}"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let name = t.get("tag")?.as_str()?;
            // MusicBrainz marks genres; other tags ("peace", "seen live") aren't
            let genre = t.get("genre_mbid").is_some_and(|g| !g.is_null()) || genres::is_genre(name);
            genre.then(|| (t.get("count").and_then(Value::as_u64).unwrap_or(0), name))
        })
        .collect();
    tags.sort_by_key(|t| Reverse(t.0));
    if tags.iter().any(|t| t.0 >= 2) {
        tags.retain(|t| t.0 >= 2);
    }
    tags.into_iter().map(|t| t.1.to_string()).collect()
}

/// ListenBrainz's recording metadata: each recording's names and genres, by id
fn lb_songs(v: &Value) -> Vec<(String, Song)> {
    v.as_object()
        .into_iter()
        .flatten()
        .map(|(id, m)| {
            let s = |p: &str| m.pointer(p).and_then(Value::as_str).unwrap_or("").trim().to_string();
            let all = ["recording", "release_group", "artist"].into_iter().flat_map(|l| lb_tags(m, l));
            (id.clone(), Song { artist: s("/artist/name"), title: s("/recording/name"), album: s("/release/name"), genres: genres::dedup(all, 8) })
        })
        .collect()
}

/// Last.fm's similar songs (one comes as an object, not a list)
fn lf_similar(v: &Value) -> Vec<Like> {
    let list: Vec<&Value> = match v.pointer("/similartracks/track") {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(o @ Value::Object(_)) => vec![o],
        _ => Vec::new(),
    };
    let alike = |t: &Value| t.get("match").and_then(|m| m.as_f64().or_else(|| m.as_str()?.parse().ok())).unwrap_or(0.0) as f32;
    list.into_iter()
        .filter_map(|t| Some(Like { artist: t.pointer("/artist/name")?.as_str()?.trim().to_string(), title: t.get("name")?.as_str()?.trim().to_string(), alike: alike(t) }))
        .filter(|l| !l.artist.is_empty() && !l.title.is_empty())
        .collect()
}

/// a MusicBrainz id as MusicBrainz makes them (it goes into an address)
fn is_mbid(s: &str) -> bool {
    s.len() == 36 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

// ---------------------------------------------------------------------------- asking

/// an artist's MusicBrainz id, from what was found before or asked now
fn artist_id(http: &mut Http, artist: &str, now: u64) -> Result<Option<String>, Fail> {
    let k = norm(artist);
    let known = cache().ids.get(&k).filter(|f| f.fresh(now)).map(|f| f.v.clone());
    if let Some(id) = known {
        return Ok(id);
    }
    let v = genres::mb_artist_search(http, artist)?;
    let id = v.as_ref().and_then(|v| genres::mb_find_artist(v, artist)).and_then(|a| a.get("id")?.as_str()).filter(|i| is_mbid(i)).map(str::to_string);
    cache().ids.insert(k, Kept { v: id.clone(), at: now });
    Ok(id)
}

/// the artists ListenBrainz's listeners play next to this one, and their songs
fn radio(http: &mut Http, id: &str, now: u64) -> Result<Vec<Heard>, Fail> {
    let known = cache().radio.get(id).filter(|f| f.fresh(now)).map(|f| f.v.clone());
    if let Some(h) = known {
        return Ok(h);
    }
    let url = genres::base("lb");
    let r = http.get("lb", &|a| {
        a.get(&format!("{url}/1/lb-radio/artist/{id}"))
            .query("mode", "easy")
            .query("max_similar_artists", "10")
            .query("max_recordings_per_artist", "4")
            .query("pop_begin", "0")
            .query("pop_end", "100")
    })?;
    let heard = r.map_or_else(Vec::new, |v| lb_radio(&v));
    cache().radio.insert(id.to_string(), Kept { v: heard.clone(), at: now });
    Ok(heard)
}

/// the names and genres of these recordings, kept (ones ListenBrainz doesn't know are kept without
/// a title)
fn read_songs(http: &mut Http, ids: &[String]) -> Result<(), Fail> {
    let url = genres::base("lb");
    let list = ids.join(",");
    let r = http.get("lb", &|a| a.get(&format!("{url}/1/metadata/recording/")).query("recording_mbids", &list).query("inc", "artist tag release"))?;
    let mut got: HashMap<String, Song> = r.map_or_else(Vec::new, |v| lb_songs(&v)).into_iter().collect();
    let mut c = cache();
    for id in ids {
        c.songs.insert(id.clone(), got.remove(id).unwrap_or_default());
    }
    Ok(())
}

/// the songs Last.fm's listeners play next to this one
fn similar(http: &mut Http, key: &str, artist: &str, title: &str, now: u64) -> Result<Vec<Like>, Fail> {
    let k = format!("{}|{}", norm(artist), norm(title));
    let known = cache().similar.get(&k).filter(|f| f.fresh(now)).map(|f| f.v.clone());
    if let Some(l) = known {
        return Ok(l);
    }
    let url = genres::base("lf");
    let r = http.get("lf", &|a| {
        a.get(&format!("{url}/2.0/"))
            .query("method", "track.getsimilar")
            .query("artist", artist)
            .query("track", title)
            .query("limit", "30")
            .query("autocorrect", "1")
            .query("api_key", key)
            .query("format", "json")
    })?;
    let likes = r.map_or_else(Vec::new, |v| lf_similar(&v));
    cache().similar.insert(k, Kept { v: likes.clone(), at: now });
    Ok(likes)
}

// ---------------------------------------------------------------------------- choosing

/// a song found outside the library
#[derive(Clone, Debug)]
struct Cand {
    artist: String,
    title: String,
    album: String,
    genres: Vec<String>,
    /// "lb" or "lf"
    from: &'static str,
    /// the set's artists it was found through
    like: Vec<String>,
    /// how much it's played (ListenBrainz) or how alike (Last.fm), 0 to 1: orders songs as close
    /// in genre
    pull: f32,
}

fn cand_key(artist: &str, title: &str) -> String {
    format!("{}|{}", norm(&first_artist(artist)), norm(title))
}

/// adds a song, or what's new about it when it was found already
fn add(cands: &mut Vec<Cand>, c: Cand) {
    let k = cand_key(&c.artist, &c.title);
    match cands.iter_mut().find(|o| cand_key(&o.artist, &o.title) == k) {
        Some(o) => {
            for l in c.like {
                if !o.like.contains(&l) {
                    o.like.push(l);
                }
            }
            o.pull = o.pull.max(c.pull);
            if o.genres.is_empty() {
                o.genres = c.genres;
            }
        }
        None => cands.push(c),
    }
}

/// the set's artists to ask about: each once (the first one named in "A feat. B"), the ones with
/// the most songs in the set first, each with a song of theirs (for Last.fm)
fn seeds(songs: &[(String, String)]) -> Vec<(String, String)> {
    let mut by: Vec<(String, String, String, usize)> = Vec::new();
    for (a, t) in songs {
        let first = first_artist(a);
        let k = norm(&first);
        if k.is_empty() || t.trim().is_empty() {
            continue;
        }
        match by.iter_mut().find(|b| b.0 == k) {
            Some(b) => b.3 += 1,
            None => by.push((k, first, t.trim().to_string(), 1)),
        }
    }
    by.sort_by_key(|b| Reverse(b.3));
    by.into_iter().take(SEEDS).map(|b| (b.1, b.2)).collect()
}

/// what was left out
#[derive(Default, Debug, PartialEq)]
struct Left {
    /// in other genres
    other_genre: usize,
    /// no genre known (only when the set has genres)
    no_genre: usize,
    /// the library has them
    have: usize,
}

/// the songs to suggest, with the set's genres each has: in the set's genres when it has some
/// (one of the song's genres is one of the set's, close to it, or a kind of it: "goa trance" for
/// a set of "Trance", not "Rock" for a set of "gothic rock"; songs without a known genre are left
/// out then), not in the library (`have`), at most
/// PER_ARTIST by one artist. The closest in genre first, then the ones found through more of the
/// set's artists, then the most played or alike.
fn choose(mut cands: Vec<Cand>, set: &[(Genre, String, f32)], have: impl Fn(&Cand) -> bool) -> (Vec<(Cand, Vec<String>)>, Left) {
    let mut left = Left::default();
    let total: f32 = set.iter().map(|s| s.2).sum();
    let mut scored: Vec<(f32, Cand, Vec<String>)> = Vec::new();
    for c in cands.drain(..) {
        let (close, shared) = if set.is_empty() {
            (0.0, Vec::new())
        } else {
            if c.genres.is_empty() {
                left.no_genre += 1;
                continue;
            }
            let keyed: Vec<Genre> = c.genres.iter().map(|g| Genre::new(g)).collect();
            let shared: Vec<&(Genre, String, f32)> = set.iter().filter(|s| keyed.iter().any(|k| k.is_kind_of(&s.0))).collect();
            if shared.is_empty() {
                left.other_genre += 1;
                continue;
            }
            (shared.iter().map(|s| s.2).sum::<f32>() / total.max(f32::EPSILON), shared.iter().map(|s| s.1.clone()).collect())
        };
        scored.push((close, c, shared));
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(b.1.like.len().cmp(&a.1.like.len())).then(b.1.pull.total_cmp(&a.1.pull)));
    let mut per: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::new();
    for (_, c, shared) in scored {
        if out.len() >= WANT {
            break;
        }
        if have(&c) {
            left.have += 1;
            continue;
        }
        let n = per.entry(norm(&first_artist(&c.artist))).or_default();
        if *n >= PER_ARTIST {
            continue;
        }
        *n += 1;
        out.push((c, shared));
    }
    (out, left)
}

// ---------------------------------------------------------------------------- the job

#[derive(Serialize, Clone, Default)]
pub struct Job {
    /// which job this is (the page only shows its own)
    pub id: u64,
    /// "" never ran | running | done | stopped
    pub state: String,
    /// what's being asked now
    pub now: String,
    /// the songs found: artist, title, album, genres (the set's it's in, else its own), from, like
    pub rows: Vec<Value>,
    /// the set's genres they were kept to (none: the set has no genres to go by)
    pub genres: Vec<String>,
    pub other_genre: usize,
    pub no_genre: usize,
    pub have: usize,
    /// where songs were looked for
    pub asked: Vec<&'static str>,
    /// what went wrong, once each
    pub errors: Vec<String>,
}

static JOB: LazyLock<Mutex<Job>> = LazyLock::new(Default::default);
static STOP: AtomicBool = AtomicBool::new(false);
static NEXT: AtomicU64 = AtomicU64::new(1);

pub fn job() -> Job {
    JOB.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
}

fn with_job(f: impl FnOnce(&mut Job)) {
    f(&mut JOB.lock().unwrap_or_else(PoisonError::into_inner));
}

/// a set to find songs for
pub struct Set {
    /// its songs that are in the library: (artist, title)
    pub songs: Vec<(String, String)>,
    /// its telling genres: (key, name, weight), as `analysis::set_genres`
    pub genres: Vec<(String, String, f32)>,
}

/// starts looking for songs that fit the set outside the library, in the background: the job's id
pub fn start(lib: Arc<Library>, set: Set) -> Result<Value, String> {
    if !on() {
        return Err("Turn on “Songs you don't have” in Settings → Genres first.".into());
    }
    if seeds(&set.songs).is_empty() {
        return Err("None of the ticked songs has an artist and a title dubplate could ask about.".into());
    }
    let id = {
        let mut j = JOB.lock().unwrap_or_else(PoisonError::into_inner);
        if j.state == "running" {
            return Err("dubplate is looking for songs already: wait for that to finish, or stop it.".into());
        }
        let id = NEXT.fetch_add(1, Ordering::SeqCst);
        *j = Job { id, state: "running".into(), genres: set.genres.iter().take(4).map(|g| g.1.clone()).collect(), ..Default::default() };
        id
    };
    STOP.store(false, Ordering::SeqCst);
    std::thread::spawn(move || run(&lib, &set));
    Ok(json!({"job": id}))
}

fn stopped() -> bool {
    STOP.load(Ordering::SeqCst)
}

fn run(lib: &Library, set: &Set) {
    let mut http = Http::new(&STOP);
    let now = genres::now_secs();
    let seeds = seeds(&set.songs);
    let set_g: Vec<(Genre, String, f32)> = set.genres.iter().map(|(_, name, w)| (Genre::new(name), name.clone(), *w)).collect();
    let error = |m: String| {
        with_job(|j| {
            if !j.errors.contains(&m) && j.errors.len() < 6 {
                j.errors.push(m);
            }
        })
    };
    let say = |m: String| with_job(|j| j.now = m);
    if cache().broken {
        error(format!("dubplate couldn't read {}, so what it finds now isn't kept. Move that file away (or delete it).", cache_file()));
    }
    let mut cands: Vec<Cand> = Vec::new();

    // ListenBrainz: the set's artists, the artists played next to them, and their songs
    with_job(|j| j.asked.push("ListenBrainz"));
    let mut heard: Vec<(String, Vec<Heard>)> = Vec::new();
    for (artist, _) in &seeds {
        if stopped() {
            break;
        }
        say(format!("Asking ListenBrainz about {artist}"));
        // "A & B" can be one artist (Simon & Garfunkel) or two
        let names: Vec<&str> = std::iter::once(artist.as_str()).chain(artist.split_once(" & ").map(|p| p.0.trim())).collect();
        let mut id = None;
        for n in names {
            match artist_id(&mut http, n, now) {
                Ok(Some(i)) => {
                    id = Some(i);
                    break;
                }
                Ok(None) => {}
                Err(Fail::Auth(m) | Fail::Other(m)) => {
                    error(m);
                    break;
                }
            }
        }
        let Some(id) = id else { continue };
        match radio(&mut http, &id, now) {
            Ok(h) => heard.push((artist.clone(), h)),
            Err(Fail::Auth(m) | Fail::Other(m)) => {
                error(m);
                break;
            }
        }
    }
    let unknown: Vec<String> = {
        let c = cache();
        let mut seen = HashSet::new();
        heard.iter().flat_map(|h| &h.1).map(|h| h.id.clone()).filter(|id| !c.songs.contains_key(id) && seen.insert(id.clone())).collect()
    };
    for chunk in unknown.chunks(BATCH) {
        if stopped() {
            break;
        }
        say("Reading the names and genres of the songs ListenBrainz suggested".into());
        if let Err(Fail::Auth(m) | Fail::Other(m)) = read_songs(&mut http, chunk) {
            error(m);
            break;
        }
    }
    let most = heard.iter().flat_map(|h| &h.1).map(|h| h.plays).max().unwrap_or(0);
    {
        let c = cache();
        for (seed, list) in &heard {
            for h in list {
                let Some(s) = c.songs.get(&h.id).filter(|s| !s.title.is_empty() && !s.artist.is_empty()) else { continue };
                let pull = if most > 0 { ((h.plays + 1) as f32).ln() / ((most + 1) as f32).ln() } else { 0.0 };
                add(&mut cands, Cand { artist: s.artist.clone(), title: s.title.clone(), album: s.album.clone(), genres: s.genres.clone(), from: "lb", like: vec![seed.clone()], pull });
            }
        }
    }
    let have = |c: &Cand| {
        let view = lib.view();
        let r = view.match_one(&Request { artist: c.artist.clone(), title: c.title.clone(), album: c.album.clone(), ..Default::default() }, "");
        // a best guess is the song spelt another way; another version only isn't the song asked for
        r.status == "found" || r.status == "guess"
    };
    let (mut rows, mut left) = choose(cands.clone(), &set_g, have);

    // Last.fm, with the user's key, when ListenBrainz found few: the songs played next to the set's
    let lf_key = crate::discover::setting_str("lastfm_key");
    if let Some(key) = lf_key.filter(|_| rows.len() < THIN && !stopped()) {
        with_job(|j| j.asked.push("Last.fm"));
        let mut found: Vec<Cand> = Vec::new();
        for (artist, title) in &seeds {
            if stopped() {
                break;
            }
            say(format!("Asking Last.fm about {artist} – {title}"));
            match similar(&mut http, &key, artist, title, now) {
                Ok(likes) => {
                    for l in likes {
                        add(&mut found, Cand { artist: l.artist, title: l.title, album: String::new(), genres: Vec::new(), from: "lf", like: vec![artist.clone()], pull: l.alike });
                    }
                }
                Err(Fail::Auth(m) | Fail::Other(m)) => {
                    error(m);
                    break;
                }
            }
        }
        // their artists' genres: what was found before at any place (Settings → Genres), else
        // Last.fm's tags (kept with the others)
        found.sort_by(|a, b| b.pull.total_cmp(&a.pull));
        let mut artists: Vec<String> = Vec::new();
        for c in &found {
            if !artists.iter().any(|a| norm(a) == norm(&c.artist)) && artists.len() < LF_ARTISTS {
                artists.push(c.artist.clone());
            }
        }
        if !set_g.is_empty() {
            for a in &artists {
                if stopped() {
                    break;
                }
                let before = genres::cache().online(&norm(a), "").map(|o| o.genres).filter(|g| !g.is_empty());
                let g = match before {
                    Some(g) => g,
                    None => {
                        say(format!("Asking Last.fm about {a}'s genres"));
                        match genres::artist_genres(&mut http, "lf", &key, a) {
                            Ok(g) => g,
                            Err(Fail::Auth(m) | Fail::Other(m)) => {
                                error(m);
                                break;
                            }
                        }
                    }
                };
                for c in found.iter_mut().filter(|c| norm(&c.artist) == norm(a)) {
                    c.genres = g.clone();
                }
            }
            genres::save();
        }
        for c in found {
            add(&mut cands, c);
        }
        (rows, left) = choose(cands, &set_g, have);
    }
    save();
    let rows: Vec<Value> = rows
        .into_iter()
        .map(|(c, shared)| {
            let g = if shared.is_empty() { c.genres.iter().take(3).cloned().collect() } else { shared };
            json!({"artist": c.artist, "title": c.title, "album": c.album, "genres": g, "from": genres::source_name(c.from), "like": c.like.iter().take(2).collect::<Vec<_>>()})
        })
        .collect();
    with_job(|j| {
        j.rows = rows;
        (j.other_genre, j.no_genre, j.have) = (left.other_genre, left.no_genre, left.have);
        j.state = if stopped() { "stopped" } else { "done" }.into();
        j.now.clear();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listenbrainz_radio_answers() {
        let v = json!({
            "a1": [{"recording_mbid": "r1", "similar_artist_name": "Astrix", "total_listen_count": 130}, {"recording_mbid": "r2", "similar_artist_name": "Astrix"}],
            "a2": [{"similar_artist_name": "no id"}],
        });
        assert_eq!(lb_radio(&v), [Heard { id: "r1".into(), plays: 130 }, Heard { id: "r2".into(), plays: 0 }]);
        assert!(lb_radio(&json!({"code": 404, "error": "nope"})).is_empty());
    }

    #[test]
    fn listenbrainz_song_names_and_genres() {
        let v = json!({"r1": {
            "artist": {"name": "Astrix & Avalon"},
            "recording": {"name": "Moonshine"},
            "release": {"name": "Psy Fi"},
            "tag": {
                "recording": [{"count": 1, "tag": "peace"}, {"count": 1, "tag": "trance", "genre_mbid": "g"}],
                "release_group": [],
                "artist": [{"count": 1, "tag": "electronic", "genre_mbid": "g"}, {"count": 6, "tag": "psytrance", "genre_mbid": "g"}, {"count": 3, "tag": "psychedelic trance"}],
            },
        }});
        let got = lb_songs(&v);
        assert_eq!(got.len(), 1);
        let (id, s) = &got[0];
        assert_eq!((id.as_str(), s.artist.as_str(), s.title.as_str(), s.album.as_str()), ("r1", "Astrix & Avalon", "Moonshine", "Psy Fi"));
        // not "peace" (not a genre), not the artist's one-vote "electronic" next to voted ones, and
        // "psychedelic trance" is psytrance said again
        assert_eq!(s.genres, ["trance", "psytrance"]);
    }

    #[test]
    fn lastfm_similar_answers() {
        let v = json!({"similartracks": {"track": [
            {"name": "Moonshine", "match": 0.83, "artist": {"name": "Astrix"}},
            {"name": "Deep Jungle Walk", "match": "0.5", "artist": {"name": "Astrix"}},
            {"name": "", "artist": {"name": "x"}},
        ]}});
        let got = lf_similar(&v);
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].title.as_str(), got[0].alike), ("Moonshine", 0.83));
        assert_eq!(got[1].alike, 0.5);
        let one = json!({"similartracks": {"track": {"name": "Solo", "match": 1, "artist": {"name": "A"}}}});
        assert_eq!(lf_similar(&one).len(), 1);
        assert!(lf_similar(&json!({"error": 6})).is_empty());
    }

    #[test]
    fn the_sets_artists_to_ask_about() {
        let s = |a: &str, t: &str| (a.to_string(), t.to_string());
        let songs = [s("Hallucinogen", "LSD"), s("Astrix feat. Ace", "Closer"), s("astrix", "Deep"), s("", "No Artist"), s("Vini Vici", "")];
        assert_eq!(seeds(&songs), [s("Astrix", "Closer"), s("Hallucinogen", "LSD")]);
        assert!(is_mbid("eab76c9f-ff91-4431-b6dd-3b976c598020"));
        assert!(!is_mbid("../../etc/passwd-aaaaaaaaaaaaaaaaaaa"));
    }

    fn cand(artist: &str, title: &str, genres: &[&str], pull: f32) -> Cand {
        Cand { artist: artist.into(), title: title.into(), album: String::new(), genres: genres.iter().map(|g| g.to_string()).collect(), from: "lb", like: vec!["Seed".into()], pull }
    }

    #[test]
    fn songs_kept_to_the_sets_genres_and_not_in_the_library() {
        let set = vec![(Genre::new("Psytrance"), "Psytrance".to_string(), 2.0), (Genre::new("Progressive House"), "Progressive House".to_string(), 1.0)];
        let cands = vec![
            cand("Pendulum", "Watercolour", &["drum and bass"], 1.0),
            cand("Astrix", "Moonshine", &["psychedelic trance"], 0.2),
            cand("Astrix", "Deep Jungle Walk", &["psytrance", "progressive house"], 0.1),
            cand("Astrix", "Closer to Heaven", &["psytrance"], 0.9),
            cand("Unknown", "Song", &[], 1.0),
            cand("Hallucinogen", "LSD", &["goa trance"], 1.0),
            cand("Vini Vici", "Great Spirit", &["psytrance"], 0.5),
            cand("Deadmau5", "Strobe", &["progressive house"], 1.0),
            // broader than the set's genre: not enough
            cand("Someone", "Anything", &["house"], 1.0),
        ];
        let (rows, left) = choose(cands.clone(), &set, |c| c.title == "Great Spirit");
        let names: Vec<&str> = rows.iter().map(|r| r.0.title.as_str()).collect();
        // both of the set's genres first; then psytrance (Goa trance is close to it) before
        // progressive house (weighs less), the most played first; two by Astrix at most; the
        // library's own song left out
        assert_eq!(names, ["Deep Jungle Walk", "LSD", "Closer to Heaven", "Strobe"]);
        assert_eq!(rows[0].1, ["Psytrance", "Progressive House"]);
        assert_eq!(left, Left { other_genre: 2, no_genre: 1, have: 1 });
        // a set without genres: nothing left out for its genre, the most played first
        let (rows, left) = choose(cands, &[], |_| false);
        assert_eq!(rows[0].0.title, "Watercolour");
        assert_eq!(left.other_genre + left.no_genre, 0);
    }

    #[test]
    fn a_song_found_twice_is_one() {
        let mut cands = Vec::new();
        add(&mut cands, cand("Astrix", "Moonshine", &[], 0.2));
        let mut again = cand("Astrix feat. Avalon", "MOONSHINE", &["psytrance"], 0.8);
        again.like = vec!["Other".into()];
        add(&mut cands, again);
        assert_eq!(cands.len(), 1);
        assert_eq!((cands[0].like.len(), cands[0].pull, cands[0].genres.len()), (2, 0.8, 1));
    }
}
