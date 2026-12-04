//! Engine DJ (the Denon DJ, Numark and Rane players' app): its playlists as song lists, "already
//! has it", and its beat grids, keys, hot cues and saved loops for songs that go on a stick. Only
//! read, never written, from a private copy of each library's Database2/m.db (Engine DJ 2.0 and
//! later: schema 2.x, and 3.x from Engine DJ 4.1).
//! - A library is an "Engine Library" folder: in Music on the computer, and at the top of each
//!   drive Engine DJ prepared for the players. Its songs' paths are relative to that folder.
//! - Performance data, as libdjinterop documents it: the beat grid, hot cues and main cue are
//!   zlib with their length in front, the loops aren't; positions count samples.

use crate::paths::{self, join};
use crate::rekordbox_app::{int, is_file_path, private_copy, text, usable_bpm};
use crate::traktor::{Collection, Cue, Entry, Nml, Playlist};
use rusqlite::types::ValueRef;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::{Arc, Mutex};

const FOLDER: &str = "Engine Library";

/// a library's database: Engine Library/Database2/m.db
fn db_file(dir: &str) -> String {
    join(&join(dir, "Database2"), "m.db")
}

// ---------------------------------------------------------------------------- performance data

/// bytes read from the front
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (a, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*a)
    }
    fn f64_be(&mut self) -> Option<f64> {
        self.take().map(f64::from_be_bytes)
    }
    fn f64_le(&mut self) -> Option<f64> {
        self.take().map(f64::from_le_bytes)
    }
    /// how many follow (a 64-bit number), when it's a sane number
    fn count(n: [u8; 8], big_endian: bool) -> Option<usize> {
        let n = if big_endian { i64::from_be_bytes(n) } else { i64::from_le_bytes(n) };
        usize::try_from(n).ok().filter(|n| *n <= 100_000)
    }
    /// a name: its length (a byte), then UTF-8
    fn label(&mut self) -> Option<String> {
        let [n] = self.take::<1>()?;
        let (s, rest) = self.0.split_at_checked(usize::from(n))?;
        self.0 = rest;
        Some(String::from_utf8_lossy(s).trim().to_string())
    }
    /// a colour (alpha, red, green, blue) as RGB; None when it's all 0 (not set)
    fn color(&mut self) -> Option<Option<u32>> {
        let [a, r, g, b] = self.take::<4>()?;
        Some((a | r | g | b != 0).then(|| u32::from_be_bytes([0, r, g, b])))
    }
}

/// a blob Engine compressed: its length (4 bytes, big-endian), then zlib
pub(crate) fn inflate(blob: &[u8]) -> Option<Vec<u8>> {
    let (len, z) = blob.split_first_chunk::<4>()?;
    if u32::from_be_bytes(*len) == 0 {
        return None;
    }
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(z).take(1 << 24).read_to_end(&mut out).ok()?;
    Some(out)
}

/// a sample rate audio can have (a damaged one would put every cue at infinity)
fn sample_rate(r: f64) -> Option<f64> {
    (8_000.0..=384_000.0).contains(&r).then_some(r)
}

/// beatData -> the sample rate (what positions count in) and the beat grid, as a tempo and the
/// first downbeat in ms. The grid the DJ moved wins over the analysis's; its first two markers
/// (sample, beat number) give the tempo, and beats 0, 4, 8… start bars, as Engine counts them.
pub(crate) fn beat_data(blob: &[u8]) -> Option<(f64, Option<(f64, f64)>)> {
    fn markers(b: &mut Bytes) -> Option<Vec<(f64, i64)>> {
        let n = Bytes::count(b.take()?, true)?;
        (0..n)
            .map(|_| {
                let at = b.f64_le()?;
                let beat = i64::from_le_bytes(b.take()?);
                b.take::<8>()?; // beats to the next marker, and a number no one knows
                Some((at, beat))
            })
            .collect()
    }
    let d = inflate(blob)?;
    let mut b = Bytes(&d);
    let rate = sample_rate(b.f64_be()?)?;
    b.take::<9>()?; // the song's length in samples, and whether the grid was set
    let analysed = markers(&mut b)?;
    let moved = markers(&mut b).unwrap_or_default();
    let m = if moved.len() >= 2 { moved } else { analysed };
    let grid = match m[..] {
        // (beat numbers far apart enough to overflow: a damaged grid)
        [(s0, b0), (s1, b1), ..] if s1 > s0 => b1.checked_sub(b0).filter(|&n| n > 0).and_then(|n| {
            let per_beat = (s1 - s0) / n as f64;
            usable_bpm(60.0 * rate / per_beat).map(|bpm| (bpm, (s0 - b0 as f64 * per_beat).rem_euclid(4.0 * per_beat) / rate * 1000.0))
        }),
        _ => None,
    };
    Some((rate, grid))
}

