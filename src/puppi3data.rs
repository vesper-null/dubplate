//! puppi3's Track Analyzer's results, read straight from its data folder: the genres, colour,
//! hype and moods it heard in each song, and the BPM it fitted to the whole song. They fill in
//! what no DJ app has for a song (a DJ app's own value wins, and your BPM wins over every other),
//! in the Library, the song panel, songs that fit and on sticks. Nothing of it is changed: its
//! collection.db is opened read-only (in Docker its folder is mounted read-only too), and writing
//! tags, Traktor or rekordbox stays its job. Read only from a version that keeps its results
//! this way (its 2.x, with the columns below); any other is left alone, quietly: Settings says
//! so, nothing else does.

use crate::paths::{self, join};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

/// the songs' table and the columns read from it
const NEEDS: [&str; 15] = [
    "path", "type", "error", "duration_sec", "bpm", "bpm_essentia", "genre", "genre_score", "genre_2", "genre_2_score", "genre_3", "genre_3_score", "color", "hype",
    "my_genre",
];
const MOODS: [(&str, &str); 5] = [("aggressive", "mood_aggressive"), ("happy", "mood_happy"), ("party", "mood_party"), ("relaxed", "mood_relaxed"), ("sad", "mood_sad")];

/// a song whose length is more than this far from the one it heard is another song now, at the
/// same path: its results aren't used
const SAME_LENGTH_SECS: f32 = 2.0;

/// what it heard in one song
#[derive(Clone, Debug, Default, Serialize)]
pub struct Song {
    /// its genre as it writes it into tags: one you gave the song on its page, else its own
    /// genres' (its "My genres"), else its top one and the next two where they score at least
    /// 0.7 of it ("Psytrance; Techno")
    pub genre: String,
    /// in Traktor's numbering, 1-7 = Red … Magenta (0 none)
    pub color: u8,
    pub hype: Option<u8>,
    /// the BPM fitted to the whole song; None while it still has the BPM measured before its 2.0
    pub bpm: Option<f32>,
    /// how aggressive, happy, party, relaxed and sad it sounds, 0-1
    pub moods: Vec<(&'static str, f32)>,
    #[serde(skip)]
    pub secs: f32,
}

impl Song {
    /// its first genre (what a stick gets: one genre a song)
    pub fn top_genre(&self) -> &str {
        self.genre.split(';').next().unwrap_or("").trim()
    }
}

#[derive(Default)]
pub struct Results {
    /// by path (paths::normcase, NFC)
    songs: HashMap<String, Song>,
    /// its version, as its settings.json has it
    version: String,
    /// why its results aren't read (a version or a collection this dubplate doesn't know); None
    /// when they are, or when it isn't on this computer
    why: Option<String>,
}

impl Results {
    /// its results for the song at `path`, if it heard that song: one whose length (where
    /// dubplate knows it) is the one it heard
    pub fn of(&self, path: &str, secs: Option<f32>) -> Option<&Song> {
        if self.songs.is_empty() {
            return None;
        }
        self.songs.get(&key(path)).filter(|s| secs.is_none_or(|l| l <= 0.0 || s.secs <= 0.0 || (l - s.secs).abs() <= SAME_LENGTH_SECS))
    }

    /// the same for a song on a stick or in a set: one of dubplate's set copies has its original's
    pub fn of_song(&self, copies: &HashMap<String, String>, path: &str, secs: Option<f32>) -> Option<&Song> {
        if self.songs.is_empty() {
            return None;
        }
        self.of(path, secs).or_else(|| crate::copy::Ledger::sources(copies, path).iter().find_map(|src| self.of(src, secs)))
    }

