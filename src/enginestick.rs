//! Engine DJ sticks, for Denon, Numark and RANE decks: the stick's rekordbox library written
//! again as an Engine Library (`Engine Library/Database2/m.db`) that points at the same song
//! files, so one stick plays on both families of decks. It's made from what the stick holds
//! (export.pdb and the analysis files), so it lists the same playlists as the rekordbox library,
//! with the same beat grids, keys, hot cues, loops and waveforms, whoever made that library.
//!
//! The database is the one libdjinterop 0.24.3 (the library Mixxx makes Engine sticks with)
//! makes: its schemas, read from databases it created (src/engine-schemas), and its blob
//! layouts. dubplate only ever replaces an Engine library it made itself (`.dubplate/engine`
//! names it); one made by Engine DJ or anything else is left as it is.

use crate::paths;
use rusqlite::types::Value;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The Engine DJ versions a stick can be made for: its database schema, what to call it, and
/// the schema itself. Newest first.
pub const VERSIONS: [(&str, &str, &str); 8] = [
    ("3.0.0", "Engine DJ 4.1 or newer", include_str!("engine-schemas/3.0.0.sql")),
    ("2.21.2", "Engine DJ 4.0.1", include_str!("engine-schemas/2.21.2.sql")),
    ("2.21.1", "Engine DJ 4.0.0", include_str!("engine-schemas/2.21.1.sql")),
    ("2.21.0", "Engine DJ 3.1 to 3.4", include_str!("engine-schemas/2.21.0.sql")),
    ("2.20.3", "Engine DJ 3.0", include_str!("engine-schemas/2.20.3.sql")),
    ("2.20.2", "Engine DJ 2.4", include_str!("engine-schemas/2.20.2.sql")),
    ("2.20.1", "Engine DJ 2.2 to 2.3", include_str!("engine-schemas/2.20.1.sql")),
    ("2.18.0", "Engine DJ 2.0 to 2.1", include_str!("engine-schemas/2.18.0.sql")),
];

pub fn version_name(v: &str) -> Option<&'static str> {
    VERSIONS.iter().find(|x| x.0 == v).map(|x| x.1)
}

/// the schema for the Engine DJ version the decks run, as they show it ("4.1", "4.0.1", "3.2",
/// "2"); "off" or "no" = none
pub fn schema_for(word: &str) -> Result<&'static str, String> {
    let w = word.trim().trim_start_matches(['v', 'V']);
    if matches!(w.to_ascii_lowercase().as_str(), "off" | "no" | "none") {
        return Ok("");
    }
    let mut n = w.split('.').map(|p| p.trim().parse::<u32>());
    let (Some(Ok(major)), minor, patch) = (n.next(), n.next().unwrap_or(Ok(0)), n.next().unwrap_or(Ok(0))) else {
        return Err(format!("{word} isn't an Engine DJ version (one like 4.1, 4.0.1 or 3.2)"));
    };
    let (Ok(minor), Ok(patch)) = (minor, patch) else {
        return Err(format!("{word} isn't an Engine DJ version (one like 4.1, 4.0.1 or 3.2)"));
    };
    Ok(match (major, minor, patch) {
        (5.., _, _) | (4, 1.., _) => "3.0.0",
        (4, 0, 1..) => "2.21.2",
        (4, 0, 0) => "2.21.1",
        (3, 1.., _) => "2.21.0",
        (3, 0, _) => "2.20.3",
        (2, 4.., _) => "2.20.2",
        (2, 2..=3, _) => "2.20.1",
        (2, _, _) => "2.18.0",
        _ => return Err("Engine Prime and Engine OS before 2.0 keep a different kind of library, which dubplate doesn't write".into()),
    })
}

const FOLDER: &str = "Engine Library";
const SLOTS: usize = 8;
/// Engine's overview waveform has this many points, whatever the song's length
const OVERVIEW: usize = 1024;
/// colours for cues and loops that have none of their own: rekordbox's green and orange
const CUE_COLOUR: [u8; 3] = [0x28, 0xe2, 0x14];
const LOOP_COLOUR: [u8; 3] = [0xff, 0x8c, 0x00];

fn db_dir(stick: &str) -> PathBuf {
    Path::new(stick).join(FOLDER).join("Database2")
}

/// dubplate's note of the Engine library it made on the stick: its uuid, its version, then the
/// database file's size and time as it was written (see [`deck_changed`])
fn marker(stick: &str) -> PathBuf {
    Path::new(stick).join(".dubplate").join("engine")
}

/// the Engine library on a stick
#[derive(Debug, PartialEq, Eq)]
pub enum OnStick {
    Nothing,
    Ours { uuid: String, version: String },
    Other,
}

pub fn on_stick(stick: &str) -> OnStick {
    let db = db_dir(stick).join("m.db");
    if !db.is_file() {
        return OnStick::Nothing;
    }
    let Ok(note) = std::fs::read_to_string(marker(stick)) else { return OnStick::Other };
    let mut lines = note.lines().map(str::trim);
    let (Some(uuid), Some(version)) = (lines.next(), lines.next()) else { return OnStick::Other };
    let theirs = rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .and_then(|c| c.query_row("SELECT uuid FROM Information LIMIT 1", [], |r| r.get::<_, String>(0)));
    match theirs {
        Ok(u) if u == uuid && version_name(version).is_some() => OnStick::Ours { uuid: uuid.into(), version: version.into() },
        _ => OnStick::Other,
    }
}

/// the version of the Engine library dubplate made on this drive, if it made one (for the
/// Sticks view, and so dubplate never reads its own sticks as someone's Engine DJ library)
pub fn ours(stick: &str) -> Option<String> {
    match on_stick(stick) {
        OnStick::Ours { version, .. } => Some(version),
        _ => None,
    }
}

/// what was written, for the report
#[derive(Serialize, Clone, Default, Debug)]
pub struct Written {
    /// the Engine DJ versions it's for ("Engine DJ 4.1 or newer")
    pub version: String,
    pub tracks: usize,
    pub playlists: usize,
    /// songs of the rekordbox library left out, and why
    pub left_out: Vec<String>,
    /// the decks had saved changes in the Engine library this one replaced: where it's kept
    pub kept: Option<String>,
    /// songs that kept the cue points or loops a deck saved on the stick, in place of rekordbox's
    pub carried: usize,
}

/// After the stick's rekordbox library changed: write its Engine library for the version `want`
/// names ("" = none asked for), or keep the one dubplate made before in step (in the version it
/// has). Ok(None): nothing to do. The caller holds the stick's lock.
pub fn keep_in_step(stick: &str, want: &str) -> Result<Option<Written>, String> {
    let has = on_stick(stick);
    let version = match (want.trim(), &has) {
        ("" | "off", OnStick::Ours { version, .. }) => version.clone(),
        ("" | "off", _) => return Ok(None),
        (v, _) if version_name(v).is_some() => v.to_string(),
        (v, _) => return Err(format!("dubplate doesn't know the Engine DJ version {v}")),
    };
    if has == OnStick::Other {
        return Err("this stick already has an Engine DJ library that dubplate didn't make, so it was left as it is".into());
    }
    write(stick, &version, match &has {
        OnStick::Ours { uuid, .. } => Some(uuid.as_str()),
        _ => None,
    })
    .map(Some)
}

/// a random-enough id for a new library (the same shape as Engine's own)
fn new_uuid(stick: &str) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let b = sha1_smol::Sha1::from(format!("{now} {} {stick}", std::process::id())).digest().bytes();
    let h: String = b[..16].iter().map(|x| format!("{x:02x}")).collect();
    // version 4, variant 1
    let v = format!("4{}", &h[13..16]);
    let w = format!("{:x}{}", 8 | (u8::from_str_radix(&h[16..17], 16).unwrap_or(0) & 3), &h[17..20]);
    format!("{}-{}-{v}-{w}-{}", &h[..8], &h[8..12], &h[20..32])
}