/// trackData's sample rate, for a song with no grid
pub(crate) fn track_rate(blob: &[u8]) -> Option<f64> {
    sample_rate(Bytes(&inflate(blob)?).f64_be()?)
}

/// quickCues -> hot cues (pads 1-8 = A-H) and the main cue, as a memory cue (as Mixxx's is)
pub(crate) fn quick_cues(blob: &[u8], rate: f64, out: &mut Vec<Cue>) -> Option<()> {
    let d = inflate(blob)?;
    let mut b = Bytes(&d);
    let n = Bytes::count(b.take()?, true)?;
    for i in 0..n {
        let name = b.label()?;
        let at = b.f64_be()?;
        let color = b.color()?;
        if at.is_finite() && at >= 0.0 {
            // an empty pad is at -1
            let hotcue = u8::try_from(i).ok().filter(|i| *i < 16);
            out.push(Cue { name, kind: 0, start_ms: at / rate * 1000.0, len_ms: 0.0, hotcue, color: hotcue.and(color) });
        }
    }
    let main = b.f64_be()?;
    if main.is_finite() && main > 0.0 {
        out.push(Cue { name: String::new(), kind: 0, start_ms: main / rate * 1000.0, len_ms: 0.0, hotcue: None, color: None });
    }
    Some(())
}

/// loops (not compressed, little-endian) -> the saved loops (pads 1-8), as memory loops
pub(crate) fn loops(blob: &[u8], rate: f64, out: &mut Vec<Cue>) -> Option<()> {
    let mut b = Bytes(blob);
    let n = Bytes::count(b.take()?, false)?;
    for _ in 0..n {
        let name = b.label()?;
        let (start, end) = (b.f64_le()?, b.f64_le()?);
        let [start_set, end_set] = b.take::<2>()?;
        b.color()?;
        if start_set != 0 && end_set != 0 && start.is_finite() && end.is_finite() && start >= 0.0 && end > start {
            out.push(Cue { name, kind: 5, start_ms: start / rate * 1000.0, len_ms: (end - start) / rate * 1000.0, hotcue: None, color: None });
        }
    }
    Some(())
}

/// Engine's key numbers (0 C, 1 Am, 2 G, 3 Em … round the circle of fifths, each major key then
/// its relative minor) as rekordbox's names
fn key_name(k: i64) -> Option<String> {
    (0..24).contains(&k).then(|| crate::serato::key_name(&format!("{}{}", (k / 2 + 7) % 12 + 1, if k % 2 == 0 { 'B' } else { 'A' })))?
}

// ---------------------------------------------------------------------------- m.db

fn blob<'a>(r: &'a rusqlite::Row, i: usize) -> &'a [u8] {
    match r.get_ref(i) {
        Ok(ValueRef::Blob(b)) => b,
        _ => &[],
    }
}

/// a number column, None when it's empty
fn number(r: &rusqlite::Row, i: usize) -> Option<f64> {
    match r.get_ref(i) {
        Ok(ValueRef::Integer(n)) => Some(n as f64),
        Ok(ValueRef::Real(f)) => Some(f),
        _ => None,
    }
}

/// a playlist's song: its library's id and its id there
type SongRef = (String, i64);

/// (id, the next one's id, the item), to be put in order by chain()
type Linked<T> = Vec<(i64, i64, T)>;

/// items that each name the one after them (0 = the last), in that order; any a broken chain
/// leaves out come after, by id
fn chain<T>(items: Linked<T>) -> Vec<T> {
    let nexts: HashSet<i64> = items.iter().map(|i| i.1).collect();
    let mut heads: Vec<i64> = items.iter().map(|i| i.0).filter(|id| !nexts.contains(id)).collect();
    heads.sort_unstable();
    let mut by_id: HashMap<i64, (i64, T)> = items.into_iter().map(|(id, next, t)| (id, (next, t))).collect();
    let mut out = Vec::with_capacity(by_id.len());
    for mut at in heads {
        while let Some((next, t)) = by_id.remove(&at) {
            out.push(t);
            at = next;
        }
    }
    let mut rest: Vec<_> = by_id.into_iter().collect();
    rest.sort_unstable_by_key(|r| r.0);
    out.extend(rest.into_iter().map(|(_, (_, t))| t));
    out
}

