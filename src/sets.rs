//! Your sets in Mixxx: every set dubplate copied to a folder or put on a stick, in one
//! iTunes-style XML file that Mixxx shows in its sidebar (right-click iTunes → Choose Library…,
//! once). Its playlists name your own files, not the copies, so Mixxx plays them with the cues
//! and grids it already has, also when the stick is unplugged. Nothing is written into Mixxx.
//!
//! The sets built in Set ("Your sets", my-sets.json) go into the same file, before the copied ones;
//! a copied set with the name of one built in Set is that set, so it's listed once.

use crate::paths::{self, join};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SetSong {
    pub path: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub album: String,
    /// the line as the list had it, when it was more than artist and title (sets built in Set)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// the file is a best guess for the line (opened again, it says so)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub guess: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Set {
    pub name: String,
    /// where it was copied to (one set per place: copying there again replaces it)
    pub dest: String,
    /// when, in seconds since 1970 (0 = before dubplate kept its sets)
    #[serde(default)]
    pub at: u64,
    pub songs: Vec<SetSong>,
}

static LOCK: Mutex<()> = Mutex::new(());

fn file() -> String {
    paths::data_file("sets.json")
}

/// the file to choose in Mixxx
pub fn xml_file() -> String {
    join(&paths::app_dir(), "dubplate sets for Mixxx.xml")
}

/// the saved sets; None when there's no file yet. A file that can't be read is an error, never
/// taken for "none yet" (that would write over the sets in it)
fn load() -> Result<Option<Vec<Set>>, String> {
    let f = file();
    let text = match crate::home::read_string("sets.json") {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Couldn't read {f} ({e}).")),
    };
    serde_json::from_str(&text).map(Some).map_err(|e| format!("{f} is damaged ({e}): dubplate leaves it as it is."))
}

/// the artist, title and album the library has for these files (its tags), over what was given
fn names_from_library(lib: &crate::library::Library, songs: &mut [SetSong]) {
    let mut at: HashMap<String, Vec<usize>> = HashMap::new();
    for (k, x) in songs.iter().enumerate() {
        at.entry(x.path.clone()).or_default().push(k);
    }
    lib.each(|t| {
        for k in at.get(&t.path).into_iter().flatten() {
            let x = &mut songs[*k];
            if !t.title.trim().is_empty() {
                (x.artist, x.title, x.album) = (t.artist.clone(), t.title.clone(), t.album.clone());
            }
        }
    });
}

fn save(sets: &[Set]) -> std::io::Result<()> {
    crate::home::write("sets.json", &serde_json::to_vec(sets).unwrap_or_default())?;
    // the sets built in Set can't be read: Mixxx's file stays as it was, never without them
    match load_mine() {
        Ok(mine) => write_xml(&mine, sets),
        Err(_) => Ok(()),
    }
}

/// the names of the sets built in Set that Mixxx gets (those with a song in the library): a copied
/// set with one of these names is that set
fn built_names(mine: &[MySet]) -> std::collections::HashSet<String> {
    mine.iter().filter(|m| m.songs.iter().any(|x| !x.path.is_empty())).map(|m| m.name.trim().to_lowercase()).collect()
}

/// the file Mixxx reads: the sets built in Set (their songs found in the library), then the copied
/// ones that aren't one of them by name
fn write_xml(mine: &[MySet], copied: &[Set]) -> std::io::Result<()> {
    paths::write_atomic(&xml_file(), itunes_xml(&for_mixxx(mine, copied)).as_bytes())
}

fn for_mixxx(mine: &[MySet], copied: &[Set]) -> Vec<Set> {
    let names = built_names(mine);
    let mut mine: Vec<&MySet> = mine.iter().collect();
    mine.sort_by_key(|m| std::cmp::Reverse(m.at)); // newest change first
    let built = mine.into_iter().map(|m| Set {
        name: m.name.clone(),
        dest: String::new(),
        at: m.at,
        songs: m.songs.iter().filter(|x| !x.path.is_empty()).cloned().collect(),
    });
    built.filter(|s| !s.songs.is_empty()).chain(copied.iter().filter(|s| !names.contains(&s.name.trim().to_lowercase())).cloned()).collect()
}

