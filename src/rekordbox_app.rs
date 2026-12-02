//! rekordbox, the DJ app (rekordbox.rs makes the sticks): its playlists as song lists, "already
//! has it", and its beat grids, keys and cue points for songs that go on a stick. Read from
//! - master.db (rekordbox 6 and 7): a private copy, unlocked with the passphrase every rekordbox
//!   uses. rekordbox's own file is only read (copied), so rekordbox may be open.
//! - or a rekordbox XML (rekordbox: File → Export Collection in xml format; DJUCED, Cross DJ and
//!   Lexicon write the same kind of file)
//!
//! master.db keeps no beat grids: they are in rekordbox's analysis files
//! (share/PIONEER/USBANLZ/…/ANLZ0000.DAT next to master.db), read for a song the first time it's
//! looked up.

use crate::paths::{self, join};
use crate::traktor::{Collection, Cue, Entry, Nml, Playlist};
use rusqlite::types::ValueRef;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// master.db's passphrase, the same in every rekordbox 6 and 7 (rbxport's rbl-db keeps it wrapped,
/// as rekordbox's agent does: REKORDBOX_DP; this is it unwrapped)
const PASSPHRASE: &str = "402fd482c38817c35ffa8ffb8c7d93143b749e7d315df7a81732a1ff43608497";

// ---------------------------------------------------------------------------- shared

/// rekordbox's track colour (1 Pink, 2 Red, 3 Orange, 4 Yellow, 5 Green, 6 Aqua, 7 Blue, 8 Purple)
/// as Traktor's (1-7: Red, Orange, Yellow, Green, Blue, Violet, Magenta)
fn traktor_color(rb: i64) -> u8 {
    match rb {
        1 => 7,
        2 => 1,
        3 => 2,
        4 => 3,
        5 => 4,
        6 | 7 => 5,
        8 => 6,
        _ => 0,
    }
}

/// stars from rekordbox's rating: 0-5 in master.db, 0-255 (51 a star) in its XML
fn stars(r: i64) -> u8 {
    if r <= 5 {
        r.max(0) as u8
    } else {
        ((r.min(255) + 25) / 51) as u8
    }
}

/// a hot cue's colour as rekordbox numbers them (1-64, the colours decks show; 0 = the pad's
/// own) as RGB, for Cue.color: traktor::hot_cue_code turns it back into the same number
fn code_rgb(code: i64) -> Option<u32> {
    let code = u8::try_from(code).ok().filter(|c| (1..=64).contains(c))?;
    let [r, g, b] = rbl_anlz::cues::export_colour(code, 5);
    Some(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b))
}

pub(crate) fn usable_bpm(b: f64) -> Option<f64> {
    (b.is_finite() && b > 20.0 && b < 400.0).then_some(b)
}

/// a file on a disk ("C:/…", "/Users/…", "//server/…"), not a song from a streaming service
pub(crate) fn is_file_path(p: &str) -> bool {
    let b = p.as_bytes();
    p.starts_with('/') || p.starts_with('\\') || (b.len() > 2 && b[1] == b':' && b[0].is_ascii_alphabetic())
}

// ---------------------------------------------------------------------------- master.db

/// a column as text, however SQLite holds it (rekordbox's ids are text, but not always)
pub(crate) fn text(r: &rusqlite::Row, i: usize) -> String {
    match r.get_ref(i) {
        Ok(ValueRef::Text(t)) => String::from_utf8_lossy(t).trim().to_string(),
        Ok(ValueRef::Integer(n)) => n.to_string(),
        _ => String::new(),
    }
}

pub(crate) fn int(r: &rusqlite::Row, i: usize) -> i64 {
    match r.get_ref(i) {
        Ok(ValueRef::Integer(n)) => n,
        Ok(ValueRef::Real(f)) => f as i64,
        Ok(ValueRef::Text(t)) => std::str::from_utf8(t).ok().and_then(|s| s.trim().parse::<f64>().ok()).map_or(0, |f| f as i64),
        _ => 0,
    }
}

/// SQLCipher finishes setting itself up after SQLite says it's ready, and a key given on another
/// thread in that moment fails: wait for a throwaway one to work first (as rbxport does)
fn cipher_ready() -> rusqlite::Result<()> {
    static READY: AtomicBool = AtomicBool::new(false);
    if READY.load(Ordering::Acquire) {
        return Ok(());
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let probe = rusqlite::Connection::open_in_memory()?;
        match probe.pragma_update(None, "key", "ready") {
            Ok(()) => {
                READY.store(true, Ordering::Release);
                return Ok(());
            }
            Err(e) if std::time::Instant::now() >= deadline => return Err(e),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(1)),
        }
    }
}

/// open a master.db (or a copy of one) with rekordbox's cipher settings
fn unlock(file: &str) -> rusqlite::Result<rusqlite::Connection> {
    cipher_ready()?;
    let db = rusqlite::Connection::open(file)?;
    db.pragma_update(None, "cipher", "sqlcipher")?;
    db.pragma_update(None, "legacy", 4)?;
    db.pragma_update(None, "key", PASSPHRASE)?;
    Ok(db)
}