/// one library read: its id (a playlist names a song by its library's id and the song's id
/// there), its songs by id, and its playlists with their songs so named
#[derive(Default)]
struct Library {
    uuid: String,
    songs: HashMap<i64, String>,
    entries: HashMap<String, Entry>,
    lists: Vec<(String, Vec<SongRef>)>,
}

/// read the library in an Engine Library folder, from a private copy of its m.db
fn read_library(dir: &str) -> Result<Library, String> {
    let file = db_file(dir);
    let (_copy, copy) = private_copy(&file, "Engine DJ")?;
    let err = |e: rusqlite::Error| format!("can't read the Engine DJ library {file} ({e})");
    let db = rusqlite::Connection::open(&copy).map_err(err)?;
    let (uuid, major) = db
        .query_row("SELECT uuid, schemaVersionMajor FROM Information ORDER BY id LIMIT 1", [], |r| Ok((text(r, 0), int(r, 1))))
        .map_err(|e| format!("{file} isn't an Engine DJ library dubplate can read ({e})"))?;
    if major < 2 {
        return Err(format!("{file} is from Engine Prime 1: open it in Engine DJ 2 or later once, and it's updated"));
    }
    let mut lib = Library { uuid, ..Default::default() };
    {
        // Engine DJ 2 keeps the performance data in Track (PerformanceData is a view of it),
        // Engine DJ 4.1 in a table of its own
        let mut st = db
            .prepare(
                "SELECT t.id, t.path, t.fileBytes, t.artist, t.title, t.album, t.bpmAnalyzed, t.bpm, t.key, t.genre, t.comment, t.rating,
                        p.beatData, p.trackData, p.quickCues, p.loops
                 FROM Track t LEFT JOIN PerformanceData p ON p.trackId = t.id",
            )
            .map_err(err)?;
        let mut rows = st.query([]).map_err(err)?;
        while let Some(r) = rows.next().map_err(err)? {
            let rel = text(r, 1);
            if rel.is_empty() {
                continue; // a song from a streaming service: a uri, no file
            }
            let path = if is_file_path(&rel) { rel } else { paths::abspath(&join(dir, &rel)) };
            let (rate, grid) = beat_data(blob(r, 12)).map_or((None, None), |(rate, g)| (Some(rate), g));
            let mut e = Entry {
                artist: text(r, 3),
                title: text(r, 4),
                album: text(r, 5),
                path: path.clone(),
                size_kb: (int(r, 2).max(0) as u64).div_ceil(1024),
                // the grid's tempo (the grid goes with it), else the analysis's
                bpm: grid.map(|g| g.0).or_else(|| number(r, 6).and_then(usable_bpm)).or_else(|| number(r, 7).and_then(usable_bpm)),
                grid_ms: grid.map(|g| g.1),
                key: number(r, 8).and_then(|k| key_name(k as i64)),
                genre: text(r, 9),
                comment: text(r, 10),
                rating: ((int(r, 11).clamp(0, 100) + 10) / 20) as u8, // 0-100, 20 a star
                ..Default::default()
            };
            if let Some(rate) = rate.or_else(|| track_rate(blob(r, 13))) {
                quick_cues(blob(r, 14), rate, &mut e.cues);
                loops(blob(r, 15), rate, &mut e.cues);
                e.cues.sort_by(|a, b| a.start_ms.total_cmp(&b.start_ms));
            }
            lib.songs.insert(int(r, 0), path.clone());
            lib.entries.insert(path, e);
        }
    }
    // playlists (a playlist can hold songs and playlists both), each naming the one after it
    let mut kids: HashMap<i64, Linked<(i64, String)>> = HashMap::new();
    let mut ids = HashSet::new();
    {
        let mut st = db.prepare("SELECT id, title, parentListId, nextListId FROM Playlist").map_err(err)?;
        let mut rows = st.query([]).map_err(err)?;
        while let Some(r) = rows.next().map_err(err)? {
            ids.insert(int(r, 0));
            kids.entry(int(r, 2)).or_default().push((int(r, 0), int(r, 3), (int(r, 0), text(r, 1))));
        }
    }
    let mut songs: HashMap<i64, Linked<SongRef>> = HashMap::new();
    {
        let mut st = db.prepare("SELECT id, listId, trackId, databaseUuid, nextEntityId FROM PlaylistEntity").map_err(err)?;
        let mut rows = st.query([]).map_err(err)?;
        while let Some(r) = rows.next().map_err(err)? {
            let in_lib = Some(text(r, 3)).filter(|u| !u.is_empty()).unwrap_or_else(|| lib.uuid.clone());
            songs.entry(int(r, 1)).or_default().push((int(r, 0), int(r, 4), (in_lib, int(r, 2))));
        }
    }
    let mut kids: HashMap<i64, Vec<(i64, String)>> = kids.into_iter().map(|(p, v)| (p, chain(v))).collect();
    let mut songs: HashMap<i64, Vec<SongRef>> = songs.into_iter().map(|(l, v)| (l, chain(v))).collect();
    fn walk(parent: i64, name: &str, depth: u8, kids: &mut HashMap<i64, Vec<(i64, String)>>, songs: &mut HashMap<i64, Vec<SongRef>>, out: &mut Vec<(String, Vec<SongRef>)>) {
        let Some(lists) = kids.remove(&parent) else { return };
        for (id, title) in lists {
            let here = if name.is_empty() { title } else { format!("{name} / {title}") };
            if let Some(s) = songs.remove(&id) {
                out.push((here.clone(), s));
            }
            if depth < 32 {
                walk(id, &here, depth + 1, kids, songs, out);
            }
        }
    }
    // the top: 0, but any parent that isn't a playlist itself will do
    let mut tops: Vec<i64> = kids.keys().copied().filter(|p| !ids.contains(p)).collect();
    tops.sort_unstable();
    for p in tops {
        walk(p, "", 0, &mut kids, &mut songs, &mut lib.lists);
    }
    Ok(lib)
}