    pub fn len(&self) -> usize {
        self.songs.len()
    }
}

/// a path as it's looked up: the same file however it's spelled (its paths are NFC; on Windows
/// any case and either slash)
fn key(path: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    paths::normcase(&path.nfc().collect::<String>())
}

/// its results as they are now: read again when its collection or settings changed
pub fn results() -> Arc<Results> {
    let dir = crate::puppi3::data_dir();
    let (db, settings) = (join(&dir, "collection.db"), join(&dir, "settings.json"));
    let stamp = |p: &str| std::fs::metadata(p).ok().map(|m| (m.len(), m.modified().ok()));
    let now = (stamp(&db), stamp(&settings));
    let mut g = LOADED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if g.0.as_ref() == Some(&now) && g.2.is_none_or(|at| std::time::Instant::now() < at) {
        return g.1.clone();
    }
    if now.0.is_none() {
        *g = (Some(now), Arc::new(Results::default()), None);
        return g.1.clone();
    }
    match read(&db, &settings) {
        Ok(r) => *g = (Some(now), Arc::new(r), None),
        // busy, caught mid-write, or damaged: the last results stay (none: Settings says why), and
        // it's read again once it changes, or in a while
        Err(Again(e)) => {
            if g.1.songs.is_empty() {
                g.1 = Arc::new(Results { why: Some(format!("Its collection couldn't be read ({e}), so dubplate doesn't use its results for now.")), ..Default::default() });
            }
            g.0 = Some(now);
            g.2 = Some(std::time::Instant::now() + std::time::Duration::from_secs(30));
        }
    }
    g.1.clone()
}

type Stamp = Option<(u64, Option<std::time::SystemTime>)>;
/// what was read, the files' stamps then, and when to try again after reading failed
type Loaded = (Option<(Stamp, Stamp)>, Arc<Results>, Option<std::time::Instant>);
static LOADED: LazyLock<Mutex<Loaded>> = LazyLock::new(|| Mutex::new((None, Arc::new(Results::default()), None)));

/// reading it didn't work this time (it may next time), and why
struct Again(String);

/// its version is one dubplate reads: its 2.x (2.0 rewrote it, and how it keeps its results)
fn known(version: &str) -> bool {
    version.split('.').next().is_some_and(|m| m == "2") && version.contains('.')
}

fn read(db: &str, settings: &str) -> Result<Results, Again> {
    let version = std::fs::read_to_string(settings)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("app_version_seen").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    if !known(&version) {
        let why = if version.is_empty() {
            "Its version isn't known (open its page once), so dubplate doesn't read its results.".to_string()
        } else {
            format!("This dubplate doesn't know how its version {version} keeps its results, so it doesn't read them.")
        };
        return Ok(Results { version, why: Some(why), ..Default::default() });
    }
    let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let con = rusqlite::Connection::open_with_flags(db, flags).map_err(|e| Again(e.to_string()))?;
    let _ = con.busy_timeout(std::time::Duration::from_secs(2));
    songs(&con, version).map_err(|e| Again(e.to_string()))
}

/// the songs in its collection.db (its mixes and the songs it couldn't read left out)
fn songs(con: &rusqlite::Connection, version: String) -> rusqlite::Result<Results> {
    let has: Vec<String> = con.prepare("SELECT name FROM pragma_table_info('tracks')")?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    if let Some(missing) = NEEDS.iter().chain(MOODS.iter().map(|m| &m.1)).find(|c| !has.iter().any(|h| h == *c)) {
        let why = format!("Its collection (version {version}) has no “{missing}”, so dubplate doesn't read its results.");
        return Ok(Results { version, why: Some(why), ..Default::default() });
    }
    let cols = NEEDS.iter().chain(MOODS.iter().map(|m| &m.1)).copied().collect::<Vec<_>>().join(", ");
    let mut st = con.prepare(&format!("SELECT {cols} FROM tracks WHERE type = 'track' AND (error IS NULL OR error = '' OR error LIKE 'tags:%')"))?;
    let by_hand = genres_by_hand(con);
    let mut songs = HashMap::new();
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        let path: String = r.get(0)?;
        let text = |i: usize| -> String { r.get::<_, Option<String>>(i).ok().flatten().unwrap_or_default().trim().to_string() };
        let num = |i: usize| -> Option<f64> { r.get::<_, Option<f64>>(i).ok().flatten().filter(|x| x.is_finite()) };
        let mut genres = Vec::new();
        // (as its own rule: no top genre, none)
        for (g, s) in [(6, 7), (8, 9), (10, 11)].into_iter().filter(|_| !text(6).is_empty()) {
            let name = text(g);
            if !name.is_empty() {
                genres.push((name, num(s).unwrap_or(0.0) as f32));
            }
        }
        // (a BPM it hasn't fitted yet has no Essentia one kept beside it)
        let bpm = num(4).filter(|b| *b > 0.0 && num(5).is_some()).map(|b| b as f32);
        let color = text(12);
        let genre = by_hand.get(&path).cloned().filter(|g| !g.is_empty()).or_else(|| Some(text(14)).filter(|g| !g.is_empty())).unwrap_or_else(|| multi_genre(&genres));
        let song = Song {
            genre,
            color: crate::analysis::COLOR_NAMES.iter().position(|c| !c.is_empty() && c.eq_ignore_ascii_case(&color)).unwrap_or(0) as u8,
            hype: num(13).filter(|h| (1.0..=10.0).contains(h)).map(|h| h.round() as u8),
            bpm,
            moods: MOODS.iter().enumerate().filter_map(|(i, (name, _))| num(NEEDS.len() + i).map(|v| (*name, v as f32))).collect(),
            secs: num(3).unwrap_or(0.0) as f32,
        };
        songs.insert(key(&path), song);
    }
    Ok(Results { songs, version, why: None })
}