/// a private copy of an app's database (master.db, Engine DJ's m.db) and the journal the app
/// writes beside it while it runs, removed when this is dropped
pub(crate) struct PrivateCopy(std::path::PathBuf);

impl Drop for PrivateCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn private_copy(file: &str, app: &str) -> Result<(PrivateCopy, String), String> {
    static N: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!("dubplate-{}-{}-{}", app.replace(' ', "").to_lowercase(), std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let err = |e: std::io::Error| format!("can't copy the {app} library {file} to read it ({e})");
    std::fs::create_dir_all(&dir).map_err(err)?;
    let copy = PrivateCopy(dir);
    let name = paths::basename(file);
    let db = copy.0.join(name);
    std::fs::copy(paths::longp(file), &db).map_err(err)?;
    let wal = format!("{file}-wal");
    if paths::isfile(&wal) {
        std::fs::copy(paths::longp(&wal), copy.0.join(format!("{name}-wal"))).map_err(err)?;
    }
    Ok((copy, db.to_string_lossy().into_owned()))
}

/// songs of playlists (or histories) in their folders, as "Folder / Playlist": `nodes` gives
/// id, name, attribute (1 = folder), parent, order and the rule of an intelligent playlist;
/// `songs` gives list id and song id in order
fn lists(db: &rusqlite::Connection, nodes: &str, songs: &str, by_id: &HashMap<String, String>, top: &str) -> rusqlite::Result<Vec<Playlist>> {
    let mut kids: HashMap<String, Vec<(i64, String, String, bool)>> = HashMap::new();
    let mut ids = HashSet::new();
    let mut st = db.prepare(nodes)?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        if !text(r, 5).is_empty() {
            continue; // an intelligent playlist: its songs come from its rule, not a list
        }
        ids.insert(text(r, 0));
        kids.entry(text(r, 3)).or_default().push((int(r, 4), text(r, 0), text(r, 1), int(r, 2) == 1));
    }
    let mut of: HashMap<String, Vec<String>> = HashMap::new();
    let mut st = db.prepare(songs)?;
    let mut rows = st.query([])?;
    while let Some(r) = rows.next()? {
        if let Some(p) = by_id.get(&text(r, 1)) {
            of.entry(text(r, 0)).or_default().push(p.clone());
        }
    }
    for v in kids.values_mut() {
        v.sort();
    }
    fn walk(parent: &str, name: &str, depth: u8, kids: &HashMap<String, Vec<(i64, String, String, bool)>>, of: &mut HashMap<String, Vec<String>>, out: &mut Vec<Playlist>) {
        for (_, id, n, folder) in kids.get(parent).into_iter().flatten() {
            let here = if name.is_empty() { n.clone() } else { format!("{name} / {n}") };
            if *folder {
                if depth < 32 {
                    walk(id, &here, depth + 1, kids, of, out);
                }
            } else {
                out.push(Playlist { name: here, keys: of.remove(id).unwrap_or_default() });
            }
        }
    }
    let mut out = Vec::new();
    // the top: "root" in rekordbox, but any parent that isn't a list or folder itself will do
    let mut tops: Vec<&String> = kids.keys().filter(|p| !ids.contains(*p)).collect();
    tops.sort();
    for p in tops {
        walk(p, top, 0, &kids, &mut of, &mut out);
    }
    Ok(out)
}