/// a drive's name, for the lists in the Engine Library at its top ("SANDISK", "E:")
fn drive_name(dir: &str) -> String {
    let top = paths::dirname(dir.trim_end_matches(['/', '\\'])).trim_end_matches(['/', '\\']);
    Some(paths::basename(top)).filter(|b| !b.is_empty()).unwrap_or(top).to_string()
}

/// the libraries (folder, and what goes before its lists' names: "" for the computer's) as one
fn load_all(dirs: &[(String, String)]) -> Result<Nml, String> {
    let libs = dirs.iter().map(|(d, _)| read_library(d)).collect::<Result<Vec<_>, _>>()?;
    let by_ref: HashMap<(&str, i64), &String> = libs.iter().flat_map(|l| l.songs.iter().map(|(id, p)| ((l.uuid.as_str(), *id), p))).collect();
    let mut nml = Nml::default();
    for (lib, (_, top)) in libs.iter().zip(dirs) {
        for (name, songs) in &lib.lists {
            // a song in a library that isn't here (a drive not plugged in) is left out
            let keys = songs.iter().filter_map(|(db, id)| by_ref.get(&(db.as_str(), *id)).map(|p| (*p).clone())).collect();
            nml.playlists.push(Playlist { name: if top.is_empty() { name.clone() } else { format!("{top} / {name}") }, keys });
        }
    }
    for lib in libs {
        nml.entries.extend(lib.entries);
    }
    Ok(nml)
}

// ---------------------------------------------------------------------------- where, and caching

/// Engine DJ's library on this computer: Music/Engine Library, on Windows and the Mac alike
pub fn find_home() -> Option<String> {
    Some(join(&join(&paths::home(), "Music"), FOLDER)).filter(|d| paths::isfile(&db_file(d)))
}

/// a library given in Settings: the Engine Library folder, its Database2 folder or m.db, or the
/// folder (or drive) it's in -> the Engine Library folder
fn folder_of(f: &str) -> Option<String> {
    let mut f = f.trim_end_matches(['/', '\\']).to_string();
    for up in ["m.db", "Database2"] {
        if paths::basename(&f).eq_ignore_ascii_case(up) {
            f = paths::dirname(&f).to_string();
        }
    }
    let f = if f.len() == 2 && f.ends_with(':') { format!("{f}\\") } else { f };
    [f.clone(), join(&f, FOLDER)].into_iter().find(|d| paths::isfile(&db_file(d)))
}

/// a look for libraries: when, with which setting, what was found
type Found = (std::time::Instant, Option<String>, Vec<(String, String)>);

/// the last look for libraries: drives come and go, but looking at every one each time is slow
static FOUND: Mutex<Option<Found>> = Mutex::new(None);