fn write(stick: &str, version: &str, uuid: Option<&str>) -> Result<Written, String> {
    let dir = db_dir(stick);
    std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't write to the stick ({e})"))?;
    let db = dir.join("m.db");
    let uuid = uuid.map_or_else(|| new_uuid(stick), str::to_string);
    // songs the last write measured, so a stick of many songs isn't read through each time
    let known = if db.is_file() { lengths(&db) } else { HashMap::new() };
    let (mut tracks, nodes, entries, left_out) = read_stick(stick, &known)?;
    // the decks save cue points, loops and what was played in the library on the stick, and this
    // one is made from the rekordbox library: the one it replaces is copied to the computer first
    // (unless dubplate knows it's as it made it), and the report says so when the decks changed it
    let changed = deck_changed(stick);
    let copy = if db.is_file() && changed != Some(false) {
        Some(keep_copy(stick).map_err(|e| format!("couldn't keep a copy of the Engine DJ library the decks may have changed ({e}), so it was left as it is"))?)
    } else {
        None
    };
    let kept = copy.as_ref().filter(|_| changed.is_some()).map(|to| to.to_string_lossy().into_owned());
    // each song keeps its id, and the cue points and loops a deck changed since the last write
    let old = match &copy {
        Some(to) => before(&to.join("m.db"), true),
        None if db.is_file() => before(&db, false),
        None => HashMap::new(),
    };
    let rec: Record = std::fs::read(record_file(stick)).ok().and_then(|d| serde_json::from_slice(&d).ok()).unwrap_or_default();
    let (rec, carried) = carry(&mut tracks, &old, &rec);
    let fresh = dir.join("m.db.dubplate-new");
    let _ = std::fs::remove_file(&fresh);
    let lists = build(&fresh, version, &uuid, &tracks, &nodes, &entries).map_err(|e| {
        let _ = std::fs::remove_file(&fresh);
        format!("couldn't make the Engine DJ library ({e})")
    })?;
    let fail = |e: String| {
        let _ = std::fs::remove_file(&fresh);
        e
    };
    // the note first: a stick pulled out before the rename still has dubplate's own library on it
    let made = stamp(&fresh).unwrap_or_default();
    let note = marker(stick);
    std::fs::create_dir_all(note.parent().unwrap_or(Path::new(stick)))
        .and_then(|()| rbl_core::durable::write(&note, format!("{uuid}\n{version}\n{made}\n").as_bytes()))
        .map_err(|e| fail(format!("couldn't write to the stick ({e})")))?;
    // what a deck left beside the old database belongs to that one
    for extra in ["m.db-wal", "m.db-shm", "m.db-journal"] {
        let _ = std::fs::remove_file(dir.join(extra));
    }
    crate::rekordbox::durable_rename(&fresh, &db).map_err(|e| fail(format!("couldn't write to the stick ({e})")))?;
    // after the library: a stick pulled out before this has the last record, which only makes
    // the next write keep what's on the stick (what dubplate wrote anyway)
    if let Ok(j) = serde_json::to_vec(&rec) {
        let _ = rbl_core::durable::write(&record_file(stick), &j);
    }
    Ok(Written { version: version_name(version).unwrap_or(version).to_string(), tracks: tracks.len(), playlists: lists, left_out, kept, carried })
}

/// the database file's size and time (seconds), to tell later whether anything wrote to it since
fn stamp(file: &Path) -> Option<String> {
    let m = std::fs::metadata(file).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(format!("{} {}", m.len(), t.as_secs()))
}

/// Has anything written to the Engine library on the stick since dubplate made it (the decks save
/// cue points, loops and what was played there)? None: no library, or dubplate can't tell (an
/// older dubplate made it).
fn deck_changed(stick: &str) -> Option<bool> {
    let db = db_dir(stick).join("m.db");
    if !db.is_file() {
        return None;
    }
    // changes a deck wrote but didn't fold into the database yet (pulled out while on)
    if std::fs::metadata(db_dir(stick).join("m.db-wal")).is_ok_and(|m| m.len() > 0) {
        return Some(true);
    }
    let note = std::fs::read_to_string(marker(stick)).ok()?;
    let parse = |s: &str| -> Option<(u64, u64)> {
        let mut w = s.split_whitespace().map(str::parse::<u64>);
        Some((w.next()?.ok()?, w.next()?.ok()?))
    };
    let (size, secs) = parse(note.lines().nth(2)?)?;
    let (now_size, now_secs) = parse(&stamp(&db)?)?;
    // FAT keeps file times to 2 seconds
    Some(now_size != size || now_secs.abs_diff(secs) > 2)
}

/// how many copies of a stick's Engine library are kept (the newest)
const KEEP_ENGINE_COPIES: usize = 5;

/// Copy the stick's Engine library folder (Database2) to the computer, beside the stick's
/// rekordbox backups; the newest few are kept. -> the copy's folder
fn keep_copy(stick: &str) -> Result<PathBuf, String> {
    let base = crate::rekordbox::engine_backups(stick)?;
    let stamp = chrono::Local::now().format("%Y-%m-%d %H.%M.%S").to_string();
    let mut to = base.join(&stamp);
    let mut n = 2;
    while to.exists() {
        to = base.join(format!("{stamp} ({n})"));
        n += 1;
    }
    let part = base.join(".partial");
    let made = (|| -> std::io::Result<()> {
        let _ = std::fs::remove_dir_all(&part);
        std::fs::create_dir_all(&part)?;
        for e in std::fs::read_dir(db_dir(stick))?.flatten() {
            let name = e.file_name();
            if e.file_type()?.is_file() && !name.to_string_lossy().ends_with(".dubplate-new") {
                std::fs::copy(e.path(), part.join(&name))?;
                paths::sync_path(&part.join(&name))?; // (Windows can't flush a read-only handle)
            }
        }
        std::fs::rename(&part, &to)
    })();
    if let Err(e) = made {
        let _ = std::fs::remove_dir_all(&part);
        return Err(e.to_string());
    }
    let mut all: Vec<String> = std::fs::read_dir(&base)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .collect();
    all.sort_by(|a, b| b.cmp(a)); // newest first: the names are their times
    for old in all.iter().skip(KEEP_ENGINE_COPIES) {
        let _ = std::fs::remove_dir_all(base.join(old));
    }
    Ok(to)
}

/// a saved loop: its label, start and end (samples), colour
type Loop = (String, f64, f64, [u8; 3]);

/// one song as it goes into the Engine library
#[derive(Default, Debug)]
struct Track {
    pdb_id: u32,
    /// relative to the Engine Library folder ("../Contents/…")
    path: String,
    filename: String,
    file_type: String,
    title: String,
    artist: String,
    album: String,
    genre: String,
    comment: String,
    label: String,
    year: u16,
    number: u32,
    bpm: f64,
    bitrate: u32,
    /// 0 to 5 stars
    rating: u8,
    bytes: u64,
    rate: f64,
    samples: i64,
    /// samples the decks' timeline (rekordbox's) runs ahead of Engine's in this file: an MP3's
    /// tag frame and encoder delay, which Engine doesn't count (`mp3::engine_lead_ms`)
    lead: f64,
    key: Option<i64>,
    /// (sample, beat index), normalised the way Engine keeps it
    grid: Vec<(f64, i64)>,
    cues: [Option<(String, f64, [u8; 3])>; SLOTS],
    loops: [Option<Loop>; SLOTS],
    main_cue: f64,
    /// low, mid, high, 0 to 255
    wave: Vec<[u8; 3]>,
    /// its id in the Engine library: the one it had there before, so it stays the same song
    id: i64,
    /// the cue points / loops a deck saved for it on the stick, kept in place of rekordbox's
    deck_cues: Option<Vec<u8>>,
    deck_loops: Option<Vec<u8>>,
}