/// read a rekordbox 6 or 7 library from a private copy of its master.db -> the songs and lists,
/// and where each song's analysis file is (by path)
pub fn load_db(file: &str) -> Result<(Nml, HashMap<String, String>), String> {
    let (_copy, copy) = private_copy(file, "rekordbox")?;
    let err = |e: rusqlite::Error| format!("can't read the rekordbox library {file} ({e})");
    let db = unlock(&copy).map_err(err)?;
    if db.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).is_err() {
        return Err(format!(
            "{file} can't be opened: it isn't a rekordbox 6 or 7 library (from rekordbox 5 or older, export a rekordbox XML instead: File → Export Collection in xml format)"
        ));
    }
    let share = join(paths::dirname(file), "share");
    let mut nml = Nml::default();
    let mut by_id: HashMap<String, String> = HashMap::new();
    let mut anlz: HashMap<String, String> = HashMap::new();
    {
        let mut st = db
            .prepare(
                "SELECT c.ID, c.FolderPath, c.FileSize, a.Name, c.Title, al.Name, c.BPM, k.ScaleName, c.AnalysisDataPath,
                        g.Name, c.Commnt, c.Rating, c.ColorID
                 FROM djmdContent c LEFT JOIN djmdArtist a ON a.ID = c.ArtistID LEFT JOIN djmdAlbum al ON al.ID = c.AlbumID
                      LEFT JOIN djmdKey k ON k.ID = c.KeyID LEFT JOIN djmdGenre g ON g.ID = c.GenreID
                 WHERE COALESCE(c.rb_local_deleted, 0) = 0",
            )
            .map_err(err)?;
        let mut rows = st.query([]).map_err(err)?;
        while let Some(r) = rows.next().map_err(err)? {
            let path = text(r, 1);
            if !is_file_path(&path) {
                continue; // a song from a streaming service: no file
            }
            let entry = Entry {
                artist: text(r, 3),
                title: text(r, 4),
                album: text(r, 5),
                path: path.clone(),
                size_kb: (int(r, 2).max(0) as u64).div_ceil(1024),
                bpm: usable_bpm(int(r, 6) as f64 / 100.0),
                key: crate::serato::key_name(&text(r, 7)),
                genre: text(r, 9),
                comment: text(r, 10),
                rating: stars(int(r, 11)),
                color: traktor_color(int(r, 12)),
                ..Default::default()
            };
            let a = text(r, 8);
            if !a.is_empty() {
                anlz.insert(path.clone(), join(&share, a.trim_start_matches(['/', '\\'])));
            }
            by_id.insert(text(r, 0), path.clone());
            nml.entries.insert(path, entry);
        }
    }
    {
        // Kind: 0 memory cue (or loop), 4 the active memory loop, 1-3 hot cues A-C, 5-17 D-P
        let mut st = db
            .prepare("SELECT ContentID, Kind, InMsec, OutMsec, ColorTableIndex, Comment FROM djmdCue WHERE COALESCE(rb_local_deleted, 0) = 0 ORDER BY InMsec")
            .map_err(err)?;
        let mut rows = st.query([]).map_err(err)?;
        while let Some(r) = rows.next().map_err(err)? {
            let Some(e) = by_id.get(&text(r, 0)).and_then(|p| nml.entries.get_mut(p)) else { continue };
            let (kind, start, end) = (int(r, 1), int(r, 2), int(r, 3));
            let hotcue = match kind {
                1..=3 => Some(kind as u8 - 1),
                5..=17 => Some(kind as u8 - 2),
                0 | 4 => None,
                _ => continue,
            };
            if start < 0 {
                continue;
            }
            let looped = end > start;
            e.cues.push(Cue {
                name: text(r, 5),
                kind: if looped { 5 } else { 0 },
                start_ms: start as f64,
                len_ms: if looped { (end - start) as f64 } else { 0.0 },
                hotcue,
                color: hotcue.and_then(|_| code_rgb(int(r, 4))),
            });
        }
    }
    nml.playlists = lists(
        &db,
        "SELECT ID, Name, Attribute, ParentID, Seq, SmartList FROM djmdPlaylist WHERE COALESCE(rb_local_deleted, 0) = 0",
        "SELECT PlaylistID, ContentID FROM djmdSongPlaylist WHERE COALESCE(rb_local_deleted, 0) = 0 ORDER BY PlaylistID, TrackNo",
        &by_id,
        "",
    )
    .map_err(err)?;
    // the history (what was played, by day), if this rekordbox keeps one
    if let Ok(h) = lists(
        &db,
        "SELECT ID, Name, Attribute, ParentID, Seq, NULL FROM djmdHistory WHERE COALESCE(rb_local_deleted, 0) = 0",
        "SELECT HistoryID, ContentID FROM djmdSongHistory WHERE COALESCE(rb_local_deleted, 0) = 0 ORDER BY HistoryID, TrackNo",
        &by_id,
        "History",
    ) {
        nml.playlists.extend(h);
    }
    Ok((nml, anlz))
}

/// where each song's analysis file is, from the master.db read last
static ANLZ: Mutex<Option<Arc<HashMap<String, String>>>> = Mutex::new(None);

/// a song's beat grid from its rekordbox analysis file: the first downbeat anchors it, at the
/// tempo there (Collection::with_files: read the first time the song is looked up)
fn grid_from_anlz(e: &mut Entry) {
    let map = ANLZ.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    let Some(file) = map.as_ref().and_then(|m| m.get(&e.path)) else { return };
    let Ok(a) = rbl_anlz::Anlz::read(std::path::Path::new(&paths::longp(file))) else { return };
    let offset = i64::from(a.grid_offset().unwrap_or(0));
    let first = a.beat_grid().and_then(|beats| beats.into_iter().find(|b| b.beat_number == 1));
    if let Some(b) = first.filter(|b| i64::from(b.time_ms) + offset >= 0) {
        e.grid_ms = Some((i64::from(b.time_ms) + offset) as f64);
        e.bpm = usable_bpm(f64::from(b.tempo_x100) / 100.0).or(e.bpm);
    }
}

// ---------------------------------------------------------------------------- rekordbox XML

/// is this a rekordbox XML file?
pub fn is_xml(data: &[u8]) -> bool {
    crate::lists::decode(&data[..data.len().min(1024)]).contains("<DJ_PLAYLISTS")
}

pub(crate) fn attr<'a>(n: roxmltree::Node<'a, '_>, a: &str) -> &'a str {
    n.attribute(a).unwrap_or("").trim()
}

pub(crate) fn num(n: roxmltree::Node<'_, '_>, a: &str) -> Option<f64> {
    n.attribute(a).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite())
}

