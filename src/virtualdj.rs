//! VirtualDJ: its lists as song lists, "already has it", and its beat grids, keys and cue points
//! for songs that go on a stick. Only read, never written (VirtualDJ asks other apps not to write
//! its files), from
//! - database.xml: the songs in VirtualDJ's home folder, and the songs on a drive in the drive's
//!   own (X:\VirtualDJ\database.xml). A tempo is kept as the seconds a beat lasts (0.46875 = 128
//!   BPM), cue points and the grid as POIs in seconds.
//! - its lists: MyLists\…\*.vdjfolder (VirtualDJ 2024 and later), or Playlists\*.m3u and
//!   Folders\…\*.vdjfolder (2023 and older); and History\…\*.m3u, what was played each day.
//!
//! dubplate's playlists go back in as a .vdjfolder (playlists::Format::VirtualDJ): VirtualDJ
//! shows one put in MyLists as a list.

use crate::paths::{self, join};
use crate::rekordbox_app::{attr, is_file_path, num, usable_bpm};
use crate::traktor::{Collection, Cue, Entry, Nml, Playlist};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const FOLDER: &str = "VirtualDJ";
const DATABASE: &str = "database.xml";

/// a tempo as VirtualDJ keeps it, the seconds a beat lasts, in BPM (a value over 10 is a BPM
/// already: a tag typed in)
fn bpm_of(v: f64) -> Option<f64> {
    (v > 0.0).then(|| if v < 10.0 { 60.0 / v } else { v }).and_then(usable_bpm)
}

/// a colour as VirtualDJ writes it (ARGB as a number, negative when it's over 2^31) as RGB;
/// 0 = none
fn rgb(v: &str) -> Option<u32> {
    let v = v.trim();
    let n = match v.strip_prefix('#') {
        Some(hex) => i64::from_str_radix(hex, 16).ok()?,
        None => v.parse::<i64>().ok()?,
    };
    (n != 0).then_some(n as u32 & 0xFF_FFFF)
}

/// a song path compared as Windows and the Mac compare them: either slash, any case
fn same_file(p: &str) -> String {
    crate::traktor::plain_path(p).to_lowercase()
}

// ---------------------------------------------------------------------------- database.xml

/// one <Song> of database.xml, None for a song with no file (streamed)
fn song(s: roxmltree::Node<'_, '_>) -> Option<Entry> {
    let path = attr(s, "FilePath").to_string();
    if !is_file_path(&path) {
        return None; // netsearch://…: a song from a streaming service
    }
    let child = |name: &str| s.children().find(|c| c.has_tag_name(name));
    let (tags, scan, infos) = (child("Tags"), child("Scan"), child("Infos"));
    let tag = |a: &str| tags.map_or("", |t| attr(t, a));
    let key = crate::serato::key_name(tag("Key")).or_else(|| scan.and_then(|sc| crate::serato::key_name(attr(sc, "Key"))));
    // VirtualDJ's own tempo (its grid goes with it), else the tag
    let bpm = scan.and_then(|sc| num(sc, "Bpm")).and_then(bpm_of).or_else(|| tags.and_then(|t| num(t, "Bpm")).and_then(bpm_of));
    let color = infos.and_then(|i| rgb(attr(i, "UserColor")).or_else(|| rgb(attr(i, "Color"))));
    let mut e = Entry {
        artist: tag("Author").to_string(),
        title: tag("Title").to_string(),
        album: tag("Album").to_string(),
        path,
        size_kb: num(s, "FileSize").map_or(0, |b| (b.max(0.0) as u64).div_ceil(1024)),
        bpm,
        key,
        genre: tag("Genre").to_string(),
        comment: child("Comment").and_then(|c| c.text()).unwrap_or("").trim().to_string(),
        rating: tags.and_then(|t| num(t, "Stars")).map_or(0, |r| r.clamp(0.0, 5.0) as u8),
        color: color.map_or(0, |c| crate::mixxx::traktor_color(i64::from(c))),
        ..Default::default()
    };
    let pois: Vec<_> = s.children().filter(|c| c.has_tag_name("Poi")).collect();
    // the grid: its POI (or, from VirtualDJ 2026, the Scan's Phase), at the tempo it gives;
    // moved back by whole bars to the first downbeat in the song
    let grid = pois.iter().find(|p| attr(**p, "Type") == "beatgrid");
    if let Some(g) = grid.and_then(|g| num(*g, "Bpm")).and_then(bpm_of) {
        e.bpm = Some(g);
    }
    let anchor = grid.and_then(|g| num(*g, "Pos")).or_else(|| scan.and_then(|sc| num(sc, "Phase")));
    if let (Some(at), Some(bpm)) = (anchor, e.bpm) {
        let bar = 4.0 * 60.0 / bpm;
        e.grid_ms = Some(at.rem_euclid(bar) * 1000.0);
    }
    // cues: Num 1-16 = hot cues A-P, none = a memory cue; saved loops (Size in beats) as memory
    // loops. Automix and remix points aren't cue points.
    for p in pois {
        let Some(pos) = num(p, "Pos").filter(|p| *p >= 0.0) else { continue };
        let (kind, len_ms, hotcue) = match attr(p, "Type") {
            "cue" => (0, 0.0, num(p, "Num").filter(|n| (1.0..=16.0).contains(n)).map(|n| n as u8 - 1)),
            "loop" => match (num(p, "Size").filter(|s| *s > 0.0), e.bpm) {
                (Some(beats), Some(bpm)) => (5, beats * 60_000.0 / bpm, None),
                _ => (0, 0.0, None),
            },
            _ => continue,
        };
        e.cues.push(Cue { name: attr(p, "Name").to_string(), kind, start_ms: pos * 1000.0, len_ms, hotcue, color: hotcue.and_then(|_| rgb(attr(p, "Color"))) });
    }
    e.cues.sort_by(|a, b| a.start_ms.total_cmp(&b.start_ms));
    Some(e)
}