/// a song as the stick's Engine library had it before a write: its id, cue points and loops
struct Before {
    id: i64,
    cues: Option<Vec<u8>>,
    loops: Option<Vec<u8>>,
}

/// each song of an Engine library by its path there (its id, cue points and loops). `ours`: a
/// copy on this computer, opened so the changes a deck left beside it (m.db-wal) are read too
fn before(db: &Path, ours: bool) -> HashMap<String, Before> {
    let flags = if ours { rusqlite::OpenFlags::default() } else { rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY };
    let Ok(c) = rusqlite::Connection::open_with_flags(db, flags) else { return HashMap::new() };
    // from Engine DJ 4.1 they're in PerformanceData, before it in the song's own row
    let sql = if columns(&c, "Track").is_ok_and(|h| h.iter().any(|x| x == "quickCues")) {
        "SELECT id, path, quickCues, loops FROM Track"
    } else {
        "SELECT t.id, t.path, p.quickCues, p.loops FROM Track t LEFT JOIN PerformanceData p ON p.trackId = t.id"
    };
    let Ok(mut q) = c.prepare(sql) else { return HashMap::new() };
    let rows = q.query_map([], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<Vec<u8>>>(2)?, r.get::<_, Option<Vec<u8>>>(3)?))
    });
    let mut m = HashMap::new();
    for (id, path, cues, loops) in rows.into_iter().flatten().flatten() {
        if let Some(p) = path {
            m.entry(p).or_insert(Before { id, cues, loops });
        }
    }
    m
}

/// dubplate's note of the cue points and loops it last wrote for each song (by path): a hash of
/// each as written to the stick and as made from the rekordbox library, so the next write can
/// tell what a deck changed since. Beside its note of the library ([`marker`]).
type Record = HashMap<String, [String; 4]>;

fn record_file(stick: &str) -> PathBuf {
    marker(stick).with_file_name("engine-cues.json")
}

fn short_hash(b: &[u8]) -> String {
    sha1_smol::Sha1::from(b).digest().bytes()[..8].iter().map(|x| format!("{x:02x}")).collect()
}

/// Before a write: each song keeps the id it had, and the cue points and loops a deck changed
/// on the stick since dubplate last wrote them (when rekordbox's changed too, the deck's win:
/// they're what was set up for playing). -> the record for next time, and how many songs have
/// the decks' cues or loops in place of rekordbox's
fn carry(tracks: &mut [Track], old: &HashMap<String, Before>, rec: &Record) -> (Record, usize) {
    let mut next = old.values().map(|b| b.id).max().unwrap_or(0);
    let mut used = std::collections::HashSet::new();
    let mut out = Record::new();
    let mut carried = 0;
    for t in tracks.iter_mut() {
        let b = old.get(&t.path);
        t.id = match b.map(|b| b.id).filter(|id| used.insert(*id)) {
            Some(id) => id,
            None => {
                next += 1;
                used.insert(next);
                next
            }
        };
        let was = rec.get(&t.path);
        // the stick's stays when a deck changed it since (not as written), or when rekordbox's
        // is as it was then (so a deck's from an earlier write stays too)
        let keep = |on: Option<&Vec<u8>>, written: Option<&String>, made: Option<&String>, new: &[u8]| -> Option<Vec<u8>> {
            let (on, written, made) = (on?, written?, made?);
            (short_hash(on) != *written || short_hash(new) == *made).then(|| on.clone())
        };
        let (new_c, new_l) = (quick_cues(t), loops(t));
        t.deck_cues = keep(b.and_then(|b| b.cues.as_ref()), was.map(|w| &w[0]), was.map(|w| &w[1]), &new_c).filter(|c| *c != new_c);
        t.deck_loops = keep(b.and_then(|b| b.loops.as_ref()), was.map(|w| &w[2]), was.map(|w| &w[3]), &new_l).filter(|l| *l != new_l);
        carried += usize::from(t.deck_cues.is_some() || t.deck_loops.is_some());
        out.insert(t.path.clone(), [
            short_hash(t.deck_cues.as_deref().unwrap_or(&new_c)),
            short_hash(&new_c),
            short_hash(t.deck_loops.as_deref().unwrap_or(&new_l)),
            short_hash(&new_l),
        ]);
    }
    (out, carried)
}

/// the sample count and rate of each song the stick's Engine library has, by its path there
fn lengths(db: &Path) -> HashMap<String, (u64, f64, i64)> {
    let Ok(c) = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) else { return HashMap::new() };
    let Ok(mut q) = c.prepare("SELECT t.path, t.fileBytes, p.trackData FROM Track t LEFT JOIN PerformanceData p ON p.trackId = t.id") else {
        return HashMap::new();
    };
    let rows = q.query_map([], |r| {
        let path: Option<String> = r.get(0)?;
        let bytes: Option<i64> = r.get(1)?;
        let data: Option<Vec<u8>> = r.get(2)?;
        Ok((path, bytes, data))
    });
    let mut m = HashMap::new();
    for (path, bytes, data) in rows.into_iter().flatten().flatten() {
        let raw = data.as_deref().and_then(crate::enginedj::inflate);
        if let (Some(p), Some(b), Some(d)) = (path, bytes, raw.filter(|d| d.len() >= 16)) {
            let rate = f64::from_be_bytes(d[..8].try_into().unwrap_or_default());
            let samples = i64::from_be_bytes(d[8..16].try_into().unwrap_or_default());
            if rate > 0.0 && samples > 0 {
                m.insert(p, (b.max(0) as u64, rate, samples));
            }
        }
    }
    m
}

/// how many samples a song has (lofty reads the length from the file's header)
fn probe_samples(file: &Path, rate: f64) -> Option<i64> {
    use lofty::prelude::*;
    let f = lofty::probe::Probe::open(file).ok()?.options(lofty::config::ParseOptions::new().read_cover_art(false)).read().ok()?;
    let secs = f.properties().duration().as_secs_f64();
    (secs > 0.0).then(|| (secs * rate).round() as i64)
}

type StickLibrary = (Vec<Track>, Vec<rbl_pdb::PlaylistNode>, Vec<rbl_pdb::PlaylistEntry>, Vec<String>);