/// read a rekordbox XML collection (its songs keyed by path) with its playlists
pub fn parse_xml(text: &str) -> Result<Nml, String> {
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(text, opts).map_err(|e| format!("this isn't a rekordbox XML file dubplate can read ({e})"))?;
    let root = doc.root_element();
    if !root.has_tag_name("DJ_PLAYLISTS") {
        return Err("this isn't a rekordbox XML file".into());
    }
    let mut nml = Nml::default();
    let mut by_id: HashMap<&str, String> = HashMap::new();
    for t in root.children().filter(|c| c.has_tag_name("COLLECTION")).flat_map(|c| c.children()).filter(|c| c.has_tag_name("TRACK")) {
        let path = crate::lists::file_uri_to_path(attr(t, "Location"));
        if !is_file_path(&path) {
            continue;
        }
        let mut e = Entry {
            artist: attr(t, "Artist").to_string(),
            title: attr(t, "Name").to_string(),
            album: attr(t, "Album").to_string(),
            path: path.clone(),
            size_kb: num(t, "Size").map_or(0, |s| (s.max(0.0) as u64).div_ceil(1024)),
            bpm: num(t, "AverageBpm").and_then(usable_bpm),
            key: crate::serato::key_name(attr(t, "Tonality")),
            genre: attr(t, "Genre").to_string(),
            comment: attr(t, "Comments").to_string(),
            rating: stars(num(t, "Rating").unwrap_or(0.0) as i64),
            color: u32::from_str_radix(attr(t, "Colour").trim_start_matches("0x").trim_start_matches('#'), 16)
                .map_or(0, |rgb| crate::mixxx::traktor_color(i64::from(rgb))),
            ..Default::default()
        };
        // the grid: the first tempo mark (Battito = its beat in the bar), moved on to a downbeat
        if let Some(tp) = t.children().find(|c| c.has_tag_name("TEMPO")) {
            if let (Some(start), Some(bpm)) = (num(tp, "Inizio").filter(|s| *s >= 0.0), num(tp, "Bpm").and_then(usable_bpm)) {
                let beat = num(tp, "Battito").map_or(1, |b| (b as i64).clamp(1, 4));
                e.grid_ms = Some(start * 1000.0 + ((5 - beat) % 4) as f64 * 60_000.0 / bpm);
                e.bpm = Some(bpm);
            }
        }
        // Type 0 cue, 1 fade-in, 2 fade-out, 3 load, 4 loop (as Traktor's, but its loop is 5);
        // Num -1 a memory cue, 0-7 hot cues A-H
        for m in t.children().filter(|c| c.has_tag_name("POSITION_MARK")) {
            let Some(start) = num(m, "Start").filter(|s| *s >= 0.0) else { continue };
            let end = num(m, "End").filter(|end| *end > start);
            let kind = match num(m, "Type").unwrap_or(0.0) as i64 {
                4 if end.is_some() => 5,
                k @ 0..=3 => k as u8,
                4 => 0,
                _ => continue,
            };
            let hotcue = num(m, "Num").filter(|n| (0.0..16.0).contains(n)).map(|n| n as u8);
            let channel = |c: &str| num(m, c).map(|v| v.clamp(0.0, 255.0) as u32);
            let color = hotcue.and_then(|_| Some(channel("Red")? << 16 | channel("Green")? << 8 | channel("Blue")?));
            e.cues.push(Cue {
                name: attr(m, "Name").to_string(),
                kind,
                start_ms: start * 1000.0,
                len_ms: if kind == 5 { end.map_or(0.0, |end| (end - start) * 1000.0) } else { 0.0 },
                hotcue,
                color,
            });
        }
        if let Some(id) = t.attribute("TrackID") {
            by_id.insert(id.trim(), path.clone());
        }
        nml.entries.insert(path, e);
    }
    fn walk(node: roxmltree::Node<'_, '_>, name: &str, depth: u8, by_id: &HashMap<&str, String>, out: &mut Vec<Playlist>) {
        for n in node.children().filter(|c| c.has_tag_name("NODE")) {
            let here = if name.is_empty() { attr(n, "Name").to_string() } else { format!("{name} / {}", attr(n, "Name")) };
            match attr(n, "Type") {
                "0" if depth < 32 => walk(n, &here, depth + 1, by_id, out),
                "1" => {
                    // KeyType 0: songs by TrackID; 1: by Location
                    let by_location = attr(n, "KeyType") == "1";
                    let keys = n
                        .children()
                        .filter(|c| c.has_tag_name("TRACK"))
                        .filter_map(|k| {
                            let key = attr(k, "Key");
                            if by_location {
                                Some(crate::lists::file_uri_to_path(key)).filter(|p| is_file_path(p))
                            } else {
                                by_id.get(key).cloned()
                            }
                        })
                        .collect();
                    out.push(Playlist { name: here, keys });
                }
                _ => {}
            }
        }
    }
    // the playlists sit in a top folder named ROOT
    for top in root.children().filter(|c| c.has_tag_name("PLAYLISTS")).flat_map(|p| p.children()).filter(|c| c.has_tag_name("NODE")) {
        walk(top, "", 0, &by_id, &mut nml.playlists);
    }
    Ok(nml)
}

// ---------------------------------------------------------------------------- where, and caching

/// rekordbox's agent says where master.db is (rekordbox can be told to keep it elsewhere)
fn options_json() -> Option<String> {
    if paths::WINDOWS {
        std::env::var("APPDATA").ok().map(|a| join(&a, "Pioneer/rekordboxAgent/storage/options.json"))
    } else if cfg!(target_os = "macos") {
        Some(join(&paths::home(), "Library/Application Support/Pioneer/rekordboxAgent/storage/options.json"))
    } else {
        None // no rekordbox for Linux
    }
}