/// the songs in a database.xml, by path
pub fn parse_db(text: &str) -> Result<HashMap<String, Entry>, String> {
    let doc = roxmltree::Document::parse(text).map_err(|e| format!("this isn't a VirtualDJ database dubplate can read ({e})"))?;
    let root = doc.root_element();
    if !root.has_tag_name("VirtualDJ_Database") {
        return Err("this isn't a VirtualDJ database".into());
    }
    Ok(root.children().filter(|c| c.has_tag_name("Song")).filter_map(song).map(|e| (e.path.clone(), e)).collect())
}

// ---------------------------------------------------------------------------- lists

/// is this a VirtualDJ list (.vdjfolder)?
pub fn is_vdjfolder(data: &[u8]) -> bool {
    crate::lists::decode(&data[..data.len().min(1024)]).contains("<VirtualFolder")
}

/// a .vdjfolder's songs, in its order (path, artist, title); None for a filter folder, whose
/// songs come from a rule
fn folder_songs(text: &str) -> Option<Vec<(String, String, String)>> {
    let doc = roxmltree::Document::parse(text).ok()?;
    let root = doc.root_element();
    if !root.has_tag_name("VirtualFolder") {
        return None;
    }
    let mut songs: Vec<(f64, String, String, String)> = root
        .children()
        .filter(|c| c.has_tag_name("song"))
        .filter(|s| is_file_path(attr(*s, "path")))
        .map(|s| (num(s, "idx").unwrap_or(f64::MAX), attr(s, "path").to_string(), attr(s, "artist").to_string(), attr(s, "title").to_string()))
        .collect();
    songs.sort_by(|a, b| a.0.total_cmp(&b.0)); // an ordered list numbers its songs (idx)
    Some(songs.into_iter().map(|(_, p, a, t)| (p, a, t)).collect())
}

/// the song paths in one of VirtualDJ's .m3u playlists (each after a #EXTVDJ line)
fn m3u_paths(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(crate::lists::file_uri_to_path).filter(|p| is_file_path(p)).collect()
}

/// a .vdjfolder file on its own (dropped as a song list): its songs as a one-list library
pub fn folder_nml(name: &str, text: &str) -> Result<Nml, String> {
    let songs = folder_songs(text).ok_or("That VirtualDJ list is a filter folder: it has a rule, not songs.")?;
    let mut nml = Nml::default();
    let keys = songs.iter().map(|(p, ..)| p.clone()).collect();
    for (path, artist, title) in songs {
        nml.entries.entry(path.clone()).or_insert(Entry { path, artist, title, ..Default::default() });
    }
    nml.playlists.push(Playlist { name: name.to_string(), keys });
    Ok(nml)
}