/// the stick's rekordbox library: its songs with their analysis, its playlist tree and entries,
/// and the songs that can't go in
fn read_stick(stick: &str, known: &HashMap<String, (u64, f64, i64)>) -> Result<StickLibrary, String> {
    use rbl_pdb::PageType;
    let file = rbl_export::export_root(Path::new(stick)).join("rekordbox").join("export.pdb");
    let bytes = std::fs::read(&file).map_err(|_| "the stick has no rekordbox library to make it from".to_string())?;
    let pdb = rbl_pdb::Pdb::parse(&bytes).map_err(|e| format!("can't read the stick's rekordbox library ({e})"))?;
    let names = |kind: PageType| -> HashMap<u32, String> {
        pdb.table(kind).map(|t| pdb.named_rows(t)).unwrap_or_default().into_iter().map(|r| (r.id, r.name)).collect()
    };
    let (artists, albums, genres, keys, labels) =
        (names(PageType::Artists), names(PageType::Albums), names(PageType::Genres), names(PageType::Keys), names(PageType::Labels));
    let name = |m: &HashMap<u32, String>, id: u32| m.get(&id).cloned().unwrap_or_default();
    let mut tracks = Vec::new();
    let mut left_out = Vec::new();
    for r in pdb.table(PageType::Tracks).map(|t| pdb.track_rows(t)).unwrap_or_default() {
        let rel = r.file_path.trim_start_matches('/');
        let audio = Path::new(stick).join(rel);
        if rel.is_empty() || !audio.is_file() {
            left_out.push(format!("{}: its file isn't on the stick", r.title));
            continue;
        }
        let path = format!("../{rel}");
        let rate = if r.sample_rate > 0 { f64::from(r.sample_rate) } else { 44_100.0 };
        let samples = match known.get(&path) {
            Some(&(b, kr, s)) if b == u64::from(r.file_size) && kr == rate => s,
            _ => probe_samples(&audio, rate).unwrap_or((f64::from(r.duration_sec) * rate) as i64),
        };
        let anlz = |ext: &str| {
            let p = r.analyze_path.trim_start_matches('/');
            if p.is_empty() {
                return None;
            }
            rbl_anlz::Anlz::read(&Path::new(stick).join(p).with_extension(ext)).ok()
        };
        let (dat, ext, two) = (anlz("DAT"), anlz("EXT"), anlz("2EX"));
        let filename = paths::basename(rel).to_string();
        let mut t = Track {
            pdb_id: r.id,
            file_type: Path::new(&filename).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default(),
            filename,
            path,
            title: r.title.clone(),
            artist: name(&artists, r.artist_id),
            album: name(&albums, r.album_id),
            genre: name(&genres, r.genre_id),
            comment: r.comment.clone(),
            label: name(&labels, r.label_id),
            year: r.year,
            number: r.track_number,
            bpm: f64::from(r.tempo_x100) / 100.0,
            bitrate: r.bitrate,
            rating: r.rating.min(5),
            bytes: u64::from(r.file_size),
            rate,
            samples,
            lead: crate::mp3::engine_lead_ms(&audio) * rate / 1000.0,
            key: engine_key(&name(&keys, r.key_id)),
            ..Track::default()
        };
        let beats = dat.as_ref().and_then(rbl_anlz::Anlz::beat_grid).unwrap_or_default();
        t.grid = grid(&beats, rate, samples, t.lead);
        let cues = match ext.as_ref().map(rbl_anlz::Anlz::cue_entries).filter(|c| !c.is_empty()) {
            Some(c) => c,
            None => dat.as_ref().map(rbl_anlz::Anlz::legacy_cue_entries).unwrap_or_default(),
        };
        place_cues(&mut t, &cues);
        t.wave = overview(two.as_ref(), dat.as_ref());
        tracks.push(t);
    }
    let nodes = pdb.table(PageType::PlaylistTree).map(|t| pdb.playlist_nodes(t)).unwrap_or_default();
    let entries = pdb.table(PageType::PlaylistEntries).map(|t| pdb.playlist_entries(t)).unwrap_or_default();
    Ok((tracks, nodes, entries, left_out))
}

/// Engine's key number (0 to 23 round the circle of fifths: C, Am, G, Em…) for a key name
/// ("Am", "F#m", "C#") or Camelot code ("8A")
fn engine_key(name: &str) -> Option<i64> {
    let n = name.trim();
    let code = match n.strip_suffix(['A', 'B']).and_then(|d| d.parse::<i64>().ok()) {
        Some(d) if (1..=12).contains(&d) => n.to_string(),
        _ => {
            let (root, minor) = n.strip_suffix('m').map_or((n, ""), |r| (r, "m"));
            let root = match root {
                "C#" => "Db",
                "D#" => "Eb",
                "Gb" => "F#",
                "G#" => "Ab",
                "A#" => "Bb",
                r => r,
            };
            crate::analysis::camelot(&format!("{root}{minor}"))
        }
    };
    let (num, letter) = code.split_at(code.len().checked_sub(1)?);
    let num: i64 = num.parse().ok()?;
    Some((num - 8).rem_euclid(12) * 2 + i64::from(letter == "A"))
}

/// The beat grid as Engine keeps it: a marker at the first beat, at each change of tempo and at
/// the last beat, the bar's first beat numbered 0, then stretched to just before the start and
/// just past the end (libdjinterop's normalize_beatgrid, which Mixxx's Engine export uses).
/// `lead`: samples rekordbox's timeline runs ahead of Engine's.
fn grid(beats: &[rbl_anlz::Beat], rate: f64, samples: i64, lead: f64) -> Vec<(f64, i64)> {
    if beats.len() < 2 {
        return Vec::new();
    }
    let bar = beats.iter().position(|b| b.beat_number == 1).unwrap_or(0) as i64;
    let markers = beats
        .iter()
        .enumerate()
        .filter(|&(i, b)| i == 0 || i == beats.len() - 1 || b.tempo_x100 != beats[i - 1].tempo_x100)
        .map(|(i, b)| (f64::from(b.time_ms) * rate / 1000.0 - lead, i as i64 - bar))
        .collect();
    normalize(markers, samples as f64)
}

fn normalize(mut m: Vec<(f64, i64)>, samples: f64) -> Vec<(f64, i64)> {
    if let Some(k) = m.iter().position(|x| x.0 > samples) {
        m.truncate(k + 1);
    }
    let k = m.iter().position(|x| x.0 > 0.0).unwrap_or(m.len());
    if k > 1 {
        m.drain(..k - 1);
    }
    if m.len() < 2 {
        return Vec::new();
    }
    // a beat at least a sample long, or no grid (two beats at the same time in a damaged analysis)
    let beat = |a: (f64, i64), b: (f64, i64)| Some((b.0 - a.0) / (b.1 - a.1) as f64).filter(|s| s.is_finite() && *s >= 1.0);
    let Some(spb) = beat(m[0], m[1]) else { return Vec::new() };
    m[0].0 -= (4 + m[0].1) as f64 * spb;
    m[0].1 = -4;
    let l = m.len() - 1;
    let Some(spb) = beat(m[l - 1], m[l]) else { return Vec::new() };
    let more = ((samples - m[l].0) / spb).ceil() as i64;
    m[l].0 += more as f64 * spb;
    m[l].1 += more;
    m
}

/// rekordbox's cues as Engine has them: hot cues A to H on pads 1 to 8, hot loops in the same
/// slots of the 8 saved loops and memory loops in the slots left, the first memory cue as the
/// main cue. On Engine's timeline: a cue in the lead-in rekordbox counts goes to the start.
fn place_cues(t: &mut Track, cues: &[rbl_anlz::CueEntry]) {
    let at = |ms: u32| (f64::from(ms) * t.rate / 1000.0 - t.lead).max(0.0);
    let label = |c: &rbl_anlz::CueEntry, fallback: String| c.comment.clone().filter(|s| !s.trim().is_empty()).unwrap_or(fallback);
    let colour = |c: &rbl_anlz::CueEntry, d: [u8; 3]| c.rgb.filter(|x| *x != [0, 0, 0]).unwrap_or(d);
    let a_loop = |c: &rbl_anlz::CueEntry, slot: usize| (label(c, format!("Loop {}", slot + 1)), at(c.time_ms), at(c.loop_time_ms), colour(c, LOOP_COLOUR));
    let mut memory_loops: Vec<&rbl_anlz::CueEntry> = Vec::new();
    let mut main: Option<u32> = None;
    for c in cues {
        let is_loop = c.kind == 2 && c.loop_time_ms > c.time_ms;
        match (c.hot_cue as usize, is_loop) {
            (n @ 1..=SLOTS, true) => t.loops[n - 1] = Some(a_loop(c, n - 1)),
            (0, true) => memory_loops.push(c),
            (n @ 1..=SLOTS, false) => t.cues[n - 1] = Some((label(c, format!("Cue {n}")), at(c.time_ms), colour(c, CUE_COLOUR))),
            (0, false) => main = Some(main.map_or(c.time_ms, |m| m.min(c.time_ms))),
            _ => {}
        }
    }
    memory_loops.sort_by_key(|c| c.time_ms);
    for c in memory_loops {
        if let Some(slot) = t.loops.iter().position(Option::is_none) {
            t.loops[slot] = Some(a_loop(c, slot));
        }
    }
    t.main_cue = main.map_or(0.0, at);
}