/// Settings: "engine_folder" is the computer's Engine Library (or its m.db), "off" to not use
/// Engine DJ; not set = its usual place. The drives' own libraries come too, either way, their
/// lists named after the drive. -> (folder, what goes before its lists' names)
pub fn library_dirs() -> Result<Vec<(String, String)>, String> {
    let set = crate::discover::setting_str("engine_folder");
    let home = match set.as_deref() {
        Some("off") => return Ok(Vec::new()),
        Some(f) => Some(folder_of(f).ok_or_else(|| format!("there's no Engine DJ library in {f} (Settings → DJ apps)"))?),
        None => None,
    };
    let same = |a: &str, b: &str| crate::traktor::plain_path(a).eq_ignore_ascii_case(&crate::traktor::plain_path(b));
    let mut g = FOUND.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let found = match g.as_ref().filter(|(t, s, _)| t.elapsed().as_secs() < 30 && *s == set) {
        Some((_, _, d)) => d.clone(),
        None => {
            let mut d: Vec<(String, String)> = home.or_else(find_home).map(|h| (h, String::new())).into_iter().collect();
            for (root, drive) in paths::drives().iter().map(|r| (r, join(r, FOLDER))) {
                // an Engine library dubplate made on a stick is that stick's rekordbox library
                // again, not anyone's Engine DJ collection
                if paths::isfile(&db_file(&drive)) && !d.iter().any(|(h, _)| same(h, &drive)) && crate::enginestick::ours(root).is_none() {
                    let name = drive_name(&drive);
                    d.push((drive, name));
                }
            }
            *g = Some((std::time::Instant::now(), set, d.clone()));
            d
        }
    };
    Ok(found)
}

/// for Settings: the folder given has an Engine DJ library -> what's saved
pub fn check_setting(f: &str) -> Result<String, String> {
    let f = paths::abspath(&paths::expanduser(f));
    folder_of(&f).ok_or_else(|| {
        format!(
            "There's no Engine DJ library (Engine Library/Database2/m.db) in {f}: choose the Engine Library folder (in Music on the computer, or at the top of a drive). An Engine Prime 1 library has no Database2 folder: open it in Engine DJ 2 or later once."
        )
    })
}

/// the files read: each m.db and the journal beside it
type Stamp = Vec<(String, Option<std::time::SystemTime>, u64)>;

fn stamp(dirs: &[(String, String)]) -> Stamp {
    let mut st = Stamp::new();
    for (d, _) in dirs {
        let db = db_file(d);
        for f in [db.clone(), format!("{db}-wal")] {
            if let Ok(md) = std::fs::metadata(paths::longp(&f)) {
                st.push((f, md.modified().ok(), md.len()));
            }
        }
    }
    st
}

/// a library read: its lists, and its songs to look up
type Loaded = (Arc<Nml>, Arc<Collection>);

/// the last library read, kept until it changes
static LOADED: Mutex<Option<(Stamp, Loaded)>> = Mutex::new(None);

fn loaded() -> Result<Option<Loaded>, String> {
    let dirs = library_dirs()?;
    if dirs.is_empty() {
        return Ok(None);
    }
    let st = stamp(&dirs);
    let mut g = LOADED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, (n, c))) = g.as_ref().filter(|(s, _)| *s == st) {
        return Ok(Some((n.clone(), c.clone())));
    }
    let nml = load_all(&dirs)?;
    let lists = Nml { entries: nml.entries.clone(), playlists: nml.playlists.clone() };
    let (n, c) = (Arc::new(lists), Arc::new(Collection::new(nml)));
    *g = Some((st, (n.clone(), c.clone())));
    Ok(Some((n, c)))
}

/// the Engine DJ library (Settings → DJ apps), for finding songs by file
pub fn collection() -> Result<Option<Arc<Collection>>, String> {
    Ok(loaded()?.map(|(_, c)| c))
}