/// the sets so far; the first time, the folders dubplate copied to before it kept its sets (from
/// what it remembers copying where: the songs whose copy is still there, in the copies' name
/// order, which is the set's order when they're numbered)
fn current(lib: &crate::library::Library) -> Result<Vec<Set>, String> {
    if let Some(v) = load()? {
        return Ok(v);
    }
    let mut sets: Vec<Set> = crate::copy::Ledger::all()
        .into_iter()
        .filter_map(|(dest, pairs)| {
            let mut pairs: Vec<(String, String)> = pairs.into_iter().filter(|(src, copy)| paths::isfile(src) && paths::isfile(copy)).collect();
            pairs.sort_by_cached_key(|(_, copy)| paths::basename(copy).to_lowercase());
            let mut songs: Vec<SetSong> = pairs.into_iter().map(|(src, _)| SetSong { path: src, ..Default::default() }).collect();
            names_from_library(lib, &mut songs);
            (!songs.is_empty()).then(|| Set { name: paths::basename(&dest).to_string(), dest, at: 0, songs })
        })
        .collect();
    sets.sort_by_cached_key(|s| s.name.to_lowercase());
    save(&sets).map_err(|e| format!("Couldn't save the list of your sets ({e})."))?;
    Ok(sets)
}

/// a set was copied to `dest` (a folder, or a stick's playlist folder): it's the newest set, in
/// place of the one copied there before
pub fn remember(lib: &crate::library::Library, name: &str, dest: &str, mut songs: Vec<SetSong>) {
    if songs.is_empty() {
        return;
    }
    names_from_library(lib, &mut songs);
    let _g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Ok(mut sets) = current(lib) else { return };
    let key = paths::normcase(dest);
    sets.retain(|s| paths::normcase(&s.dest) != key);
    let name = if name.trim().is_empty() { paths::basename(dest) } else { name.trim() };
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    sets.insert(0, Set { name: name.to_string(), dest: dest.to_string(), at, songs });
    let _ = save(&sets);
}

/// Settings → DJ apps → Mixxx: the sets and the file; `forget` (a set's dest) takes one out
pub fn view(lib: &crate::library::Library, forget: Option<&str>) -> Value {
    let _g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut sets = match current(lib) {
        Ok(v) => v,
        Err(e) => return json!({"file": xml_file(), "sets": [], "error": e}),
    };
    let mut error = None;
    if let Some(f) = forget {
        sets.retain(|s| s.dest != f);
        if let Err(e) = save(&sets) {
            error = Some(format!("Couldn't save the list ({e})."));
        }
    } else if !paths::isfile(&xml_file()) {
        let _ = save(&sets);
    }
    let mut mine = load_mine().unwrap_or_else(|e| {
        error.get_or_insert(e);
        Vec::new()
    });
    mine.sort_by_key(|m| std::cmp::Reverse(m.at));
    let names = built_names(&mine);
    let rows: Vec<Value> = sets
        .iter()
        .map(|s| {
            let gone = s.songs.iter().filter(|x| !paths::isfile(&x.path)).count();
            let shadowed = names.contains(&s.name.trim().to_lowercase());
            json!({"name": s.name, "dest": s.dest, "at": s.at, "songs": s.songs.len(), "gone": gone, "shadowed": shadowed})
        })
        .collect();
    let mine: Vec<Value> = mine
        .iter()
        .map(|m| {
            let found: Vec<&SetSong> = m.songs.iter().filter(|x| !x.path.is_empty()).collect();
            let gone = found.iter().filter(|x| !paths::isfile(&x.path)).count();
            json!({"id": m.id, "name": m.name, "at": m.at, "songs": found.len(), "gone": gone, "missing": m.songs.len() - found.len()})
        })
        .collect();
    json!({"file": xml_file(), "sets": rows, "mine": mine, "error": error})
}

// ---- the sets built in Set: "Your sets"

/// a set built in Set: its songs in order; a song not in the library (yet) has no path
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct MySet {
    pub id: String,
    pub name: String,
    /// last changed, in seconds since 1970
    #[serde(default)]
    pub at: u64,
    #[serde(default)]
    pub songs: Vec<SetSong>,
    /// how it's played, when you said (Set's "Plays at")
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play: Option<Play>,
    /// songs that can stand in for one of its songs (Set's spares), by that song's file
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub spares: BTreeMap<String, Vec<SetSong>>,
}

/// at most this many spares for one song
pub const MAX_SPARES: usize = 4;