/// Engine's overview: 1024 points of low, mid and high, the loudest of each stretch, from the
/// 3-band waveforms of newer rekordbox sticks (PWV7, or else PWV6), or else the plain preview
fn overview(two: Option<&rbl_anlz::Anlz>, dat: Option<&rbl_anlz::Anlz>) -> Vec<[u8; 3]> {
    let bands = |tag: &[u8; 4]| {
        let (stride, p) = two?.waveform(tag)?;
        let cols: Vec<[u8; 3]> = p.chunks_exact(stride.max(3) as usize).map(|c| [c[0], c[1], c[2]]).collect();
        (!cols.is_empty()).then_some(cols)
    };
    let (cols, top) = if let Some(c) = bands(b"PWV7") {
        (c, 127)
    } else if let Some(c) = bands(b"PWV6") {
        // drawn far lower than its scale; read against its loudest point
        let top = c.iter().flat_map(|x| x.iter().copied()).max().unwrap_or(0);
        (c, top)
    } else if let Some((_, p)) = dat.and_then(|a| a.waveform(b"PWAV")) {
        (p.iter().map(|b| [b & 0x1f; 3]).collect(), 31)
    } else {
        return Vec::new();
    };
    if cols.is_empty() || top == 0 {
        return Vec::new();
    }
    let n = cols.len();
    (0..OVERVIEW)
        .map(|i| {
            let (a, b) = (n * i / OVERVIEW, (n * (i + 1) / OVERVIEW).max(n * i / OVERVIEW + 1).min(n));
            let mut m = [0u8; 3];
            for c in &cols[a..b] {
                for k in 0..3 {
                    m[k] = m[k].max(((u32::from(c[k]) * 255 / u32::from(top)).min(255)) as u8);
                }
            }
            m
        })
        .collect()
}

// the blobs, as libdjinterop writes them (src/djinterop/engine/v2/*_blob.cpp): most are
// zlib-compressed after the uncompressed length (u32, big-endian); loops are not

fn zlib(raw: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut out = (raw.len() as u32).to_be_bytes().to_vec();
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = z.write_all(raw);
    out.extend(z.finish().unwrap_or_default());
    out
}

fn track_data(t: &Track) -> Vec<u8> {
    let mut b = Vec::with_capacity(44);
    b.extend(t.rate.to_be_bytes());
    b.extend(t.samples.to_be_bytes());
    b.extend((t.key.unwrap_or(0) as i32).to_be_bytes());
    // average loudness of the low, mid and high bands: not known (as Mixxx writes it)
    for _ in 0..3 {
        b.extend(0f64.to_be_bytes());
    }
    zlib(&b)
}

fn beat_data(t: &Track) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend(t.rate.to_be_bytes());
    b.extend((t.samples as f64).to_be_bytes());
    b.push(u8::from(!t.grid.is_empty()));
    // the analysed grid, then the adjusted one: the same
    for _ in 0..2 {
        b.extend((t.grid.len() as i64).to_be_bytes());
        for (i, &(at, beat)) in t.grid.iter().enumerate() {
            let beats_to_next = t.grid.get(i + 1).map_or(0, |n| (n.1 - beat) as i32);
            b.extend(at.to_le_bytes());
            b.extend(beat.to_le_bytes());
            b.extend(beats_to_next.to_le_bytes());
            b.extend(0i32.to_le_bytes());
        }
    }
    // "Real beat data seems to have 9 additional zero bytes at the end!" (libdjinterop)
    b.extend([0; 9]);
    zlib(&b)
}

/// a label as Engine keeps it: a length byte, then UTF-8 cut to fit
fn push_label(b: &mut Vec<u8>, s: &str) {
    let mut end = s.len().min(255);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    b.push(end as u8);
    b.extend(&s.as_bytes()[..end]);
}

fn quick_cues(t: &Track) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend((SLOTS as i64).to_be_bytes());
    for c in &t.cues {
        match c {
            Some((label, at, [r, g, bl])) => {
                push_label(&mut b, label);
                b.extend(at.to_be_bytes());
                b.extend([0xff, *r, *g, *bl]);
            }
            None => {
                b.push(0);
                b.extend((-1f64).to_be_bytes());
                b.extend([0, 0, 0, 0]);
            }
        }
    }
    // the main cue: adjusted, "is adjusted", then as analysed (libdjinterop writes it so)
    b.extend(t.main_cue.to_be_bytes());
    b.push(1);
    b.extend(t.main_cue.to_be_bytes());
    zlib(&b)
}

fn loops(t: &Track) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend((SLOTS as i64).to_le_bytes());
    for l in &t.loops {
        match l {
            Some((label, start, end, [r, g, bl])) => {
                push_label(&mut b, label);
                b.extend(start.to_le_bytes());
                b.extend(end.to_le_bytes());
                b.extend([1, 1, 0xff, *r, *g, *bl]);
            }
            None => {
                b.push(0);
                b.extend((-1f64).to_le_bytes());
                b.extend((-1f64).to_le_bytes());
                b.extend([0, 0, 0, 0, 0, 0]);
            }
        }
    }
    b
}

fn overview_data(t: &Track) -> Vec<u8> {
    // samples per point, from the sample count rounded to Engine's quantum
    let quantum = (t.rate as i64 / 210) * 2;
    let (points, per) = if t.wave.is_empty() || t.samples <= 0 || quantum == 0 {
        (&[][..], 0.0)
    } else {
        (&t.wave[..], (t.samples / quantum * quantum) as f64 / OVERVIEW as f64)
    };
    let mut b = Vec::new();
    b.extend((points.len() as i64).to_be_bytes());
    b.extend((points.len() as i64).to_be_bytes());
    b.extend(per.to_be_bytes());
    let mut top = [0u8; 3];
    for p in points {
        b.extend(p);
        for k in 0..3 {
            top[k] = top[k].max(p[k]);
        }
    }
    b.extend(top);
    zlib(&b)
}

fn columns(db: &rusqlite::Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut q = db.prepare(&format!("PRAGMA table_info('{table}')"))?;
    let names = q.query_map([], |r| r.get::<_, String>(1))?.collect();
    names
}

/// INSERT of the fields the table has (they change from one Engine version to the next)
fn insert(db: &rusqlite::Connection, table: &str, have: &[String], fields: Vec<(&str, Value)>) -> rusqlite::Result<i64> {
    let fields: Vec<(&str, Value)> = fields.into_iter().filter(|(k, _)| have.iter().any(|h| h == k)).collect();
    let names: Vec<&str> = fields.iter().map(|f| f.0).collect();
    let marks: Vec<String> = (1..=fields.len()).map(|i| format!("?{i}")).collect();
    db.execute(
        &format!("INSERT INTO {table} ({}) VALUES ({})", names.join(", "), marks.join(", ")),
        rusqlite::params_from_iter(fields.into_iter().map(|f| f.1)),
    )?;
    Ok(db.last_insert_rowid())
}