/// the lists in a VirtualDJ folder's `sub` folder (and its folders, "Folder / List"), their songs
/// named by the library's keys where it has them
fn lists_in(dir: &str, sub: &str, top: &str, keys: &HashMap<String, String>, out: &mut Vec<Playlist>) {
    fn walk(dir: &std::path::Path, name: &str, depth: u8, keys: &HashMap<String, String>, out: &mut Vec<Playlist>) {
        let mut items: Vec<std::fs::DirEntry> = std::fs::read_dir(dir).into_iter().flatten().flatten().collect();
        items.sort_by_key(|d| d.file_name().to_string_lossy().to_lowercase());
        for d in items {
            let file = d.file_name().to_string_lossy().into_owned();
            let (stem, ext) = paths::splitext(&file);
            let here = if name.is_empty() { stem.to_string() } else { format!("{name} / {stem}") };
            let path = d.path();
            if path.is_dir() {
                if depth < 32 {
                    let here = if name.is_empty() { file.clone() } else { format!("{name} / {file}") };
                    walk(&path, &here, depth + 1, keys, out);
                }
                continue;
            }
            let Ok(data) = std::fs::read(&path) else { continue };
            let text = crate::lists::decode(&data);
            let songs = match ext.to_ascii_lowercase().as_str() {
                ".vdjfolder" => match folder_songs(&text) {
                    Some(s) => s.into_iter().map(|(p, ..)| p).collect(),
                    None => continue,
                },
                ".m3u" | ".m3u8" => m3u_paths(&text),
                _ => continue,
            };
            let keys = songs.into_iter().map(|p| keys.get(&same_file(&p)).cloned().unwrap_or(p)).collect();
            out.push(Playlist { name: here, keys });
        }
    }
    walk(std::path::Path::new(&paths::longp(&join(dir, sub))), top, 0, keys, out);
}

/// read a VirtualDJ folder (its home folder, or a drive's): database.xml and the lists in it
pub fn load(dir: &str) -> Result<Nml, String> {
    let file = join(dir, DATABASE);
    let data = std::fs::read(paths::longp(&file)).map_err(|e| format!("can't read the VirtualDJ database {file} ({e})"))?;
    let entries = parse_db(&crate::lists::decode(&data)).map_err(|e| format!("{file}: {e}"))?;
    let keys: HashMap<String, String> = entries.keys().map(|k| (same_file(k), k.clone())).collect();
    let mut playlists = Vec::new();
    // VirtualDJ 2024 made its playlists and folders into lists, and left the old ones where they were
    if paths::isdir(&join(dir, "MyLists")) {
        lists_in(dir, "MyLists", "", &keys, &mut playlists);
    } else {
        lists_in(dir, "Playlists", "", &keys, &mut playlists);
        lists_in(dir, "Folders", "", &keys, &mut playlists);
    }
    lists_in(dir, "History", "History", &keys, &mut playlists);
    Ok(Nml { entries, playlists })
}

/// several VirtualDJ folders (the home folder's and the drives') as one library: lists of the
/// same name are one list
fn load_all(dirs: &[String]) -> Result<Nml, String> {
    let mut all = Nml::default();
    for d in dirs {
        let n = load(d)?;
        all.entries.extend(n.entries);
        for p in n.playlists {
            match all.playlists.iter_mut().find(|q| q.name == p.name) {
                Some(q) => q.keys.extend(p.keys),
                None => all.playlists.push(p),
            }
        }
    }
    Ok(all)
}

// ---------------------------------------------------------------------------- where, and caching

/// VirtualDJ's home folder on this computer, where it usually is (Windows: AppData from 2021,
/// Documents before; the Mac: Library/Application Support or Documents)
pub fn find_home() -> Option<String> {
    let mut places = Vec::new();
    if paths::WINDOWS {
        for v in ["LOCALAPPDATA", "APPDATA"] {
            if let Ok(d) = std::env::var(v) {
                places.push(join(&d, FOLDER));
            }
        }
        places.push(join(&paths::home(), "OneDrive\\Documents\\VirtualDJ"));
    } else if cfg!(target_os = "macos") {
        places.push(join(&paths::home(), "Library/Application Support/VirtualDJ"));
    }
    places.push(join(&join(&paths::home(), "Documents"), FOLDER));
    places.into_iter().find(|d| paths::isfile(&join(d, DATABASE)))
}