/// "db-path" in the agent's options.json: {"options": [["db-path", "…/master.db"], …]}
fn db_path_in(options: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(options).ok()?;
    let pairs = v.get("options")?.as_array()?;
    let pair = pairs.iter().filter_map(serde_json::Value::as_array).find(|p| p.first().and_then(serde_json::Value::as_str) == Some("db-path"))?;
    pair.get(1)?.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

/// where rekordbox keeps master.db on this computer: where its agent says, else its usual place
pub fn find_library() -> Option<String> {
    let said = options_json().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| db_path_in(&t));
    let usual = if paths::WINDOWS {
        std::env::var("APPDATA").ok().map(|a| join(&a, "Pioneer/rekordbox/master.db"))
    } else if cfg!(target_os = "macos") {
        Some(join(&paths::home(), "Library/Pioneer/rekordbox/master.db"))
    } else {
        None
    };
    said.into_iter().chain(usual).find(|f| paths::isfile(f))
}

/// a master.db or rekordbox XML named itself (not the folder it's in)
fn is_library_file(f: &str) -> bool {
    let l = f.to_lowercase();
    l.ends_with(".db") || l.ends_with(".xml")
}

/// Settings: "rekordbox_folder" is the folder with master.db (or master.db itself, or a rekordbox
/// XML file), "off" to not use rekordbox; not set = rekordbox's own place on this computer
pub fn library_file() -> Result<Option<String>, String> {
    match crate::discover::setting_str("rekordbox_folder").as_deref() {
        Some("off") => Ok(None),
        Some(f) => {
            let file = if is_library_file(f) { f.to_string() } else { join(f, "master.db") };
            if paths::isfile(&file) {
                Ok(Some(file))
            } else {
                Err(format!("there's no master.db in {f} (Settings → DJ apps)"))
            }
        }
        None => Ok(find_library()),
    }
}

/// for Settings: the folder (or file) given is a rekordbox library -> what's saved
pub fn check_setting(f: &str) -> Result<String, String> {
    let f = paths::abspath(&paths::expanduser(f));
    let file = if is_library_file(&f) { f.clone() } else { join(&f, "master.db") };
    if !paths::isfile(&file) {
        return Err(format!(
            "There's no master.db in {f}: choose the folder rekordbox keeps its library in (rekordbox: Preferences → Advanced → Database), or a rekordbox XML file."
        ));
    }
    Ok(f)
}

type Stamp = (String, Option<std::time::SystemTime>, u64, Option<std::time::SystemTime>);

/// a library read: its playlists, and its songs to look up
type Loaded = (Arc<Nml>, Arc<Collection>);

/// the last library read, kept until it changes, and when it was read
static LOADED: Mutex<Option<(Stamp, std::time::Instant, Loaded)>> = Mutex::new(None);

fn stamp(f: &str) -> Result<Stamp, String> {
    let md = std::fs::metadata(paths::longp(f)).map_err(|e| format!("can't read the rekordbox library {f} ({e})"))?;
    let wal = std::fs::metadata(paths::longp(&format!("{f}-wal"))).ok().and_then(|m| m.modified().ok());
    Ok((f.to_string(), md.modified().ok(), md.len(), wal))
}

fn loaded() -> Result<Option<Loaded>, String> {
    let Some(f) = library_file()? else { return Ok(None) };
    let st = stamp(&f)?;
    let xml = f.to_lowercase().ends_with(".xml");
    let mut g = LOADED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // unchanged; or master.db, changed less than 30 s ago (rekordbox writes to it as it runs,
    // and each read is a copy of the whole file)
    let fresh = |(s, at, _): &&(Stamp, std::time::Instant, Loaded)| *s == st || (!xml && s.0 == st.0 && at.elapsed().as_secs() < 30);
    if let Some((_, _, (n, c))) = g.as_ref().filter(fresh) {
        return Ok(Some((n.clone(), c.clone())));
    }
    let nml = if xml {
        let data = std::fs::read(paths::longp(&f)).map_err(|e| format!("can't read the rekordbox XML {f} ({e})"))?;
        parse_xml(&crate::lists::decode(&data))?
    } else {
        let (nml, anlz) = load_db(&f)?;
        *ANLZ.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(anlz));
        nml
    };
    let lists = Nml { entries: nml.entries.clone(), playlists: nml.playlists.clone() };
    let (n, c) = (Arc::new(lists), Arc::new(if xml { Collection::new(nml) } else { Collection::with_files(nml, grid_from_anlz) }));
    *g = Some((st, std::time::Instant::now(), (n.clone(), c.clone())));
    Ok(Some((n, c)))
}

/// the rekordbox library (Settings → DJ apps), for finding songs by file
pub fn collection() -> Result<Option<Arc<Collection>>, String> {
    Ok(loaded()?.map(|(_, c)| c))
}