/// spares only for the set's songs, a few each, none of them the set's own
fn clean_spares(songs: &[SetSong], spares: BTreeMap<String, Vec<SetSong>>) -> BTreeMap<String, Vec<SetSong>> {
    let ours: std::collections::HashSet<&str> = songs.iter().map(|s| s.path.as_str()).filter(|p| !p.is_empty()).collect();
    spares
        .into_iter()
        .filter(|(k, _)| ours.contains(k.as_str()))
        .map(|(k, list)| {
            let mut seen = std::collections::HashSet::new();
            let list: Vec<SetSong> = list.into_iter().filter(|s| !s.path.is_empty() && !ours.contains(s.path.as_str()) && seen.insert(s.path.clone())).take(MAX_SPARES).collect();
            (k, list)
        })
        .filter(|(_, l)| !l.is_empty())
        .collect()
}

/// how a set is played: at a tempo (BPM, 0: each song at its own), the same throughout or going
/// from `from` to `to` over the set; with the decks' key lock (Master Tempo) on or off; and their
/// tempo range (± percent)
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Play {
    #[serde(default)]
    pub from: f32,
    #[serde(default)]
    pub to: f32,
    #[serde(default)]
    pub lock: bool,
    #[serde(default)]
    pub range: u8,
}

impl Play {
    /// as the page sent it, within what decks and dance music do (a tempo of 40-300 or none, a
    /// range of 4-100 %)
    pub fn from_json(v: &Value) -> Option<Play> {
        let bpm = |k: &str| v.get(k).and_then(Value::as_f64).filter(|b| (40.0..=300.0).contains(b)).map_or(0.0, |b| (b * 100.0).round() as f32 / 100.0);
        let range = v.get("range").and_then(Value::as_u64).and_then(|r| u8::try_from(r).ok()).filter(|r| (4..=100).contains(r)).unwrap_or(10);
        v.is_object().then(|| Play { from: bpm("from"), to: bpm("to"), lock: v.get("lock").and_then(Value::as_bool).unwrap_or(true), range })
    }
}

/// at most this many songs in one set, and this long a name
pub const MAX_SONGS: usize = 5000;
const MAX_NAME: usize = 200;

fn mine_file() -> String {
    paths::data_file("my-sets.json")
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// the sets built in Set (none yet: empty). A file that can't be read is an error, never "none"
fn load_mine() -> Result<Vec<MySet>, String> {
    let f = mine_file();
    let text = match crate::home::read_string("my-sets.json") {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Couldn't read {f} ({e}).")),
    };
    serde_json::from_str(&text).map_err(|e| format!("{f} is damaged ({e}): dubplate leaves it as it is."))
}

fn save_mine(mine: &[MySet]) -> Result<(), String> {
    crate::home::write("my-sets.json", &serde_json::to_vec(mine).unwrap_or_default()).map_err(|e| format!("Couldn't save your sets ({e})."))?;
    // the copied sets as they are (unreadable: left out of Mixxx's file until they can be read)
    let copied = load().ok().flatten().unwrap_or_default();
    write_xml(mine, &copied).map_err(|e| format!("Your sets are saved, but the file for Mixxx couldn't be written ({e})."))
}

fn new_id(mine: &[MySet]) -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let mut k = 0u32;
    loop {
        let id = format!("{:x}{k:x}", t / 1000);
        if !mine.iter().any(|m| m.id == id) {
            return id;
        }
        k += 1;
    }
}

/// a name as the user typed it, cut to MAX_NAME characters; none: "New set"
fn clean_name(name: &str) -> String {
    let n: String = name.trim().chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
    if n.trim().is_empty() { "New set".into() } else { n.trim().to_string() }
}