/// the genres you gave songs by hand on its page ({path: genre}; its `manual` table keeps each as
/// JSON, null for one taken back). None where it has no such table.
fn genres_by_hand(con: &rusqlite::Connection) -> HashMap<String, String> {
    let Ok(mut st) = con.prepare("SELECT path, value FROM manual WHERE field = 'genre'") else { return HashMap::new() };
    let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)));
    rows.map(|rows| {
        rows.flatten()
            .filter_map(|(p, v)| {
                let v = v?;
                let g = match serde_json::from_str::<Value>(&v) {
                    Ok(Value::String(g)) => g,
                    Ok(_) => return None,
                    Err(_) => v,
                };
                Some((p, g.trim().to_string()))
            })
            .collect()
    })
    .unwrap_or_default()
}

/// its genre line, as it writes it into tags: the top genre, then the second and third where
/// they score at least 0.7 of the top one and aren't a part of one already in
fn multi_genre(genres: &[(String, f32)]) -> String {
    let Some((top, score)) = genres.first() else { return String::new() };
    let overlaps = |a: &str, b: &str| {
        let (a, b) = (a.to_lowercase(), b.to_lowercase());
        a.contains(&b) || b.contains(&a)
    };
    let mut chosen = vec![top.as_str()];
    for (g, s) in &genres[1..] {
        if *score > 0.0 && *s >= 0.7 * score && !chosen.iter().any(|c| overlaps(g, c)) {
            chosen.push(g);
        }
    }
    chosen.join("; ")
}

/// Settings → DJ apps: whether its BPM is taken for songs no DJ app has one for (on unless
/// turned off)
pub fn bpm_on() -> bool {
    bpm_on_in(&crate::discover::load_settings())
}

pub fn bpm_on_in(settings: &serde_json::Map<String, Value>) -> bool {
    settings.get("puppi3_bpm").and_then(Value::as_bool) != Some(false)
}

/// the BPM a song is taken at instead of the one dubplate heard, and whether it's puppi3's:
/// yours (crate::bpmfix), else its fitted one where it's on, no DJ app has a BPM for the song
/// and dubplate heard another, or hasn't heard it yet (a stick analysing it gets its BPM)
pub fn tempo(yours: Option<f32>, app_bpm: bool, hers: Option<&Song>, heard: Option<f32>, on: bool) -> Option<(f32, bool)> {
    if let Some(b) = yours {
        return Some((b, false));
    }
    let b = hers?.bpm?;
    (on && !app_bpm && heard.is_none_or(|h| (b - h).abs() > 0.004)).then_some((b, true))
}