/// the rekordbox library with its playlists, as a song-list source
pub fn playlists() -> Result<Option<Arc<Nml>>, String> {
    Ok(loaded()?.map(|(n, _)| n))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// the master.db tables and columns dubplate reads, as rekordbox 7 has them
    const SCHEMA: &str = "
        CREATE TABLE djmdContent (ID VARCHAR(255) PRIMARY KEY, FolderPath VARCHAR(255), FileSize INTEGER, Title VARCHAR(255),
            ArtistID VARCHAR(255), AlbumID VARCHAR(255), GenreID VARCHAR(255), BPM INTEGER, KeyID VARCHAR(255), Commnt TEXT,
            Rating INTEGER, ColorID VARCHAR(255), AnalysisDataPath VARCHAR(255), rb_local_deleted TINYINT(1) DEFAULT 0);
        CREATE TABLE djmdArtist (ID VARCHAR(255) PRIMARY KEY, Name VARCHAR(255), rb_local_deleted TINYINT(1) DEFAULT 0);
        CREATE TABLE djmdAlbum (ID VARCHAR(255) PRIMARY KEY, Name VARCHAR(255), rb_local_deleted TINYINT(1) DEFAULT 0);
        CREATE TABLE djmdGenre (ID VARCHAR(255) PRIMARY KEY, Name VARCHAR(255), rb_local_deleted TINYINT(1) DEFAULT 0);
        CREATE TABLE djmdKey (ID VARCHAR(255) PRIMARY KEY, ScaleName VARCHAR(255), Seq INTEGER, rb_local_deleted TINYINT(1) DEFAULT 0);
        CREATE TABLE djmdCue (ID VARCHAR(255) PRIMARY KEY, ContentID VARCHAR(255), InMsec INTEGER, OutMsec INTEGER, Kind INTEGER,
            Color INTEGER, ColorTableIndex INTEGER, Comment TEXT, rb_local_deleted TINYINT(1) DEFAULT 0);
        CREATE TABLE djmdPlaylist (ID VARCHAR(255) PRIMARY KEY, Seq INTEGER, Name VARCHAR(255), Attribute INTEGER,
            ParentID VARCHAR(255), SmartList TEXT, rb_local_deleted TINYINT(1) DEFAULT 0);
        CREATE TABLE djmdSongPlaylist (ID VARCHAR(255) PRIMARY KEY, PlaylistID VARCHAR(255), ContentID VARCHAR(255), TrackNo INTEGER,
            rb_local_deleted TINYINT(1) DEFAULT 0);
        CREATE TABLE djmdHistory (ID VARCHAR(255) PRIMARY KEY, Seq INTEGER, Name VARCHAR(255), Attribute INTEGER, ParentID VARCHAR(255),
            rb_local_deleted TINYINT(1) DEFAULT 0);
        CREATE TABLE djmdSongHistory (ID VARCHAR(255) PRIMARY KEY, HistoryID VARCHAR(255), ContentID VARCHAR(255), TrackNo INTEGER,
            rb_local_deleted TINYINT(1) DEFAULT 0);
        INSERT INTO djmdArtist VALUES ('a1', 'Anoraak', 0);
        INSERT INTO djmdAlbum VALUES ('b1', 'Nightdrive', 0);
        INSERT INTO djmdGenre VALUES ('g1', 'Synthwave', 0);
        INSERT INTO djmdKey VALUES ('k1', 'Am', 1, 0), ('k2', 'F#', 2, 0);
        INSERT INTO djmdContent VALUES
            ('101', 'C:/Users/dj/Music/Anoraak/01 Nightdrive.flac', 37197824, 'Nightdrive with You', 'a1', 'b1', 'g1', 11800, 'k1',
             'peak · Hype 7', 4, '3', '/PIONEER/USBANLZ/abc/0001/ANLZ0000.DAT', 0),
            ('102', 'C:/Users/dj/Music/x.mp3', 5000000, 'X', NULL, NULL, NULL, 12800, 'k2', NULL, 0, NULL, NULL, 0),
            ('103', 'tidal:tracks:123', 0, 'Streamed', NULL, NULL, NULL, 0, NULL, NULL, 0, NULL, NULL, 0),
            ('104', 'C:/Users/dj/Music/gone.mp3', 1, 'Removed', NULL, NULL, NULL, 0, NULL, NULL, 0, NULL, NULL, 1);
        INSERT INTO djmdCue VALUES
            ('c1', '101', 1000, -1, 1, -1, 0, '', 0),
            ('c2', '101', 61234, -1, 6, -1, 49, 'Drop', 0),
            ('c3', '101', 30000, 38136, 0, 255, 0, '', 0),
            ('c4', '101', 500, -1, 0, 255, 0, 'memory', 1);
        INSERT INTO djmdPlaylist VALUES
            ('1', 1, 'Gigs', 1, 'root', NULL, 0),
            ('2', 1, 'Friday', 0, '1', NULL, 0),
            ('3', 2, 'Fresh', 4, 'root', '<NODE/>', 0),
            ('4', 3, 'Old', 0, 'root', NULL, 1);
        INSERT INTO djmdSongPlaylist VALUES ('s1', '2', '102', 2, 0), ('s2', '2', '101', 1, 0), ('s3', '2', '103', 3, 0);
        INSERT INTO djmdHistory VALUES ('h1', 1, '2026', 1, 'root', 0), ('h2', 1, '2026-12-01', 0, 'h1', 0);
        INSERT INTO djmdSongHistory VALUES ('t1', 'h2', '101', 1, 0);
    ";

    /// a master.db as rekordbox writes it (encrypted) in `dir`, with one analysis file
    fn library(dir: &std::path::Path) -> String {
        let file = dir.join("master.db").to_string_lossy().into_owned();
        let db = unlock(&file).unwrap();
        db.execute_batch(SCHEMA).unwrap();
        drop(db);
        // 120 BPM, the grid starting on beat 3 at 200 ms: the first downbeat is at 1200
        let beats: Vec<rbl_anlz::Beat> =
            (0..8).map(|i| rbl_anlz::Beat { beat_number: ((i + 2) % 4 + 1) as u16, tempo_x100: 12000, time_ms: 200 + 500 * i as u32 }).collect();
        let anlz = dir.join("share/PIONEER/USBANLZ/abc/0001");
        std::fs::create_dir_all(&anlz).unwrap();
        std::fs::write(anlz.join("ANLZ0000.DAT"), rbl_anlz::AnlzBuilder::new().beat_grid(&beats).finish()).unwrap();
        file
    }

    #[test]
    fn reads_master_db() {
        let tmp = tempfile::tempdir().unwrap();
        let file = library(tmp.path());
        // it's encrypted: plain SQLite can't read it
        let plain = rusqlite::Connection::open(&file).unwrap();
        assert!(plain.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).is_err());
        drop(plain);
        let (nml, anlz) = load_db(&file).unwrap();
        assert_eq!(nml.entries.len(), 2, "the streamed and the removed songs are left out");
        let e = &nml.entries["C:/Users/dj/Music/Anoraak/01 Nightdrive.flac"];
        assert_eq!((e.artist.as_str(), e.album.as_str(), e.genre.as_str()), ("Anoraak", "Nightdrive", "Synthwave"));
        assert_eq!((e.bpm, e.key.as_deref(), e.size_kb, e.rating, e.color), (Some(118.0), Some("Am"), 36326, 4, 2));
        assert_eq!(e.hype(), Some(7));
        assert_eq!(nml.entries["C:/Users/dj/Music/x.mp3"].key.as_deref(), Some("F#"));
        // hot cue A, hot cue E (Kind 6) in colour 49, a memory loop; the deleted cue is left out
        let cues: Vec<_> = e.cues.iter().map(|c| (c.kind, c.start_ms, c.len_ms, c.hotcue)).collect();
        assert_eq!(cues, [(0, 1000.0, 0.0, Some(0)), (5, 30000.0, 8136.0, None), (0, 61234.0, 0.0, Some(4))]);
        assert_eq!((e.cues[0].color, e.cues[2].color.map(crate::traktor::hot_cue_code)), (None, Some(49)));
        let stick: Vec<_> = crate::traktor::cues(e).iter().map(|c| (c.kind, c.time_ms, c.color_code)).collect();
        assert_eq!(stick, [(1, 1000, 0), (0, 30000, 0), (6, 61234, 49)]);
        // folders as "Folder / Playlist", in order; the intelligent and the deleted lists left out
        let lists: Vec<_> = nml.playlists.iter().map(|p| (p.name.as_str(), p.keys.len())).collect();
        assert_eq!(lists, [("Gigs / Friday", 2), ("History / 2026 / 2026-12-01", 1)]);
        assert_eq!(nml.playlists[0].keys[0], "C:/Users/dj/Music/Anoraak/01 Nightdrive.flac");
        // the beat grid comes from the analysis file, the first time the song is looked up
        *ANLZ.lock().unwrap() = Some(Arc::new(anlz));
        let c = Collection::with_files(nml, grid_from_anlz);
        assert_eq!(c.find_listed("/home/me/Music/01 Nightdrive.flac", 37197824).unwrap().grid_ms, None);
        let e = c.find("/home/me/Music/01 Nightdrive.flac", 37197824).unwrap();
        assert_eq!((e.grid_ms, e.bpm), (Some(1200.0), Some(120.0)));
        // the copy it was read from is gone
        let left: Vec<_> = std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .flatten()
            .filter(|d| d.file_name().to_string_lossy().starts_with(&format!("dubplate-rekordbox-{}-", std::process::id())))
            .collect();
        assert!(left.is_empty());
    }

    #[test]
    fn not_a_library() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("master.db");
        std::fs::write(&f, b"SQLite format 3\0 but not really").unwrap();
        let Err(e) = load_db(&f.to_string_lossy()) else { panic!("read a file that isn't a library") };
        assert!(e.contains("isn't a rekordbox 6 or 7 library"), "{e}");
    }

    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<DJ_PLAYLISTS Version="1.0.0"><PRODUCT Name="rekordbox" Version="7.2.0" Company="AlphaTheta"/>