/// Set → Your sets: the ones built in Set, newest change first, and the ones copied before (to
/// open one as a set of its own)
pub fn mine_view(lib: &crate::library::Library) -> Value {
    let _g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (mut mine, error) = match load_mine() {
        Ok(v) => (v, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    mine.sort_by_key(|m| std::cmp::Reverse(m.at));
    let copied = current(lib).unwrap_or_default();
    let names = built_names(&mine);
    json!({
        "sets": mine.iter().map(|m| json!({"id": m.id, "name": m.name, "at": m.at, "songs": m.songs.len(), "missing": m.songs.iter().filter(|x| x.path.is_empty()).count()})).collect::<Vec<_>>(),
        "copied": copied.iter().filter(|s| !names.contains(&s.name.trim().to_lowercase())).map(|s| json!({"name": s.name, "dest": s.dest, "at": s.at, "songs": s.songs.len()})).collect::<Vec<_>>(),
        "error": error,
    })
}

/// one set's songs: a set built in Set (`id`), or one copied before (`dest`)
pub fn mine_get(lib: &crate::library::Library, id: &str, dest: &str) -> Value {
    let _g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !id.is_empty() {
        return match load_mine() {
            Err(e) => json!({"error": e}),
            Ok(mine) => match mine.into_iter().find(|m| m.id == id) {
                Some(m) => json!({"set": m}),
                None => json!({"error": "That set isn't there any more (deleted in another window?)."}),
            },
        };
    }
    match current(lib) {
        Err(e) => json!({"error": e}),
        Ok(sets) => match sets.into_iter().find(|s| s.dest == dest) {
            Some(s) => json!({"set": {"id": "", "name": s.name, "at": s.at, "songs": s.songs}}),
            None => json!({"error": "That set isn't there any more."}),
        },
    }
}

/// save a set built in Set: `id` empty (or a set deleted since) makes a new one; `play` None
/// keeps how it's played as it was (Some(None): not said). Returns its id
#[cfg(test)]
pub fn mine_save(id: &str, name: &str, songs: Vec<SetSong>, play: Option<Option<Play>>) -> Value {
    mine_save_with(id, name, songs, play, None)
}

/// mine_save, and the set's spares (None: as they were, for the songs still in it)
pub fn mine_save_with(id: &str, name: &str, songs: Vec<SetSong>, play: Option<Option<Play>>, spares: Option<BTreeMap<String, Vec<SetSong>>>) -> Value {
    let _g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut mine = match load_mine() {
        Ok(v) => v,
        Err(e) => return json!({"error": e}),
    };
    let mut songs = songs;
    songs.truncate(MAX_SONGS);
    let (name, at) = (clean_name(name), now());
    let id = match mine.iter_mut().find(|m| !id.is_empty() && m.id == id) {
        Some(m) => {
            let spares = clean_spares(&songs, spares.unwrap_or_else(|| std::mem::take(&mut m.spares)));
            (m.name, m.at, m.songs, m.spares) = (name, at, songs, spares);
            if let Some(p) = play {
                m.play = p;
            }
            m.id.clone()
        }
        None => {
            let id = new_id(&mine);
            let spares = clean_spares(&songs, spares.unwrap_or_default());
            mine.push(MySet { id: id.clone(), name, at, songs, play: play.flatten(), spares });
            id
        }
    };
    match save_mine(&mine) {
        Ok(()) => json!({"id": id, "at": at}),
        Err(e) => json!({"error": e, "id": id}),
    }
}

/// take a set built in Set out of Your sets (and Mixxx's file); its songs stay where they are
pub fn mine_delete(id: &str) -> Value {
    let _g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut mine = match load_mine() {
        Ok(v) => v,
        Err(e) => return json!({"error": e}),
    };
    let n = mine.len();
    mine.retain(|m| m.id != id);
    if mine.len() == n {
        return json!({"ok": true});
    }
    match save_mine(&mine) {
        Ok(()) => json!({"ok": true}),
        Err(e) => json!({"error": e}),
    }
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            // characters XML 1.0 can't hold at all
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => o.push(c),
        }
    }
    o
}