/// a VirtualDJ folder given in Settings: the folder, its database.xml, or the drive it's at the
/// top of -> the folder
fn folder_of(f: &str) -> Option<String> {
    let f = f.trim_end_matches(['/', '\\']);
    if paths::basename(f).eq_ignore_ascii_case(DATABASE) {
        return paths::isfile(f).then(|| paths::dirname(f).to_string());
    }
    let f = if f.len() == 2 && f.ends_with(':') { format!("{f}\\") } else { f.to_string() };
    [f.clone(), join(&f, FOLDER)].into_iter().find(|d| paths::isfile(&join(d, DATABASE)))
}

/// a look for VirtualDJ folders: when, with which setting, what was found
type Found = (std::time::Instant, Option<String>, Vec<String>);

/// the last look for VirtualDJ folders: drives come and go, but looking at every one each time is slow
static FOUND: Mutex<Option<Found>> = Mutex::new(None);

/// Settings: "virtualdj_folder" is VirtualDJ's home folder (or its database.xml), "off" to not use
/// VirtualDJ; not set = its usual place. The drives' own VirtualDJ folders come too, either way.
pub fn library_dirs() -> Result<Vec<String>, String> {
    let set = crate::discover::setting_str("virtualdj_folder");
    let home = match set.as_deref() {
        Some("off") => return Ok(Vec::new()),
        Some(f) => Some(folder_of(f).ok_or_else(|| format!("there's no VirtualDJ database in {f} (Settings → DJ apps)"))?),
        None => None,
    };
    let mut g = FOUND.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let found = match g.as_ref().filter(|(t, s, _)| t.elapsed().as_secs() < 30 && *s == set) {
        Some((_, _, d)) => d.clone(),
        None => {
            let mut d: Vec<String> = home.or_else(find_home).into_iter().collect();
            for drive in paths::drives().iter().map(|d| join(d, FOLDER)) {
                if paths::isfile(&join(&drive, DATABASE)) && !d.iter().any(|h| same_file(h) == same_file(&drive)) {
                    d.push(drive);
                }
            }
            *g = Some((std::time::Instant::now(), set, d.clone()));
            d
        }
    };
    Ok(found)
}

/// for Settings: the folder given has a VirtualDJ database -> what's saved
pub fn check_setting(f: &str) -> Result<String, String> {
    let f = paths::abspath(&paths::expanduser(f));
    folder_of(&f).ok_or_else(|| {
        format!("There's no VirtualDJ database (database.xml) in {f}: choose VirtualDJ's home folder, the one with its database.xml (usually AppData\\Local\\VirtualDJ or Documents\\VirtualDJ on Windows, Library/Application Support/VirtualDJ or Documents/VirtualDJ on a Mac).")
    })
}

/// the files read: each database.xml and every list
type Stamp = Vec<(String, Option<std::time::SystemTime>, u64)>;