/// for Settings: how many songs it has results for, its version, why they aren't read
pub fn status() -> Value {
    let r = results();
    json!({
        "songs": r.songs.len(),
        "fitted": r.songs.values().filter(|s| s.bpm.is_some()).count(),
        "version": r.version,
        "why": r.why,
        "bpm_on": bpm_on(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collection(dir: &std::path::Path, version: &str, columns_left_out: &[&str]) -> (String, String) {
        let db = dir.join("collection.db");
        let con = rusqlite::Connection::open(&db).unwrap();
        let cols: Vec<String> = ["path TEXT PRIMARY KEY", "folder TEXT", "type TEXT", "error TEXT", "duration_sec REAL", "bpm REAL", "bpm_essentia REAL", "genre TEXT", "genre_score REAL", "genre_2 TEXT", "genre_2_score REAL", "genre_3 TEXT", "genre_3_score REAL", "color TEXT", "hype INTEGER", "my_genre TEXT", "mood_aggressive REAL", "mood_happy REAL", "mood_party REAL", "mood_relaxed REAL", "mood_sad REAL", "size INTEGER", "mtime INTEGER"]
            .iter()
            .filter(|c| !columns_left_out.iter().any(|l| c.starts_with(&format!("{l} "))))
            .map(|c| c.to_string())
            .collect();
        con.execute(&format!("CREATE TABLE tracks ({})", cols.join(", ")), []).unwrap();
        if columns_left_out.is_empty() {
            let add = "INSERT INTO tracks (path, type, error, duration_sec, bpm, bpm_essentia, genre, genre_score, genre_2, genre_2_score, genre_3, genre_3_score, color, hype, mood_aggressive, mood_happy, mood_party, mood_relaxed, mood_sad) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0.9, 0.1, 0.8, 0.05, 0.2)";
            let row = |p: &str, t: &str, err: Option<&str>, secs: f64, bpm: f64, ess: Option<f64>, g: [(&str, f64); 3], color: &str, hype: Option<i64>| {
                con.execute(add, rusqlite::params![p, t, err, secs, bpm, ess, g[0].0, g[0].1, g[1].0, g[1].1, g[2].0, g[2].1, color, hype]).unwrap();
            };
            row("/m/a.flac", "track", None, 300.0, 145.0, Some(72.5), [("Psytrance", 0.6), ("Techno", 0.45), ("Dark Psytrance", 0.44)], "Red", Some(8));
            row("/m/b.mp3", "track", None, 200.0, 128.0, None, [("House", 0.5), ("Tech House", 0.2), ("", 0.0)], "yellow", Some(4));
            row("/m/c.flac", "track", Some("tags: no title"), 180.0, 140.0, Some(140.0), [("", 0.0), ("", 0.0), ("", 0.0)], "", None);
            row("/m/mix.flac", "dj_mix", None, 3600.0, 145.0, Some(145.0), [("Psytrance", 0.6), ("", 0.0), ("", 0.0)], "Red", Some(9));
            row("/m/broken.flac", "track", Some("can't decode"), 0.0, 0.0, None, [("", 0.0), ("", 0.0), ("", 0.0)], "", None);
            // (its paths are NFC: "é" as one character)
            row("/m/Caf\u{e9}.flac", "track", None, 240.0, 174.0, Some(87.0), [("Drum n Bass", 0.7), ("", 0.0), ("", 0.0)], "Magenta", Some(10));
        }
        if columns_left_out.is_empty() {
            // a genre given by hand on its page, one taken back, and one of its own genres
            con.execute("CREATE TABLE manual (path TEXT, field TEXT, value TEXT, was TEXT, at TEXT, PRIMARY KEY (path, field))", []).unwrap();
            con.execute(r#"INSERT INTO manual VALUES ('/m/b.mp3', 'genre', '"Deep House"', NULL, ''), ('/m/a.flac', 'genre', 'null', NULL, ''), ('/m/b.mp3', 'color', '"Red"', NULL, '')"#, []).unwrap();
            con.execute("UPDATE tracks SET my_genre = 'Darkpsy' WHERE path = ?1", ["/m/Caf\u{e9}.flac"]).unwrap();
        }
        let settings = dir.join("settings.json");
        std::fs::write(&settings, format!(r#"{{"mode": "full", "app_version_seen": "{version}"}}"#)).unwrap();
        (db.to_string_lossy().into_owned(), settings.to_string_lossy().into_owned())
    }

    #[test]
    fn reads_its_genres_colours_hype_moods_and_fitted_bpm() {
        let dir = tempfile::tempdir().unwrap();
        let (db, settings) = collection(dir.path(), "2.0.1", &[]);
        let Ok(r) = read(&db, &settings) else { panic!("read") };
        assert_eq!((r.why.as_deref(), r.len()), (None, 4), "its mixes and the songs it couldn't read are left out; a tags problem isn't one");
        let a = r.of("/m/a.flac", None).unwrap();
        // the third has the first in its name: not taken as well (its own rule)
        assert_eq!((a.genre.as_str(), a.top_genre(), a.color, a.hype, a.bpm), ("Psytrance; Techno", "Psytrance", 1, Some(8), Some(145.0)));
        assert_eq!(a.moods[0], ("aggressive", 0.9));
        let b = r.of("/m/b.mp3", None).unwrap();
        assert_eq!((b.genre.as_str(), b.color, b.bpm), ("Deep House", 3, None), "your genre on its page first; a BPM it hasn't fitted yet isn't taken; colours in any case");
        assert_eq!(r.of("/m/Caf\u{e9}.flac", None).map(|s| s.top_genre()), Some("Darkpsy"), "then its own genres");
        assert!(r.of("/m/c.flac", None).unwrap().genre.is_empty());
        // the same song by its length; another one at that path isn't
        assert!(r.of("/m/a.flac", Some(301.5)).is_some());
        assert!(r.of("/m/a.flac", Some(240.0)).is_none());
        assert!(r.of("/m/Cafe\u{301}.flac", Some(240.0)).is_some(), "a path spelled with a combining accent is the same file");
        assert!(r.of("/m/other.flac", None).is_none());
        // a set copy has its original's
        let copies: HashMap<String, String> = [(paths::normcase("/m/set/a.flac"), "/m/a.flac".to_string())].into();
        assert_eq!(r.of_song(&copies, "/m/set/a.flac", None).map(|s| s.hype), Some(Some(8)));
    }

    #[test]
    fn steps_aside_for_a_version_or_a_collection_it_doesnt_know() {
        for v in ["1.5.0", "3.0.0", "", "2"] {
            let dir = tempfile::tempdir().unwrap();
            let (db, settings) = collection(dir.path(), v, &[]);
            let Ok(r) = read(&db, &settings) else { panic!("read") };
            assert!(r.why.is_some() && r.len() == 0, "{v}");
        }
        let dir = tempfile::tempdir().unwrap();
        let (db, settings) = collection(dir.path(), "2.1.0", &["bpm_essentia"]);
        let Ok(r) = read(&db, &settings) else { panic!("read") };
        assert!(r.why.as_deref().is_some_and(|w| w.contains("bpm_essentia")) && r.len() == 0);
        assert!(known("2.0.0b2") && known("2.1.0") && !known("20.1"));
    }

    #[test]
    fn its_bpm_only_where_yours_and_the_dj_apps_arent() {
        let hers = Song { bpm: Some(150.0), ..Default::default() };
        assert_eq!(tempo(Some(151.0), false, Some(&hers), Some(75.0), true), Some((151.0, false)), "yours first");
        assert_eq!(tempo(None, false, Some(&hers), Some(75.0), true), Some((150.0, true)));
        assert_eq!(tempo(None, true, Some(&hers), Some(75.0), true), None, "a DJ app's BPM wins");
        assert_eq!(tempo(None, false, Some(&hers), Some(150.0), true), None, "the one heard: nothing changes (nor the stick's saved analysis)");
        assert_eq!(tempo(None, false, Some(&hers), None, true), Some((150.0, true)), "not heard yet: a stick analysing it gets its BPM");
        assert_eq!(tempo(None, false, Some(&hers), Some(75.0), false), None, "turned off");
        assert!(bpm_on_in(&serde_json::Map::new()) && !bpm_on_in(json!({"puppi3_bpm": false}).as_object().unwrap()));
    }
}