/// the sets as an iTunes library: each file once under Tracks, each set a playlist, newest first.
/// No "Music Folder" key: Mixxx then takes the file:// locations as they are.
pub fn itunes_xml(sets: &[Set]) -> String {
    use std::fmt::Write;
    let mut tracks = String::new();
    let mut lists = String::new();
    let mut ids: HashMap<&str, usize> = HashMap::new();
    for (k, set) in sets.iter().enumerate() {
        let mut items = String::new();
        for s in &set.songs {
            let next = ids.len() + 1;
            let id = *ids.entry(s.path.as_str()).or_insert_with(|| {
                let name = if s.title.trim().is_empty() { paths::splitext(paths::basename(&s.path)).0.to_string() } else { s.title.clone() };
                let _ = write!(tracks, "\t\t<key>{next}</key>\n\t\t<dict>\n\t\t\t<key>Track ID</key><integer>{next}</integer>\n\t\t\t<key>Name</key><string>{}</string>\n", esc(&name));
                if !s.artist.is_empty() {
                    let _ = writeln!(tracks, "\t\t\t<key>Artist</key><string>{}</string>", esc(&s.artist));
                }
                if !s.album.is_empty() {
                    let _ = writeln!(tracks, "\t\t\t<key>Album</key><string>{}</string>", esc(&s.album));
                }
                let _ = write!(
                    tracks,
                    "\t\t\t<key>Track Type</key><string>File</string>\n\t\t\t<key>Location</key><string>{}</string>\n\t\t</dict>\n",
                    esc(&crate::playlists::file_url(&s.path))
                );
                next
            });
            let _ = writeln!(items, "\t\t\t\t<dict><key>Track ID</key><integer>{id}</integer></dict>");
        }
        let _ = write!(
            lists,
            "\t\t<dict>\n\t\t\t<key>Name</key><string>{}</string>\n\t\t\t<key>Playlist ID</key><integer>{}</integer>\n\t\t\t<key>Playlist Persistent ID</key><string>{:016X}</string>\n\t\t\t<key>All Items</key><true/>\n\t\t\t<key>Playlist Items</key>\n\t\t\t<array>\n{items}\t\t\t</array>\n\t\t</dict>\n",
            esc(&set.name),
            k + 1,
            0xD0B0_0000_0000_0000u64 + k as u64 + 1
        );
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Major Version</key><integer>1</integer>\n\t<key>Minor Version</key><integer>1</integer>\n\t<key>Application Version</key><string>dubplate {}</string>\n\t<key>Tracks</key>\n\t<dict>\n{tracks}\t</dict>\n\t<key>Playlists</key>\n\t<array>\n{lists}\t</array>\n</dict>\n</plist>\n",
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_set_keeps_its_playing_tempo_until_the_page_changes_it() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path().join("app"));
        let song = SetSong { path: "/m/1.mp3".into(), title: "T".into(), ..Default::default() };
        let play = Play::from_json(&json!({"from": 140, "to": 150.556, "lock": false, "range": 16}));
        assert_eq!(play, Some(Play { from: 140.0, to: 150.56, lock: false, range: 16 }));
        let id = mine_save("", "Friday", vec![song.clone()], Some(play.clone()))["id"].as_str().unwrap().to_string();
        let saved = || load_mine().unwrap().into_iter().find(|m| m.id == id).unwrap().play;
        assert_eq!(saved(), play);
        // the page sent none: kept; it sent null: gone
        mine_save(&id, "Friday", vec![song.clone()], None);
        assert_eq!(saved(), play);
        mine_save(&id, "Friday", vec![song], Some(Play::from_json(&Value::Null)));
        assert_eq!(saved(), None);
    }

    #[test]
    fn spares_follow_their_song_and_stay_out_of_the_set() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path().join("app"));
        let s = |p: &str| SetSong { path: p.into(), title: p.into(), ..Default::default() };
        let (a, b) = (s("/m/a.mp3"), s("/m/b.mp3"));
        let spares: BTreeMap<String, Vec<SetSong>> = [
            // one of the set's own songs, one twice, one with no file: left out; a few at most
            ("/m/a.mp3".to_string(), vec![s("/m/x.mp3"), s("/m/b.mp3"), s("/m/x.mp3"), s(""), s("/m/y.mp3"), s("/m/z1.mp3"), s("/m/z2.mp3"), s("/m/z3.mp3")]),
            // a song that isn't in the set: none
            ("/m/gone.mp3".to_string(), vec![s("/m/y.mp3")]),
        ]
        .into();
        let id = mine_save_with("", "Friday", vec![a.clone(), b.clone()], None, Some(spares))["id"].as_str().unwrap().to_string();
        let saved = || load_mine().unwrap().into_iter().find(|m| m.id == id).unwrap().spares;
        let paths = |m: BTreeMap<String, Vec<SetSong>>| m.into_iter().map(|(k, v)| (k, v.into_iter().map(|s| s.path).collect::<Vec<_>>())).collect::<Vec<_>>();
        assert_eq!(paths(saved()), vec![("/m/a.mp3".into(), vec!["/m/x.mp3".into(), "/m/y.mp3".into(), "/m/z1.mp3".into(), "/m/z2.mp3".into()])]);
        // moved in the set: they stay with their song; not said: as they were
        mine_save_with(&id, "Friday", vec![b.clone(), a.clone()], None, None);
        assert_eq!(saved().get("/m/a.mp3").map(Vec::len), Some(4));
        // a spare that's in the set now isn't one; a song taken out takes its spares
        mine_save_with(&id, "Friday", vec![b.clone(), a, s("/m/x.mp3")], None, None);
        assert_eq!(saved().get("/m/a.mp3").map(Vec::len), Some(3));
        mine_save_with(&id, "Friday", vec![b], None, None);
        assert!(saved().is_empty());
    }

    #[test]
    fn a_playing_tempo_stays_within_what_decks_do() {
        let none = Play { from: 0.0, to: 0.0, lock: true, range: 10 };
        assert_eq!(Play::from_json(&json!({"from": 20, "to": "x", "range": 3})), Some(none.clone()));
        assert_eq!(Play::from_json(&json!({"from": 301, "range": 300})), Some(none.clone()));
        assert_eq!(Play::from_json(&json!({})), Some(none));
        assert_eq!(Play::from_json(&json!(5)), None);
    }

    #[test]
    fn mixxx_gets_built_sets_first_and_a_copied_one_of_the_same_name_once() {
        let song = |p: &str| SetSong { path: p.into(), title: "T".into(), ..Default::default() };
        let mine = vec![
            MySet { id: "a".into(), name: "Friday".into(), at: 2, songs: vec![song("/m/1.mp3"), song(""), song("/m/2.mp3")], play: None, ..Default::default() },
            MySet { id: "b".into(), name: "Nothing found".into(), at: 1, songs: vec![song("")], play: None, ..Default::default() },
        ];
        let copied = vec![
            Set { name: "friday ".into(), dest: "/stick/Friday".into(), at: 3, songs: vec![song("/m/1.mp3")] },
            Set { name: "Nothing found".into(), dest: "/y".into(), at: 1, songs: vec![song("/m/4.mp3")] },
            Set { name: "Old gig".into(), dest: "/x".into(), at: 1, songs: vec![song("/m/3.mp3")] },
        ];
        let v = for_mixxx(&mine, &copied);
        let names: Vec<&str> = v.iter().map(|s| s.name.as_str()).collect();
        // no empty playlist; the copied Friday is the built one; a built set with nothing in the library
        // doesn't hide the copied one of its name
        assert_eq!(names, ["Friday", "Nothing found", "Old gig"]);
        assert_eq!(v[0].songs.len(), 2, "songs not in the library are left out");
    }

    #[test]
    fn set_names_are_trimmed_cut_and_never_empty() {
        assert_eq!(clean_name("  Friday\n late "), "Friday late");
        assert_eq!(clean_name("   "), "New set");
        assert_eq!(clean_name(&"x".repeat(500)).chars().count(), MAX_NAME);
    }

    #[test]
    fn itunes_xml_lists_each_file_once_and_escapes() {
        let song = |p: &str, t: &str| SetSong { path: p.into(), artist: "A & B".into(), title: t.into(), ..Default::default() };
        let sets = vec![
            Set { name: "Friday <late>".into(), dest: "/x".into(), at: 1, songs: vec![song("/m/one song.mp3", "One"), song("/m/two.flac", "")] },
            Set { name: "Other".into(), dest: "/y".into(), at: 0, songs: vec![song("/m/two.flac", ""), song("/m/one song.mp3", "One")] },
        ];
        let x = itunes_xml(&sets);
        assert_eq!(x.matches("<key>Track ID</key><integer>").count(), 2 + 4, "2 tracks, 4 playlist items");
        assert!(x.contains("<string>file://localhost/m/one%20song.mp3</string>"));
        assert!(x.contains("<key>Name</key><string>two</string>"), "no title: the file's name");
        assert!(x.contains("<string>A &amp; B</string>"));
        assert!(x.contains("<string>Friday &lt;late&gt;</string>"));
        // the second set lists the same two tracks the other way round
        let other = &x[x.find("<string>Other</string>").unwrap()..];
        let a = other.find("<integer>2</integer></dict>").unwrap();
        let b = other.find("<integer>1</integer></dict>").unwrap();
        assert!(a < b);
        assert!(!x.contains("Music Folder"));
    }
}