fn stamp(dirs: &[String]) -> Stamp {
    fn add(p: &std::path::Path, depth: u8, st: &mut Stamp) {
        let Ok(md) = std::fs::metadata(p) else { return };
        if md.is_dir() {
            if depth < 32 {
                for d in std::fs::read_dir(p).into_iter().flatten().flatten() {
                    add(&d.path(), depth + 1, st);
                }
            }
        } else {
            st.push((p.to_string_lossy().into_owned(), md.modified().ok(), md.len()));
        }
    }
    let mut st = Stamp::new();
    for d in dirs {
        for sub in [DATABASE, "MyLists", "Playlists", "Folders", "History"] {
            add(std::path::Path::new(&paths::longp(&join(d, sub))), 0, &mut st);
        }
    }
    st.sort();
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

/// the VirtualDJ library (Settings → DJ apps), for finding songs by file
pub fn collection() -> Result<Option<Arc<Collection>>, String> {
    Ok(loaded()?.map(|(_, c)| c))
}

/// the VirtualDJ library with its lists, as a song-list source
pub fn playlists() -> Result<Option<Arc<Nml>>, String> {
    Ok(loaded()?.map(|(n, _)| n))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DB: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<VirtualDJ_Database Version="2026">
 <Song FilePath="C:\Users\dj\Music\Anoraak\01 Nightdrive.flac" FileSize="37197824">
  <Tags Author="Anoraak" Title="Nightdrive with You" Genre="Synthwave" Album="Nightdrive" Year="2010" Bpm="0.508475" Key="8A" Stars="4" Flag="1" />
  <Infos SongLength="301.2" FirstSeen="1700000000" PlayCount="3" Bitrate="900" UserColor="4294944000" />
  <Comment>peak · Hype 7</Comment>
  <Scan Version="801" Bpm="0.500000" AltBpm="1.000000" Volume="1.02" Key="Am" Flag="32768" />
  <Poi Pos="4.200000" Type="beatgrid" />
  <Poi Name="Drop" Pos="61.234000" Num="5" Color="-65536" Type="cue" />
  <Poi Pos="1.000000" Num="1" Type="cue" />
  <Poi Name="Outro" Pos="200.000000" Type="cue" />
  <Poi Pos="30.000000" Size="8" Type="loop" />
  <Poi Pos="0.500000" Type="automix" Point="realStart" />
 </Song>
 <Song FilePath="/Users/dj/Music/mü.mp3" FileSize="5000000">
  <Tags Author="M" Title="Mac" Key="F#" />
  <Scan Version="901" Bpm="0.468750" Phase="0.25" Key="C" />
 </Song>
 <Song FilePath="netsearch://dz123456" FileSize="0"><Tags Author="X" Title="Streamed" /></Song>
</VirtualDJ_Database>"#;

    #[test]
    fn reads_database_xml() {
        let songs = parse_db(DB).unwrap();
        assert_eq!(songs.len(), 2, "the streamed song is left out");
        let e = &songs[r"C:\Users\dj\Music\Anoraak\01 Nightdrive.flac"];
        assert_eq!((e.artist.as_str(), e.album.as_str(), e.genre.as_str()), ("Anoraak", "Nightdrive", "Synthwave"));
        // Scan's 0.5 s a beat wins over the tag's; the tag's key (Camelot) over the scan's
        assert_eq!((e.bpm, e.key.as_deref(), e.size_kb, e.rating), (Some(120.0), Some("Am"), 36326, 4));
        assert_eq!((e.hype(), e.color), (Some(7), 2));
        // the grid at 4.2 s, moved back by whole bars (2 s at 120): the downbeat at 200 ms
        assert_eq!(e.grid_ms.map(f64::round), Some(200.0));
        let cues: Vec<_> = e.cues.iter().map(|c| (c.kind, c.start_ms.round(), c.len_ms.round(), c.hotcue, c.color)).collect();
        assert_eq!(
            cues,
            [(0, 1000.0, 0.0, Some(0), None), (5, 30000.0, 4000.0, None, None), (0, 61234.0, 0.0, Some(4), Some(0xff0000)), (0, 200000.0, 0.0, None, None)]
        );
        let stick: Vec<_> = crate::traktor::cues(e).iter().map(|c| (c.kind, c.time_ms)).collect();
        assert_eq!(stick, [(1, 1000), (0, 30000), (6, 61234), (0, 200000)]);
        // VirtualDJ 2026's fluid grid: Phase in the Scan, 128 BPM
        let m = &songs["/Users/dj/Music/mü.mp3"];
        assert_eq!((m.bpm, m.grid_ms, m.key.as_deref()), (Some(128.0), Some(250.0), Some("F#")));
        assert!(parse_db("<NML/>").is_err());
    }

    #[test]
    fn reads_lists_and_finds_the_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("VirtualDJ");
        std::fs::create_dir_all(home.join("MyLists/Gigs")).unwrap();
        std::fs::create_dir_all(home.join("History/2026/12")).unwrap();
        std::fs::create_dir_all(home.join("Playlists")).unwrap();
        std::fs::write(home.join(DATABASE), DB).unwrap();
        std::fs::write(
            home.join("MyLists/Gigs/Friday.vdjfolder"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<VirtualFolder noDuplicates="no" ordered="yes">
 <song path="/Users/dj/Music/mü.mp3" size="5000000" artist="M" title="Mac" idx="1" />
 <song path="c:/users/dj/music/anoraak/01 nightdrive.flac" idx="0" />
 <song path="netsearch://dz1" idx="2" />
 <song path="D:\Elsewhere\new.mp3" idx="3" />
</VirtualFolder>"#,
        )
        .unwrap();
        std::fs::write(home.join("MyLists/Techno.vdjfolder"), r#"<FilterFolder filter="genre is techno" />"#).unwrap();
        std::fs::write(home.join("Playlists/Old.m3u"), "#EXTVDJ:<artist>M</artist>\n/Users/dj/Music/mü.mp3\n").unwrap();
        std::fs::write(
            home.join("History/2026/12/2026-12-01.m3u"),
            "#EXTVDJ:<time>22:01</time><artist>Anoraak</artist>\nC:\\Users\\dj\\Music\\Anoraak\\01 Nightdrive.flac\n",
        )
        .unwrap();
        let nml = load(&home.to_string_lossy()).unwrap();
        // MyLists only (2024's lists; the old Playlists folder is what they were made from), then the history
        let lists: Vec<_> = nml.playlists.iter().map(|p| (p.name.as_str(), p.keys.len())).collect();
        assert_eq!(lists, [("Gigs / Friday", 3), ("History / 2026 / 12 / 2026-12-01", 1)]);
        // in the list's order; the library's own path for a song it has (whatever the case)
        assert_eq!(nml.playlists[0].keys[..2], [r"C:\Users\dj\Music\Anoraak\01 Nightdrive.flac", "/Users/dj/Music/mü.mp3"]);
        let rows = crate::traktor::playlist_rows(&nml, Some("Gigs / Friday")).unwrap();
        let labels: Vec<_> = rows.iter().map(|r| r.label.clone().unwrap()).collect();
        assert_eq!(labels, ["Anoraak - Nightdrive with You", "M - Mac", "new.mp3"]);
        // before 2024: Playlists (and Folders) are the lists
        std::fs::remove_dir_all(home.join("MyLists")).unwrap();
        assert_eq!(load(&home.to_string_lossy()).unwrap().playlists[0].name, "Old");
        // Settings: the folder, its database.xml, or what it's in
        let h = home.to_string_lossy().into_owned();
        assert_eq!(folder_of(&h).as_deref(), Some(h.as_str()));
        assert_eq!(folder_of(&join(&h, DATABASE)).as_deref(), Some(h.as_str()));
        assert_eq!(folder_of(&tmp.path().to_string_lossy()).as_deref(), Some(h.as_str()));
        assert!(folder_of(&join(&h, "History")).is_none() && check_setting(&join(&h, "History")).is_err());
    }

    #[test]
    fn reads_a_dropped_list_and_what_dubplate_writes() {
        let songs = [
            crate::traktor::Song { path: "D:\\Music\\Sets\\a & b.mp3".into(), artist: "A".into(), title: "B".into(), size: 2048, ..Default::default() },
            crate::traktor::Song { path: "D:\\Music\\c.mp3".into(), ..Default::default() },
        ];
        let text = crate::playlists::vdjfolder(&songs);
        assert!(is_vdjfolder(text.as_bytes()) && !is_vdjfolder(b"<NML VERSION=\"19\">"));
        let nml = folder_nml("Fri", &text).unwrap();
        let rows = crate::traktor::playlist_rows(&nml, None).unwrap();
        let got: Vec<_> = rows.iter().map(|r| (r.path.as_str(), r.label.clone().unwrap())).collect();
        assert_eq!(got, [("D:\\Music\\Sets\\a & b.mp3", "A - B".to_string()), ("D:\\Music\\c.mp3", "c.mp3".to_string())]);
        assert!(folder_nml("x", "<FilterFolder/>").is_err());
        assert_eq!((rgb("-16711936"), rgb("4294901760"), rgb("#00ff00"), rgb("0"), rgb("")), (Some(0x00ff00), Some(0xff0000), Some(0x00ff00), None, None));
        assert_eq!((bpm_of(0.46875), bpm_of(128.0), bpm_of(0.0), bpm_of(0.01)), (Some(128.0), Some(128.0), None, None));
    }
}