fn text(s: &str) -> Value {
    if s.is_empty() { Value::Null } else { Value::Text(s.to_string()) }
}

fn int(n: impl Into<i64>) -> Value {
    Value::Integer(n.into())
}

/// Make the database at `file`. Returns how many playlists it has.
fn build(
    file: &Path,
    version: &str,
    uuid: &str,
    tracks: &[Track],
    nodes: &[rbl_pdb::PlaylistNode],
    entries: &[rbl_pdb::PlaylistEntry],
) -> rusqlite::Result<usize> {
    let sql = VERSIONS.iter().find(|v| v.0 == version).map_or("", |v| v.2);
    let mut db = rusqlite::Connection::open(file)?;
    db.execute_batch(sql)?;
    let tx = db.transaction()?;
    let mut parts = version.split('.').map(|p| p.parse::<i64>().unwrap_or(0));
    let played = i64::from_be_bytes(sha1_smol::Sha1::from(uuid).digest().bytes()[..8].try_into().unwrap_or_default()).abs();
    let info = columns(&tx, "Information")?;
    insert(&tx, "Information", &info, vec![
        ("uuid", text(uuid)),
        ("schemaVersionMajor", int(parts.next().unwrap_or(0))),
        ("schemaVersionMinor", int(parts.next().unwrap_or(0))),
        ("schemaVersionPatch", int(parts.next().unwrap_or(0))),
        ("currentPlayedIndiciator", int(played)),
        ("lastRekordBoxLibraryImportReadCounter", int(0)),
    ])?;
    // album art 1: none (every song points at it, as libdjinterop's do)
    tx.execute("INSERT INTO AlbumArt (hash) VALUES ('')", [])?;
    let have = columns(&tx, "Track")?;
    let perf = columns(&tx, "PerformanceData")?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let mut ids: HashMap<u32, i64> = HashMap::new();
    // in the order of their ids: Engine won't take one lower than the last (the ids songs had
    // before stay, so new songs come after them)
    let mut by_id: Vec<&Track> = tracks.iter().collect();
    by_id.sort_by_key(|t| t.id);
    for t in by_id {
        // the performance data: in the track's own columns before Engine DJ 4.1, after it in
        // PerformanceData (a row its trigger made with the track)
        let blobs: Vec<(&str, Value)> = vec![
            ("trackData", Value::Blob(track_data(t))),
            ("overviewWaveFormData", Value::Blob(overview_data(t))),
            ("beatData", Value::Blob(beat_data(t))),
            ("quickCues", Value::Blob(t.deck_cues.clone().unwrap_or_else(|| quick_cues(t)))),
            ("loops", Value::Blob(t.deck_loops.clone().unwrap_or_else(|| loops(t)))),
            ("activeOnLoadLoops", int(0)),
        ];
        let (own, apart): (Vec<_>, Vec<_>) = blobs.into_iter().partition(|(k, _)| have.iter().any(|h| h == k));
        let mut fields = vec![
            ("id", int(t.id)),
            ("playOrder", if t.number > 0 { int(t.number) } else { Value::Null }),
            ("length", int(t.samples.max(0) * 1000 / (t.rate as i64).max(1) / 1000)),
            ("bpm", int(t.bpm.round() as i64)),
            ("year", if t.year > 0 { int(t.year) } else { Value::Null }),
            ("path", text(&t.path)),
            ("filename", text(&t.filename)),
            ("bitrate", if t.bitrate > 0 { int(t.bitrate) } else { Value::Null }),
            ("bpmAnalyzed", if t.bpm > 0.0 { Value::Real(t.bpm) } else { Value::Null }),
            ("albumArtId", int(1)),
            ("fileBytes", int(t.bytes as i64)),
            ("title", text(&t.title)),
            ("artist", text(&t.artist)),
            ("album", text(&t.album)),
            ("genre", text(&t.genre)),
            ("comment", text(&t.comment)),
            ("label", text(&t.label)),
            ("key", t.key.map_or(Value::Null, Value::Integer)),
            ("rating", int(i64::from(t.rating) * 20)),
            ("isPlayed", int(0)),
            ("fileType", text(&t.file_type)),
            ("isAnalyzed", int(1)),
            ("dateCreated", int(0)),
            ("dateAdded", int(now)),
            ("isAvailable", int(1)),
            ("isMetadataOfPackedTrackChanged", int(0)),
            ("isPerfomanceDataOfPackedTrackChanged", int(0)),
            ("isMetadataImported", int(1)),
            ("pdbImportKey", int(0)),
            ("isBeatGridLocked", int(0)),
            ("streamingFlags", int(0)),
            ("explicitLyrics", int(0)),
            ("lastEditTime", int(0)),
        ];
        fields.extend(own);
        let id = insert(&tx, "Track", &have, fields)?;
        let blobs: Vec<(&str, Value)> = apart.into_iter().filter(|(k, _)| perf.iter().any(|h| h == k)).collect();
        if blobs.is_empty() {
            ids.insert(t.pdb_id, id);
            continue;
        }
        let set: Vec<String> = blobs.iter().enumerate().map(|(i, (k, _))| format!("{k} = ?{}", i + 1)).collect();
        let mut values: Vec<Value> = blobs.into_iter().map(|b| b.1).collect();
        values.push(Value::Integer(id));
        tx.execute(&format!("UPDATE PerformanceData SET {} WHERE trackId = ?{}", set.join(", "), values.len()), rusqlite::params_from_iter(values))?;
        ids.insert(t.pdb_id, id);
    }
    // the playlist tree, in rekordbox's order: each one added after its last sibling (Engine's
    // triggers link it in); folders are playlists that hold playlists
    let lists = columns(&tx, "Playlist")?;
    let edited: String = tx.query_row("SELECT strftime('%Y-%m-%d %H:%M:%f', 'now')", [], |r| r.get(0))?;
    let mut count = 0;
    let mut todo: Vec<(u32, i64)> = vec![(0, 0)];
    // each folder once: a damaged tree (an id twice, a folder inside itself) can't go round forever
    let mut done = std::collections::HashSet::new();
    while let Some((parent, engine_parent)) = todo.pop() {
        if !done.insert(parent) {
            continue;
        }
        let mut kids: Vec<&rbl_pdb::PlaylistNode> = nodes.iter().filter(|n| n.parent_id == parent && n.id != parent).collect();
        kids.sort_by_key(|n| (n.sort_order, n.id));
        let mut taken: Vec<String> = Vec::new();
        let mut added = Vec::new();
        for n in kids {
            // Engine wants each name once in a folder
            let base = if n.name.trim().is_empty() { "Playlist".to_string() } else { n.name.clone() };
            let mut title = base.clone();
            let mut k = 2;
            while taken.iter().any(|t| t.eq_ignore_ascii_case(&title)) {
                title = format!("{base} ({k})");
                k += 1;
            }
            taken.push(title.clone());
            let id = insert(&tx, "Playlist", &lists, vec![
                ("title", Value::Text(title)),
                ("parentListId", int(engine_parent)),
                ("isPersisted", int(1)),
                ("nextListId", int(0)),
                ("lastEditTime", Value::Text(edited.clone())),
                ("isExplicitlyExported", int(1)),
            ])?;
            count += 1;
            if !n.is_folder {
                let mut songs: Vec<&rbl_pdb::PlaylistEntry> = entries.iter().filter(|e| e.playlist_id == n.id).collect();
                songs.sort_by_key(|e| e.entry_index);
                let mut prev: Option<i64> = None;
                let mut seen = std::collections::HashSet::new();
                for e in songs {
                    // a song once in each list, as Engine has it
                    let Some(&track) = ids.get(&e.track_id) else { continue };
                    if !seen.insert(track) {
                        continue;
                    }
                    tx.execute(
                        "INSERT INTO PlaylistEntity (listId, trackId, databaseUuid, nextEntityId, membershipReference) VALUES (?1, ?2, ?3, 0, 0)",
                        rusqlite::params![id, track, uuid],
                    )?;
                    let me = tx.last_insert_rowid();
                    if let Some(p) = prev {
                        tx.execute("UPDATE PlaylistEntity SET nextEntityId = ?1 WHERE id = ?2", [me, p])?;
                    }
                    prev = Some(me);
                }
            }
            added.push((n.id, id));
        }
        // children after their parents; the stack takes them in reverse so siblings keep order
        todo.extend(added.into_iter().rev());
    }
    tx.commit()?;
    let ok: String = db.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if ok != "ok" {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_go_round_the_circle_of_fifths() {
        assert_eq!(engine_key("C"), Some(0));
        assert_eq!(engine_key("Am"), Some(1));
        assert_eq!(engine_key("G"), Some(2));
        assert_eq!(engine_key("Em"), Some(3));
        assert_eq!(engine_key("8A"), Some(1));
        assert_eq!(engine_key("7B"), Some(22));
        assert_eq!(engine_key("C#m"), engine_key("Dbm"));
        assert_eq!(engine_key("12A"), Some(9));
        assert_eq!(engine_key(""), None);
        assert_eq!(engine_key("13A"), None);
        // back the way dubplate's Engine DJ reader turns them into Camelot
        for k in 0..24 {
            let c = format!("{}{}", (k / 2 + 7) % 12 + 1, if k % 2 == 1 { 'A' } else { 'B' });
            assert_eq!(engine_key(&c), Some(k));
        }
    }

    #[test]
    fn beat_grids_are_normalised_as_libdjinterop_does() {
        // libdjinterop: {0, 22050}, {400, 22050 + 400 spb} over 8,820,000 samples at 128 BPM
        let spb = 44_100.0 * 60.0 / 128.0;
        let g = normalize(vec![(22_050.0, 0), (22_050.0 + 400.0 * spb, 400)], 8_820_000.0);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].1, -4);
        assert!((g[0].0 - (22_050.0 - 4.0 * spb)).abs() < 1e-6);
        assert_eq!(g[1].1, 426); // as libdjinterop's own: 430 beats on from -4
        assert!(g[1].0 >= 8_820_000.0 && g[1].0 - spb < 8_820_000.0);
        // from rekordbox's beats: the bar's first beat is beat 0, a marker where the tempo changes
        let b = |n, tempo, ms| rbl_anlz::Beat { beat_number: n, tempo_x100: tempo, time_ms: ms };
        let beats = [b(3, 12000, 0), b(4, 12000, 500), b(1, 12000, 1000), b(2, 12000, 1500), b(3, 15000, 2000), b(4, 15000, 2400), b(1, 15000, 2800)];
        let g = grid(&beats, 1000.0, 3000, 0.0);
        assert_eq!(g.iter().map(|m| m.1).collect::<Vec<_>>(), [-4, 2, 5]);
        assert!((g[0].0 - (-1000.0)).abs() < 1e-9); // 2 beats before 0, at 500 a beat
        assert!((g[1].0 - 2000.0).abs() < 1e-9);
        assert!((g[2].0 - 3200.0).abs() < 1e-9); // the next beat past the end
        // an MP3 Engine counts from 51 samples later: every beat 51 sooner
        let g = grid(&beats, 1000.0, 3000, 51.0);
        assert_eq!(g.iter().map(|m| m.1).collect::<Vec<_>>(), [-4, 2, 5]);
        assert!((g[0].0 - (-1051.0)).abs() < 1e-9 && (g[1].0 - 1949.0).abs() < 1e-9 && (g[2].0 - 3149.0).abs() < 1e-9, "{g:?}");
    }

    #[test]
    fn an_mp3s_cues_move_onto_engines_timeline() {
        let cue = |hot: u32, kind: u8, ms: u32, end: u32| rbl_anlz::CueEntry {
            hot_cue: hot,
            active_loop: false,
            kind,
            time_ms: ms,
            loop_time_ms: end,
            color_id: 0,
            comment: None,
            color_code: None,
            rgb: None,
        };
        let mut t = Track { rate: 1000.0, lead: 51.0, ..Track::default() };
        place_cues(&mut t, &[cue(1, 1, 2000, 0), cue(2, 1, 20, 0), cue(0, 1, 500, 0), cue(0, 2, 4000, 6000)]);
        assert_eq!(t.cues[0].as_ref().map(|c| c.1), Some(1949.0));
        assert_eq!(t.cues[1].as_ref().map(|c| c.1), Some(0.0)); // in the lead-in: the start
        assert_eq!(t.main_cue, 449.0);
        assert_eq!(t.loops[0].as_ref().map(|l| (l.1, l.2)), Some((3949.0, 5949.0)));
    }

    #[test]
    fn blobs_read_back_with_the_reader() {
        let mut t = Track { rate: 44_100.0, samples: 8_820_000, key: Some(1), main_cue: 22_050.0, ..Track::default() };
        t.cues[0] = Some(("Drop".into(), 441_000.0, [255, 0, 0]));
        t.cues[2] = Some(("Cue 3".into(), 882_000.0, [0, 255, 0]));
        t.loops[1] = Some(("Loop 2".into(), 100_000.0, 200_000.0, [0, 0, 255]));
        t.grid = vec![(1_000.0, -4), (9_000_000.0, 427)];
        let mut cues = Vec::new();
        crate::enginedj::quick_cues(&quick_cues(&t), 44_100.0, &mut cues).unwrap();
        crate::enginedj::loops(&loops(&t), 44_100.0, &mut cues).unwrap();
        assert_eq!(cues.len(), 4, "{cues:?}"); // two hot cues, the main cue as a memory cue, a loop
        let (rate, first) = crate::enginedj::beat_data(&beat_data(&t)).unwrap();
        assert_eq!(rate, 44_100.0);
        assert!(first.is_some());
        assert_eq!(crate::enginedj::track_rate(&track_data(&t)), Some(44_100.0));
        // a long label is cut on a character, never inside one
        let mut b = Vec::new();
        push_label(&mut b, &"é".repeat(200));
        assert_eq!(b[0], 254);
        assert!(std::str::from_utf8(&b[1..]).is_ok());
    }

    /// the song djtool (libdjinterop) writes, for comparing the two byte for byte:
    /// ENGINE_REF_OUT=dir cargo test write_libdjinterop_reference -- --ignored
    #[test]
    #[ignore]
    fn write_libdjinterop_reference() {
        let Ok(out) = std::env::var("ENGINE_REF_OUT") else { return };
        let spb = 44_100.0 * 60.0 / 128.0;
        let mut t = Track {
            pdb_id: 7,
            path: "../Contents/Artist/Album/song.mp3".into(),
            filename: "song.mp3".into(),
            file_type: "mp3".into(),
            title: "Song".into(),
            artist: "Artist".into(),
            album: "Album".into(),
            genre: "Techno".into(),
            comment: "nice".into(),
            year: 2020,
            number: 3,
            bpm: 128.0,
            bitrate: 320,
            rating: 3,
            bytes: 1_234_567,
            rate: 44_100.0,
            samples: 8_820_000,
            key: Some(1),
            main_cue: 22_050.0,
            grid: normalize(vec![(22_050.0, 0), (22_050.0 + 400.0 * spb, 400)], 8_820_000.0),
            wave: (0..1024).map(|i| [(i % 256) as u8, (i / 4) as u8, 7]).collect(),
            ..Track::default()
        };
        t.cues[0] = Some(("Drop".into(), 441_000.0, [255, 0, 0]));
        t.cues[2] = Some(("Cue 3".into(), 882_000.0, [0, 255, 0]));
        t.loops[1] = Some(("Loop 2".into(), 100_000.0, 200_000.0, [0, 0, 255]));
        let n = |id, parent_id, sort_order, is_folder, name: &str| rbl_pdb::PlaylistNode { id, parent_id, sort_order, is_folder, name: name.into() };
        let nodes = [n(1, 0, 0, false, "Friday"), n(2, 0, 1, true, "Sets"), n(3, 2, 0, false, "Saturday")];
        let e = |p| rbl_pdb::PlaylistEntry { entry_index: 0, track_id: 7, playlist_id: p };
        for (v, _, _) in VERSIONS {
            let dir = Path::new(&out).join(v).join("Database2");
            std::fs::create_dir_all(&dir).unwrap();
            let _ = std::fs::remove_file(dir.join("m.db"));
            assert_eq!(build(&dir.join("m.db"), v, "u", std::slice::from_ref(&t), &nodes, &[e(1), e(3)]).unwrap(), 3);
        }
    }

    #[test]
    fn damaged_trees_and_grids_end() {
        // an id twice in the playlist tree, so a folder is inside itself: each folder is gone into once
        let n = |id, parent_id, sort_order, is_folder, name: &str| rbl_pdb::PlaylistNode { id, parent_id, sort_order, is_folder, name: name.into() };
        let nodes = [n(5, 0, 0, true, "Gigs"), n(6, 5, 0, true, "2026"), n(5, 6, 0, true, "Gigs again"), n(7, 6, 1, false, "Friday")];
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(build(&tmp.path().join("m.db"), "3.0.0", "u", &[], &nodes, &[]).unwrap(), 4);
        // two beats at the same time (a damaged analysis): no grid, rather than one that runs off
        assert!(normalize(vec![(1_000.0, 0), (1_000.0, 4)], 10_000.0).is_empty());
        assert!(normalize(vec![(500.0, 0), (1_000.0, 4), (1_000.0, 8)], 10_000.0).is_empty());
        assert!(normalize(vec![(1_000.0, 0), (500.0, 4)], 10_000.0).is_empty());
    }

    #[test]
    fn deck_cues_stay_until_rekordbox_changes_them() {
        let song = |at: f64| {
            let mut t = Track { path: "../Contents/a.mp3".into(), rate: 44_100.0, samples: 441_000, ..Default::default() };
            t.cues[0] = Some(("Drop".into(), at, [255, 0, 0]));
            vec![t]
        };
        let deck = b"cues a deck saved".to_vec();
        // the first write: nothing before it
        let mut t = song(1000.0);
        let (rec, n) = carry(&mut t, &HashMap::new(), &Record::new());
        assert_eq!((n, t[0].id), (0, 1));
        // a deck changed its cue points: they stay, under the same id
        let old = HashMap::from([(t[0].path.clone(), Before { id: 7, cues: Some(deck.clone()), loops: Some(loops(&t[0])) })]);
        let mut t = song(1000.0);
        let (rec, n) = carry(&mut t, &old, &rec);
        assert_eq!((n, t[0].id, t[0].deck_cues.as_ref(), t[0].deck_loops.as_ref()), (1, 7, Some(&deck), None));
        // the next write, nothing changed since: still the deck's
        let mut t = song(1000.0);
        let (rec, n) = carry(&mut t, &old, &rec);
        assert_eq!((n, t[0].deck_cues.as_ref()), (1, Some(&deck)));
        // the cue moved in rekordbox since (the deck left it alone): rekordbox's go in
        let mut t = song(2000.0);
        let (_, n) = carry(&mut t, &old, &rec);
        assert_eq!((n, t[0].deck_cues.as_ref()), (0, None));
        // a new song comes after the ids there are
        let mut t = song(1000.0);
        t.push(Track { path: "../Contents/b.mp3".into(), ..Default::default() });
        carry(&mut t, &old, &Record::new());
        assert_eq!((t[0].id, t[1].id), (7, 8));
    }

    #[test]
    fn deck_changes_are_seen() {
        let tmp = tempfile::tempdir().unwrap();
        let st = tmp.path().to_string_lossy().into_owned();
        let db = db_dir(&st).join("m.db");
        assert_eq!(deck_changed(&st), None); // no library
        std::fs::create_dir_all(db_dir(&st)).unwrap();
        std::fs::write(&db, b"library").unwrap();
        std::fs::create_dir_all(marker(&st).parent().unwrap()).unwrap();
        std::fs::write(marker(&st), "u\n3.0.0\n").unwrap();
        assert_eq!(deck_changed(&st), None); // an older dubplate's note: can't tell
        std::fs::write(marker(&st), format!("u\n3.0.0\n{}\n", stamp(&db).unwrap())).unwrap();
        assert_eq!(deck_changed(&st), Some(false));
        // FAT's 2-second file times aren't a change
        let f = || std::fs::File::options().write(true).open(&db).unwrap();
        let t = std::fs::metadata(&db).unwrap().modified().unwrap();
        f().set_modified(t + std::time::Duration::from_secs(2)).unwrap();
        assert_eq!(deck_changed(&st), Some(false));
        f().set_modified(t + std::time::Duration::from_secs(60)).unwrap();
        assert_eq!(deck_changed(&st), Some(true));
        f().set_modified(t).unwrap();
        std::fs::write(&db, b"library+").unwrap();
        f().set_modified(t).unwrap();
        assert_eq!(deck_changed(&st), Some(true)); // another size
        std::fs::write(&db, b"library").unwrap();
        f().set_modified(t).unwrap();
        assert_eq!(deck_changed(&st), Some(false));
        // changes a deck left beside it
        std::fs::write(db_dir(&st).join("m.db-wal"), b"").unwrap();
        assert_eq!(deck_changed(&st), Some(false));
        std::fs::write(db_dir(&st).join("m.db-wal"), b"pages").unwrap();
        assert_eq!(deck_changed(&st), Some(true));
    }

    #[test]
    fn engine_versions_pick_their_schema() {
        let s = |w| schema_for(w).unwrap();
        assert_eq!(s("4.1"), "3.0.0");
        assert_eq!(s("4.2.1"), "3.0.0");
        assert_eq!(s("5"), "3.0.0");
        assert_eq!(s("4.0.1"), "2.21.2");
        assert_eq!(s("4.0"), "2.21.1");
        assert_eq!(s("3.4"), "2.21.0");
        assert_eq!(s("3.0.1"), "2.20.3");
        assert_eq!(s("v2.4"), "2.20.2");
        assert_eq!(s("2.3"), "2.20.1");
        assert_eq!(s("2"), "2.18.0");
        assert_eq!(s("off"), "");
        assert!(schema_for("1.6").is_err());
        assert!(schema_for("latest").is_err());
        assert!(VERSIONS.iter().all(|v| version_name(v.0).is_some()));
    }

    #[test]
    fn new_ids_look_like_engines() {
        let u = new_uuid("/media/x");
        assert_eq!(u.len(), 36);
        assert_eq!(u.as_bytes()[14], b'4');
        assert!(matches!(u.as_bytes()[19], b'8' | b'9' | b'a' | b'b'));
        assert_ne!(u, new_uuid("/media/y"));
    }
}