<COLLECTION Entries="3">
<TRACK TrackID="7" Name="Nightdrive with You" Artist="Anoraak" Album="Nightdrive" Genre="Synthwave" Kind="FLAC File" Size="37197824"
  AverageBpm="118.00" Tonality="8A" Comments="Hype 6" Rating="204" Colour="0xFFA500" Location="file://localhost/C:/Users/dj/Music/Anoraak/01%20Nightdrive.flac">
  <TEMPO Inizio="0.200" Bpm="120.00" Metro="4/4" Battito="3"/>
  <POSITION_MARK Name="" Type="0" Start="1.000" Num="0" Red="40" Green="226" Blue="20"/>
  <POSITION_MARK Name="Drop" Type="0" Start="61.234" Num="4" Red="255" Green="0" Blue="0"/>
  <POSITION_MARK Name="" Type="4" Start="30.000" End="38.136" Num="-1"/>
  <POSITION_MARK Name="" Type="1" Start="0.500" Num="-1"/>
</TRACK>
<TRACK TrackID="8" Name="Mac" Location="file://localhost/Users/dj/Music/m%C3%BC.mp3"/>
<TRACK TrackID="9" Name="Streamed" Location="https://example.com/stream"/>
</COLLECTION>
<PLAYLISTS><NODE Type="0" Name="ROOT" Count="2">
<NODE Type="0" Name="Gigs" Count="1"><NODE Name="Friday" Type="1" KeyType="0" Entries="3"><TRACK Key="8"/><TRACK Key="7"/><TRACK Key="9"/></NODE></NODE>
<NODE Name="By file" Type="1" KeyType="1" Entries="1"><TRACK Key="file://localhost/Users/dj/Music/m%C3%BC.mp3"/></NODE>
</NODE></PLAYLISTS></DJ_PLAYLISTS>"#;

    #[test]
    fn reads_rekordbox_xml() {
        assert!(is_xml(XML.as_bytes()) && !is_xml(b"<NML VERSION=\"19\">"));
        let nml = parse_xml(XML).unwrap();
        assert_eq!(nml.entries.len(), 2);
        let e = &nml.entries["C:/Users/dj/Music/Anoraak/01 Nightdrive.flac"];
        assert_eq!((e.title.as_str(), e.key.as_deref(), e.rating, e.color, e.size_kb), ("Nightdrive with You", Some("Am"), 4, 2, 36326));
        // beat 3 at 200 ms, 500 ms a beat: the downbeat is at 1200, at the grid's tempo
        assert_eq!((e.grid_ms, e.bpm), (Some(1200.0), Some(120.0)));
        let cues: Vec<_> = e.cues.iter().map(|c| (c.kind, c.start_ms.round(), c.len_ms.round(), c.hotcue, c.color)).collect();
        assert_eq!(cues, [(0, 1000.0, 0.0, Some(0), Some(0x28e214)), (0, 61234.0, 0.0, Some(4), Some(0xff0000)), (5, 30000.0, 8136.0, None, None), (1, 500.0, 0.0, None, None)]);
        // on a stick: A, E and the memory loop; the fade-in marker is left out
        assert_eq!(crate::traktor::cues(e).iter().map(|c| (c.kind, c.time_ms)).collect::<Vec<_>>(), [(1, 1000), (6, 61234), (0, 30000)]);
        assert_eq!(nml.entries["/Users/dj/Music/mü.mp3"].title, "Mac");
        let lists: Vec<_> = nml.playlists.iter().map(|p| (p.name.as_str(), p.keys.len())).collect();
        assert_eq!(lists, [("Gigs / Friday", 2), ("By file", 1)]);
        let rows = crate::traktor::playlist_rows(&nml, Some("Gigs / Friday")).unwrap();
        assert_eq!(rows.iter().map(|r| r.label.as_deref().unwrap()).collect::<Vec<_>>(), ["Mac", "Anoraak - Nightdrive with You"]);
    }

    #[test]
    fn reads_what_dubplate_writes() {
        let songs = [crate::traktor::Song { path: "D:\\Music\\Sets\\a b.mp3".into(), artist: "A".into(), title: "B".into(), size: 2048, ..Default::default() }];
        let nml = parse_xml(&crate::playlists::rekordbox_xml("Fri", &songs)).unwrap();
        assert_eq!(nml.playlists[0].name, "Fri");
        let rows = crate::traktor::playlist_rows(&nml, None).unwrap();
        assert_eq!((rows[0].path.as_str(), rows[0].artist.as_str()), ("D:/Music/Sets/a b.mp3", "A"));
    }

    #[test]
    fn colours_and_places() {
        for code in 1..=64 {
            assert_eq!(crate::traktor::hot_cue_code(code_rgb(code).unwrap()), code as u8, "code {code}");
        }
        assert_eq!(code_rgb(0), None);
        assert_eq!((stars(3), stars(255), stars(102), stars(0)), (3, 5, 2, 0));
        let opts = r#"{"options":[["db-path","C:\\Users\\dj\\AppData\\Roaming\\Pioneer\\rekordbox\\master.db"],["dp","x"]],"defaults":{}}"#;
        assert_eq!(db_path_in(opts).as_deref(), Some("C:\\Users\\dj\\AppData\\Roaming\\Pioneer\\rekordbox\\master.db"));
        assert_eq!(db_path_in(r#"{"options":[]}"#), None);
        assert!(is_file_path("C:/x.mp3") && is_file_path("/Users/x.mp3") && is_file_path("//nas/x.mp3") && !is_file_path("tidal:tracks:1"));
    }
}