/// the Engine DJ library with its playlists, as a song-list source
pub fn playlists() -> Result<Option<Arc<Nml>>, String> {
    Ok(loaded()?.map(|(n, _)| n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn compress(raw: &[u8]) -> Vec<u8> {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(raw).unwrap();
        let mut out = (raw.len() as u32).to_be_bytes().to_vec();
        out.extend(z.finish().unwrap());
        out
    }

    /// beatData: 44.1 kHz, a grid of (sample, beat) markers as analysed and as moved
    fn beat_blob(analysed: &[(f64, i64)], moved: &[(f64, i64)]) -> Vec<u8> {
        beat_blob_at(44100.0, analysed, moved)
    }

    fn beat_blob_at(rate: f64, analysed: &[(f64, i64)], moved: &[(f64, i64)]) -> Vec<u8> {
        let mut b = rate.to_be_bytes().to_vec();
        b.extend(1e7f64.to_be_bytes());
        b.push(1);
        for grid in [analysed, moved] {
            b.extend((grid.len() as i64).to_be_bytes());
            for (at, beat) in grid {
                b.extend(at.to_le_bytes());
                b.extend(beat.to_le_bytes());
                b.extend([0; 8]);
            }
        }
        compress(&b)
    }

    /// quickCues: 8 pads (name, sample, ARGB; None = empty), then the main cue
    fn cue_blob(pads: &[Option<(&str, f64, [u8; 4])>], main: f64) -> Vec<u8> {
        let mut b = 8i64.to_be_bytes().to_vec();
        for i in 0..8 {
            let (name, at, argb) = pads.get(i).copied().flatten().unwrap_or(("", -1.0, [0; 4]));
            b.push(name.len() as u8);
            b.extend(name.as_bytes());
            b.extend(at.to_be_bytes());
            b.extend(argb);
        }
        b.extend(main.to_be_bytes());
        b.push(1);
        b.extend(main.to_be_bytes());
        compress(&b)
    }

    /// loops: 8 pads (name, start, end; None = empty), little-endian, not compressed
    fn loop_blob(pads: &[Option<(&str, f64, f64)>]) -> Vec<u8> {
        let mut b = 8i64.to_le_bytes().to_vec();
        for i in 0..8 {
            let p = pads.get(i).copied().flatten();
            let (name, s, e) = p.unwrap_or(("", -1.0, -1.0));
            b.push(name.len() as u8);
            b.extend(name.as_bytes());
            b.extend(s.to_le_bytes());
            b.extend(e.to_le_bytes());
            b.extend(if p.is_some() { [1, 1] } else { [0, 0] });
            b.extend([255, 0, 128, 255]);
        }
        b
    }

    /// a song: id, path, title, and its beatData, quickCues and loops
    type Song<'a> = (i64, &'a str, &'a str, Vec<u8>, Vec<u8>, Vec<u8>);

    /// an Engine Library with an m.db: performance data in Track as Engine DJ 2 keeps it, or in
    /// a table of its own (Engine DJ 4.1)
    fn library(dir: &std::path::Path, uuid: &str, v2: bool, songs: &[Song], lists: &[(i64, &str, i64, i64)], entities: &[(i64, i64, i64, &str, i64)]) {
        std::fs::create_dir_all(dir.join("Database2")).unwrap();
        let db = rusqlite::Connection::open(dir.join("Database2/m.db")).unwrap();
        let perf = "trackData BLOB, beatData BLOB, quickCues BLOB, loops BLOB";
        db.execute_batch(&format!(
            "CREATE TABLE Information (id INTEGER PRIMARY KEY, uuid TEXT, schemaVersionMajor INTEGER, schemaVersionMinor INTEGER, schemaVersionPatch INTEGER);
             CREATE TABLE Track (id INTEGER PRIMARY KEY, path TEXT, filename TEXT, fileBytes INTEGER, title TEXT, artist TEXT, album TEXT, genre TEXT, comment TEXT,
                                 bpm INTEGER, bpmAnalyzed REAL, key INTEGER, rating INTEGER, uri TEXT{});
             {}
             CREATE TABLE Playlist (id INTEGER PRIMARY KEY, title TEXT, parentListId INTEGER, isPersisted BOOLEAN, nextListId INTEGER);
             CREATE TABLE PlaylistEntity (id INTEGER PRIMARY KEY, listId INTEGER, trackId INTEGER, databaseUuid TEXT, nextEntityId INTEGER, membershipReference INTEGER);",
            if v2 { format!(", {perf}") } else { String::new() },
            if v2 {
                "CREATE VIEW PerformanceData AS SELECT id AS trackId, trackData, beatData, quickCues, loops FROM Track;".to_string()
            } else {
                format!("CREATE TABLE PerformanceData (trackId INTEGER PRIMARY KEY, {perf});")
            }
        ))
        .unwrap();
        db.execute("INSERT INTO Information VALUES (1, ?1, ?2, 0, 0)", rusqlite::params![uuid, if v2 { 2 } else { 3 }]).unwrap();
        for (id, path, title, beats, cues, lp) in songs {
            db.execute(
                "INSERT INTO Track (id, path, fileBytes, title, artist, bpmAnalyzed, key, rating) VALUES (?1, ?2, 5000000, ?3, 'Artist', 127.9, 17, 80)",
                rusqlite::params![id, path, title],
            )
            .unwrap();
            let blobs = rusqlite::params![id, compress(&48000f64.to_be_bytes()), beats, cues, lp];
            if v2 {
                db.execute("UPDATE Track SET trackData = ?2, beatData = ?3, quickCues = ?4, loops = ?5 WHERE id = ?1", blobs).unwrap();
            } else {
                db.execute("INSERT INTO PerformanceData VALUES (?1, ?2, ?3, ?4, ?5)", blobs).unwrap();
            }
        }
        for (id, title, parent, next) in lists {
            db.execute("INSERT INTO Playlist VALUES (?1, ?2, ?3, 1, ?4)", rusqlite::params![id, title, parent, next]).unwrap();
        }
        for (id, list, track, uuid, next) in entities {
            db.execute("INSERT INTO PlaylistEntity VALUES (?1, ?2, ?3, ?4, ?5, 0)", rusqlite::params![id, list, track, uuid, next]).unwrap();
        }
    }

    #[test]
    fn reads_songs_grids_cues_and_loops() {
        let tmp = tempfile::tempdir().unwrap();
        // 120 BPM at 44.1 kHz: 22050 samples a beat. The analysis put beat 0 at 1 s; the DJ moved
        // the grid so beat -4 is at 0.25 s, which puts the first downbeat at 250 ms
        let per_beat = 22050.0;
        let beats = beat_blob(&[(44100.0, 0), (44100.0 + 100.0 * per_beat, 100)], &[(11025.0, -4), (11025.0 + 400.0 * per_beat, 396)]);
        let cues = cue_blob(&[Some(("Drop", 44100.0 * 60.0, [255, 255, 0, 0])), None, Some(("", 88200.0, [0, 0, 0, 0]))], 11025.0);
        let lp = loop_blob(&[None, Some(("Build", 44100.0 * 30.0, 44100.0 * 34.0))]);
        for v2 in [true, false] {
            let dir = tmp.path().join(if v2 { "two" } else { "four" }).join(FOLDER);
            library(
                &dir,
                "u1",
                v2,
                &[(1, "../Music/Anoraak/Nightdrive.flac", "Nightdrive", beats.clone(), cues.clone(), lp.clone()), (2, "", "Streamed", vec![], vec![], vec![])],
                &[],
                &[],
            );
            let lib = read_library(&dir.to_string_lossy()).unwrap();
            assert_eq!(lib.entries.len(), 1, "the streamed song is left out");
            let (path, e) = lib.entries.iter().next().unwrap();
            assert_eq!(*path, paths::abspath(&join(&dir.to_string_lossy(), "../Music/Anoraak/Nightdrive.flac")));
            assert!(path.ends_with(&join(&join("Music", "Anoraak"), "Nightdrive.flac")) && !path.contains(".."));
            // the grid's tempo wins over the analysis's 127.9; Engine's 17 is F minor; 80 = 4 stars
            assert_eq!((e.bpm, e.grid_ms.map(f64::round), e.key.as_deref(), e.rating, e.size_kb), (Some(120.0), Some(250.0), Some("Fm"), 4, 4883));
            let got: Vec<_> = e.cues.iter().map(|c| (c.kind, c.start_ms.round(), c.len_ms.round(), c.hotcue, c.color, c.name.as_str())).collect();
            assert_eq!(
                got,
                [
                    (0, 250.0, 0.0, None, None, ""),
                    (0, 2000.0, 0.0, Some(2), None, ""),
                    (5, 30000.0, 4000.0, None, None, "Build"),
                    (0, 60000.0, 0.0, Some(0), Some(0xff0000), "Drop"),
                ]
            );
            assert_eq!(lib.songs[&1], *path);
        }
        // the analysis's grid when the DJ didn't move it: beat 0 at 1 s, so a downbeat at 1000 ms
        assert_eq!(beat_data(&beat_blob(&[(44100.0, 0), (44100.0 + 4.0 * 22050.0, 4)], &[])).unwrap().1.map(|g| (g.0, g.1.round())), Some((120.0, 1000.0)));
        assert!(beat_data(&[]).is_none() && beat_data(&[0, 0, 0, 9, 1, 2, 3]).is_none());
        // beat numbers so far apart that b1 - b0 overflowed (a panic in debug builds): no grid
        let r = beat_data(&beat_blob(&[(0.0, -2), (44100.0, i64::MAX)], &[])).unwrap();
        assert_eq!((r.0, r.1), (44100.0, None));
        // a sample rate no audio has would put every cue at infinity: not read
        for rate in [1e-300, 0.0, -44100.0, 100.0, 1e9, f64::INFINITY, f64::NAN] {
            assert!(beat_data(&beat_blob_at(rate, &[(0.0, 0), (22050.0, 1)], &[])).is_none(), "{rate}");
            assert!(track_rate(&compress(&rate.to_be_bytes())).is_none(), "{rate}");
        }
        for rate in [8000.0, 48000.0, 384_000.0] {
            assert_eq!(beat_data(&beat_blob_at(rate, &[(0.0, 0), (rate / 2.0, 1)], &[])).unwrap().1.map(|g| g.0), Some(120.0));
        }
        // the circle of fifths, majors then their minors
        let keys: Vec<_> = [0, 1, 2, 9, 10, 23, 24, -1].iter().map(|k| key_name(*k)).collect();
        assert_eq!(keys, [Some("C"), Some("Am"), Some("G"), Some("Dbm"), Some("B"), Some("Dm"), None, None].map(|k| k.map(String::from)));
    }

    #[test]
    fn reads_playlists_in_order_across_libraries() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("Music").join(FOLDER);
        let drive = tmp.path().join("SANDISK").join(FOLDER);
        let song = |id: i64, path: &'static str| (id, path, "", Vec::new(), Vec::new(), Vec::new());
        // Gigs (a folder that has songs too) holds Friday; Warmup comes after Gigs (Gigs names it)
        library(
            &home,
            "home",
            false,
            &[song(1, "a.mp3"), song(2, "b.mp3"), song(3, "c.mp3")],
            &[(10, "Warmup", 0, 0), (11, "Gigs", 0, 10), (12, "Friday", 11, 0)],
            &[
                // Friday: c, a, then a song from the drive's library, then one from a drive not here
                (100, 12, 1, "home", 102),
                (101, 12, 3, "", 100),
                (102, 12, 7, "stick", 103),
                (103, 12, 1, "gone", 0),
                (104, 11, 2, "home", 0),
                (105, 10, 2, "home", 0),
            ],
        );
        library(&drive, "stick", true, &[song(7, "Music/d.mp3")], &[(1, "Friday", 0, 0)], &[(1, 1, 7, "stick", 0)]);
        let (h, d) = (home.to_string_lossy().into_owned(), drive.to_string_lossy().into_owned());
        let nml = load_all(&[(h.clone(), String::new()), (d.clone(), drive_name(&d))]).unwrap();
        let lists: Vec<_> = nml.playlists.iter().map(|p| (p.name.as_str(), p.keys.len())).collect();
        assert_eq!(lists, [("Gigs", 1), ("Gigs / Friday", 3), ("Warmup", 1), ("SANDISK / Friday", 1)]);
        let at = |f: &str| join(&h, f);
        assert_eq!(nml.playlists[1].keys, [at("c.mp3"), at("a.mp3"), join(&join(&d, "Music"), "d.mp3")]);
        assert_eq!(nml.entries.len(), 4);
        // Settings: the folder, its Database2 or m.db, or what it's in
        for f in [h.clone(), join(&h, "Database2"), db_file(&h), tmp.path().join("Music").to_string_lossy().into_owned()] {
            assert_eq!(folder_of(&f).as_deref(), Some(h.as_str()), "{f}");
        }
        assert!(folder_of(&tmp.path().to_string_lossy()).is_none() && check_setting(&tmp.path().to_string_lossy()).is_err());
        assert_eq!(drive_name(&d), "SANDISK");
        // an Engine Prime 1 library (schema 1.x) isn't read
        let old = tmp.path().join("old").join(FOLDER);
        library(&old, "o", true, &[], &[], &[]);
        rusqlite::Connection::open(db_file(&old.to_string_lossy())).unwrap().execute("UPDATE Information SET schemaVersionMajor = 1", []).unwrap();
        assert!(read_library(&old.to_string_lossy()).err().unwrap().contains("Engine Prime 1"));
        let ordered = chain(vec![(5, 0, 'c'), (3, 9, 'a'), (9, 5, 'b'), (7, 7, 'x')]);
        assert_eq!(ordered, ['a', 'b', 'c', 'x']);
    }
}
