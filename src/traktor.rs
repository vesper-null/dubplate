//! Traktor: reading .nml files (a whole collection, or a playlist exported from Traktor).
//!
//! Used two ways: a Traktor playlist as the song list, and the collection's beat grid, BPM,
//! key and cue points for songs that go on a rekordbox stick.

use crate::library::Request;
use crate::paths::{basename, normcase};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// a cue point as Traktor stores it (CUE_V2)
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub name: String,
    /// 0 cue, 1 fade-in, 2 fade-out, 3 load, 4 grid, 5 loop
    pub kind: u8,
    pub start_ms: f64,
    pub len_ms: f64,
    /// hot cue 0-7 (Traktor's 1-8), or None
    pub hotcue: Option<u8>,
    /// its colour as RGB (0xRRGGBB): Mixxx's hot cues have one, Traktor's don't
    pub color: Option<u32>,
}

/// a file as Traktor names it: LOCATION's VOLUME ("C:", "Macintosh HD"), DIR ("/:Music/:Burial/:"),
/// FILE and VOLUMEID. A playlist refers to it by VOLUME + DIR + FILE.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loc {
    pub volume: String,
    pub dir: String,
    pub file: String,
    pub volume_id: String,
}

impl Loc {
    /// the key a Traktor playlist uses for the file
    pub fn key(&self) -> String {
        format!("{}{}{}", self.volume, self.dir, self.file)
    }
}

/// one song in a Traktor collection
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    pub artist: String,
    pub title: String,
    pub album: String,
    /// where Traktor has the file, as a normal path ("C:/Users/me/Music/x.mp3", "/Users/me/x.mp3")
    pub path: String,
    /// and exactly as Traktor wrote it, for a playlist to name the same file
    pub loc: Loc,
    /// file size in KB as Traktor recorded it (0 = unknown)
    pub size_kb: u64,
    pub bpm: Option<f64>,
    /// "Am", "F#", … (rekordbox's names)
    pub key: Option<String>,
    /// the beat grid's anchor (a downbeat), in ms
    pub grid_ms: Option<f64>,
    pub cues: Vec<Cue>,
    /// what the DJ app knows beyond the file's tags (puppi3's track analyzer writes its colours,
    /// genres and "Hype NN" into Traktor's)
    pub genre: String,
    pub comment: String,
    /// stars, 0-5
    pub rating: u8,
    /// Traktor's track colour, 1-7 = Red, Orange, Yellow, Green, Blue, Violet, Magenta (0 none);
    /// Mixxx's are turned into the nearest of these
    pub color: u8,
    /// how often the DJ app played it, and the last day it did ("2026-12-03", "" unknown)
    pub plays: u32,
    pub last_played: String,
}

/// a day as "2026-12-03", from Traktor's "2026/12/3" or Mixxx's "2026-12-03 21:15:02" ("" when
/// it isn't one)
pub fn day(s: &str) -> String {
    let mut p = s.trim().split(['/', '-', ' ', 'T']);
    let (Some(y), Some(m), Some(d)) = (p.next(), p.next(), p.next()) else { return String::new() };
    match (y.parse::<u16>(), m.parse::<u8>(), d.parse::<u8>()) {
        (Ok(y), Ok(m), Ok(d)) if (1970..=9999).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d) => format!("{y:04}-{m:02}-{d:02}"),
        _ => String::new(),
    }
}

impl Entry {
    /// the "Hype NN" puppi3's track analyzer writes into the comment (1-10)
    pub fn hype(&self) -> Option<u8> {
        hype_in(&self.comment)
    }
}

/// "… · Hype 7" → 7
pub fn hype_in(text: &str) -> Option<u8> {
    let lower = text.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(i) = rest.find("hype") {
        let before_ok = i == 0 || !rest.as_bytes()[i - 1].is_ascii_alphanumeric();
        let after = rest[i + 4..].trim_start_matches([' ', ':', '=']);
        let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
        if before_ok && !digits.is_empty() && after[digits.len()..].chars().next().is_none_or(|c| !c.is_ascii_alphanumeric()) {
            if let Ok(n) = digits.parse::<u8>() {
                if (1..=10).contains(&n) {
                    return Some(n);
                }
            }
        }
        rest = &rest[i + 4..];
    }
    None
}

/// Traktor's colour (1-7) as rekordbox's (1 Pink, 2 Red, 3 Orange, 4 Yellow, 5 Green, 6 Aqua,
/// 7 Blue, 8 Purple; 0 none)
pub fn rekordbox_color(traktor: u8) -> u8 {
    match traktor {
        1 => 2,
        2 => 3,
        3 => 4,
        4 => 5,
        5 => 7,
        6 => 8,
        7 => 1,
        _ => 0,
    }
}

/// a playlist (folders give it a path: "Gigs / Friday")
#[derive(Clone, Debug)]
pub struct Playlist {
    pub name: String,
    /// the collection keys of its songs, in order
    pub keys: Vec<String>,
}

#[derive(Default)]
pub struct Nml {
    /// by Traktor's own key (volume + path, as playlists refer to songs)
    pub entries: HashMap<String, Entry>,
    pub playlists: Vec<Playlist>,
}

const KEYS: [&str; 24] = [
    "C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B", "Cm", "Dbm", "Dm", "Ebm", "Em", "Fm", "F#m", "Gm",
    "Abm", "Am", "Bbm", "Bm",
];

/// Traktor's "C:/:Users/:me/:x.mp3" (or volume "Macintosh HD" + "/:Users/:me/:x.mp3") as a path
fn traktor_path(volume: &str, dir_and_file: &str) -> String {
    let rest = dir_and_file.replace("/:", "/");
    let b = volume.as_bytes();
    if b.len() == 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        format!("{volume}{rest}") // Windows drive
    } else {
        rest // macOS: the volume name isn't part of the path (the startup disk is "/")
    }
}

/// a playlist's PRIMARYKEY ("C:/:Users/:me/:x.mp3", "Macintosh HD/:Users/:me/:x.mp3") as a path
fn key_path(key: &str) -> String {
    match key.find("/:") {
        Some(i) => traktor_path(&key[..i], &key[i..]),
        None => key.to_string(),
    }
}

fn attr<'a>(n: roxmltree::Node<'a, '_>, a: &str) -> &'a str {
    n.attribute(a).unwrap_or("")
}

fn num(n: roxmltree::Node<'_, '_>, a: &str) -> Option<f64> {
    n.attribute(a).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite())
}

fn child<'a, 'i>(n: roxmltree::Node<'a, 'i>, name: &str) -> Option<roxmltree::Node<'a, 'i>> {
    n.children().find(|c| c.has_tag_name(name))
}

/// read an .nml file
pub fn parse(text: &str) -> Result<Nml, String> {
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(text, opts)
        .map_err(|e| format!("this isn't a Traktor file dubplate can read ({e})"))?;
    let root = doc.root_element();
    if !root.has_tag_name("NML") {
        return Err("this isn't a Traktor .nml file".into());
    }
    let mut nml = Nml::default();
    if let Some(coll) = child(root, "COLLECTION") {
        for e in coll.children().filter(|c| c.has_tag_name("ENTRY")) {
            let Some(loc) = child(e, "LOCATION") else { continue };
            let (vol, dir, file) = (attr(loc, "VOLUME"), attr(loc, "DIR"), attr(loc, "FILE"));
            if file.is_empty() {
                continue;
            }
            let loc = Loc { volume: vol.into(), dir: dir.into(), file: file.into(), volume_id: attr(loc, "VOLUMEID").into() };
            let key = loc.key();
            let mut en = Entry {
                artist: attr(e, "ARTIST").trim().to_string(),
                title: attr(e, "TITLE").trim().to_string(),
                path: traktor_path(vol, &format!("{dir}{file}")),
                loc,
                ..Default::default()
            };
            if let Some(a) = child(e, "ALBUM") {
                en.album = attr(a, "TITLE").trim().to_string();
            }
            if let Some(i) = child(e, "INFO") {
                en.size_kb = num(i, "FILESIZE").map_or(0, |v| v.max(0.0) as u64);
                en.genre = attr(i, "GENRE").trim().to_string();
                en.comment = attr(i, "COMMENT").trim().to_string();
                // RANKING 0-255 (51 a star), as rekordbox's own XML
                en.rating = num(i, "RANKING").map_or(0, |r| ((r.clamp(0.0, 255.0) as u32 + 25) / 51).min(5) as u8);
                en.color = num(i, "COLOR").filter(|c| (1.0..=7.0).contains(c)).map_or(0, |c| c as u8);
                en.plays = num(i, "PLAYCOUNT").map_or(0, |n| n.clamp(0.0, 1e6) as u32);
                en.last_played = day(attr(i, "LAST_PLAYED"));
            }
            en.bpm = child(e, "TEMPO").and_then(|t| num(t, "BPM")).filter(|b| *b > 20.0 && *b < 400.0);
            en.key = child(e, "MUSICAL_KEY")
                .and_then(|k| num(k, "VALUE"))
                .and_then(|v| KEYS.get(v as usize).filter(|_| v >= 0.0 && v.fract() == 0.0))
                .map(|k| (*k).to_string());
            for c in e.children().filter(|c| c.has_tag_name("CUE_V2")) {
                let Some(start) = num(c, "START") else { continue };
                let kind = num(c, "TYPE").unwrap_or(0.0) as u8;
                let hot = num(c, "HOTCUE").filter(|h| (0.0..8.0).contains(h)).map(|h| h as u8);
                if kind == 4 && en.grid_ms.is_none() {
                    // the first grid marker anchors the beat grid
                    en.grid_ms = Some(start);
                }
                en.cues.push(Cue {
                    name: attr(c, "NAME").trim().to_string(),
                    kind,
                    start_ms: start,
                    len_ms: num(c, "LEN").unwrap_or(0.0).max(0.0),
                    hotcue: hot,
                    color: None,
                });
            }
            nml.entries.insert(key, en);
        }
    }
    if let Some(pls) = child(root, "PLAYLISTS") {
        for top in pls.children().filter(|c| c.has_tag_name("NODE")) {
            walk(top, "", &mut nml.playlists);
        }
    }
    Ok(nml)
}

fn walk(node: roxmltree::Node<'_, '_>, parent: &str, out: &mut Vec<Playlist>) {
    let name = attr(node, "NAME");
    // the invisible top folder is "$ROOT"
    let here = if name == "$ROOT" || name.is_empty() {
        parent.to_string()
    } else if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent} / {name}")
    };
    match attr(node, "TYPE") {
        "PLAYLIST" => {
            if let Some(pl) = child(node, "PLAYLIST") {
                let keys = pl
                    .children()
                    .filter(|c| c.has_tag_name("ENTRY"))
                    .filter_map(|e| child(e, "PRIMARYKEY"))
                    .map(|k| attr(k, "KEY").to_string())
                    .filter(|k| !k.is_empty())
                    .collect();
                out.push(Playlist { name: here, keys });
            }
        }
        "FOLDER" => {
            if let Some(sub) = child(node, "SUBNODES") {
                for n in sub.children().filter(|c| c.has_tag_name("NODE")) {
                    walk(n, &here, out);
                }
            }
        }
        _ => {} // smart lists have no fixed songs
    }
}

/// the playlists worth offering: those with songs, Traktor's own empty ones left out
pub fn playlists_with_songs(nml: &Nml) -> Vec<(String, usize)> {
    nml.playlists.iter().filter(|p| !p.keys.is_empty() && !traktor_own_list(&p.name)).map(|p| (p.name.clone(), p.keys.len())).collect()
}

/// one playlist as a song list. `which` names it; it may be left out when there's only one.
pub fn playlist_rows(nml: &Nml, which: Option<&str>) -> Result<Vec<Request>, String> {
    let pls: Vec<&Playlist> = nml.playlists.iter().filter(|p| !p.keys.is_empty() && !traktor_own_list(&p.name)).collect();
    let pl = match which.filter(|w| !w.is_empty()) {
        Some(w) => pls.iter().find(|p| p.name == w).ok_or_else(|| format!("There's no playlist “{w}” in that file."))?,
        None => match pls.as_slice() {
            [] => return Err(NO_LISTS.into()),
            [one] => one,
            _ => return Err(CHOOSE.into()),
        },
    };
    Ok(pl
        .keys
        .iter()
        .enumerate()
        .map(|(n, k)| {
            let e = nml.entries.get(k);
            let path = e.map_or_else(|| key_path(k), |e| e.path.clone());
            let (artist, title, album) = e.map_or_else(Default::default, |e| (e.artist.clone(), e.title.clone(), e.album.clone()));
            let label = if !artist.is_empty() && !title.is_empty() {
                format!("{artist} - {title}")
            } else if !title.is_empty() {
                title.clone()
            } else {
                basename(&path.replace('\\', "/")).to_string()
            };
            Request { row: Value::from(n + 1), label: Some(label), artist, title, album, path, ..Default::default() }
        })
        .collect())
}

/// what playlist_rows says when the file has several playlists and none was chosen
pub const CHOOSE: &str = "choose a playlist";

/// what playlist_rows says when the file has no playlists with songs
pub const NO_LISTS: &str = "That file has no playlists with songs in them.";

/// a collection, looked up by file: the same file name and (where Traktor knows it) size
#[derive(Default)]
pub struct Collection {
    by_name: HashMap<String, Vec<Slot>>,
    /// (artist, title), normalised: to tell whether Traktor has a song at all, in any file
    by_song: HashSet<(String, String)>,
    /// for a library that keeps cue points and beat grids in the song files' own tags (Serato's):
    /// adds what an entry's file says (and its size) the first time the entry is found, so a big
    /// library isn't read file by file
    from_file: Option<fn(&mut Entry)>,
    /// the keys of what Traktor lists as its own recordings and loops
    recorded: HashSet<String>,
}

/// Traktor's own lists of the mixes and loops it recorded: not playlists of songs
fn traktor_own_list(name: &str) -> bool {
    matches!(name, "_RECORDINGS" | "_LOOPS")
}

/// an entry, and (with from_file) the same with what its file adds, once it's been found
struct Slot {
    entry: Entry,
    filled: std::sync::OnceLock<Entry>,
}

impl Collection {
    pub fn new(nml: Nml) -> Collection {
        let mut by_name: HashMap<String, Vec<Slot>> = HashMap::new();
        let mut by_song = HashSet::new();
        let recorded = nml.playlists.iter().filter(|p| traktor_own_list(&p.name)).flat_map(|p| p.keys.iter().cloned()).collect();
        for e in nml.entries.into_values() {
            if let Some(k) = song_key(&e.artist, &e.title) {
                by_song.insert(k);
            }
            let name = normcase(basename(&e.path.replace('\\', "/")));
            by_name.entry(name).or_default().push(Slot { entry: e, filled: std::sync::OnceLock::new() });
        }
        Collection { by_name, by_song, from_file: None, recorded }
    }

    /// a collection whose entries get the rest from their files when found (see from_file)
    pub fn with_files(nml: Nml, from_file: fn(&mut Entry)) -> Collection {
        Collection { from_file: Some(from_file), ..Collection::new(nml) }
    }

    pub fn load(path: &str) -> Result<Collection, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("can't read the Traktor collection {path} ({e})"))?;
        Ok(Collection::new(parse(&crate::lists::decode(&bytes))?))
    }

    pub fn len(&self) -> usize {
        self.by_name.values().map(Vec::len).sum()
    }

    /// is this file a mix or loop Traktor recorded (its Recordings and Loops lists)?
    pub fn recorded(&self, path: &str, size: u64) -> bool {
        !self.recorded.is_empty() && self.find_listed(path, size).is_some_and(|e| self.recorded.contains(&e.loc.key()))
    }

    /// the entry for this file: same name, and the same size where Traktor recorded one.
    /// Paths aren't compared: Traktor may see the library as C:\… or \\server\… while dubplate
    /// sees /home/…
    pub fn find(&self, path: &str, size: u64) -> Option<&Entry> {
        self.lookup(path, size, true)
    }

    /// the same from what the collection itself lists, never reading the song's file (from_file):
    /// for going over a whole library, when its cue points and grid aren't needed
    pub fn find_listed(&self, path: &str, size: u64) -> Option<&Entry> {
        self.lookup(path, size, false)
    }

    fn lookup(&self, path: &str, size: u64, read: bool) -> Option<&Entry> {
        let cands = self.by_name.get(&normcase(basename(&path.replace('\\', "/"))))?;
        let kb = size.div_ceil(1024);
        let same_size = |e: &Entry| e.size_kb != 0 && (e.size_kb as i64 - kb as i64).abs() <= 1;
        let sized: Vec<&Slot> = cands.iter().filter(|s| same_size(&s.entry)).collect();
        let slot = match sized.as_slice() {
            [one] => *one,
            [] if cands.len() == 1 && cands[0].entry.size_kb == 0 => &cands[0],
            _ => return None, // not there, or ambiguous: better no Traktor data than another song's
        };
        let Some(fill) = self.from_file.filter(|_| read) else { return Some(slot.filled.get().unwrap_or(&slot.entry)) };
        let e = slot.filled.get_or_init(|| {
            let mut e = slot.entry.clone();
            fill(&mut e);
            e
        });
        // its file, now that it's been read, is another size: another song of the same name
        (e.size_kb == 0 || size == 0 || same_size(e)).then_some(e)
    }
}

impl Collection {
    /// whether Traktor already has this song: the same file, or a song with the same artist and
    /// title (another copy or format of it)
    pub fn has(&self, path: &str, size: u64, artist: &str, title: &str) -> bool {
        self.find_listed(path, size).is_some() || song_key(artist, title).is_some_and(|k| self.by_song.contains(&k))
    }
}

fn song_key(artist: &str, title: &str) -> Option<(String, String)> {
    let (a, t) = (crate::text::norm(artist), crate::text::norm(title));
    (!a.is_empty() && !t.is_empty()).then_some((a, t))
}

/// where Traktor keeps its collection on this computer, newest version first
/// (Documents/Native Instruments/Traktor 3.x/collection.nml)
pub fn find_collections() -> Vec<String> {
    let docs = crate::paths::join(&crate::paths::home(), "Documents");
    let ni = crate::paths::join(&docs, "Native Instruments");
    let mut found: Vec<(std::time::SystemTime, String)> = std::fs::read_dir(&ni)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|d| d.file_name().to_string_lossy().starts_with("Traktor"))
        .map(|d| d.path().join("collection.nml"))
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p.to_string_lossy().into_owned())))
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found.into_iter().map(|(_, p)| p).collect()
}

/// Settings: "traktor_folder" is the Traktor folder holding collection.nml (or the .nml itself),
/// "off" to not use Traktor; not set = Traktor's usual place on this computer, if it's there
pub fn collection_file() -> Result<Option<String>, String> {
    match crate::discover::setting_str("traktor_folder").as_deref() {
        Some("off") => Ok(None),
        Some(f) => {
            let file = if f.to_lowercase().ends_with(".nml") { f.to_string() } else { crate::paths::join(f, "collection.nml") };
            if crate::paths::isfile(&file) {
                Ok(Some(file))
            } else {
                Err(format!("there's no collection.nml in {f} (Settings → DJ apps)"))
            }
        }
        // (a home without Traktor: the collection a guest sent)
        None => Ok(find_collections().into_iter().next().or_else(crate::home::guest_collection)),
    }
}

type Stamp = (String, Option<std::time::SystemTime>, u64);

/// the last collection read, kept until the file changes (a big one takes a moment to read)
static LOADED: Mutex<Option<(Stamp, Arc<Collection>)>> = Mutex::new(None);

/// the Traktor collection (Settings → DJ apps), if there is one
pub fn collection() -> Result<Option<Arc<Collection>>, String> {
    let Some(f) = collection_file()? else { return Ok(None) };
    let md = std::fs::metadata(&f).map_err(|e| format!("can't read the Traktor collection {f} ({e})"))?;
    let stamp: Stamp = (f.clone(), md.modified().ok(), md.len());
    let mut g = LOADED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, c)) = g.as_ref().filter(|(s, _)| *s == stamp) {
        return Ok(Some(c.clone()));
    }
    let c = Arc::new(Collection::load(&f)?);
    *g = Some((stamp, c.clone()));
    Ok(Some(c))
}

// ---------------------------------------------------------------------------- writing

/// a song for a playlist file
#[derive(Clone, Debug, Default)]
pub struct Song {
    /// where the playlist says it is
    pub path: String,
    /// the library file it was copied from (to find it in the Traktor collection)
    pub src: String,
    pub artist: String,
    pub title: String,
    pub album: String,
    pub size: u64,
    /// where Traktor's collection has it: a Traktor playlist names that file instead of `path`
    pub loc: Option<Loc>,
}

/// text for an XML attribute: escaped, and without the control characters XML can't hold
pub fn xml_attr(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&apos;"),
            '\t' => o.push_str("&#9;"),
            '\n' => o.push_str("&#10;"),
            '\r' => o.push_str("&#13;"),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => o.push(c),
        }
    }
    o
}

/// a full path with / between folders, without Windows' \\?\ prefix
pub fn plain_path(path: &str) -> String {
    let p = path.strip_prefix(r"\\?\UNC\").map(|r| format!(r"\\{r}"));
    let p = p.as_deref().unwrap_or_else(|| path.strip_prefix(r"\\?\").unwrap_or(path));
    p.replace('\\', "/")
}

/// where Traktor would say a file is: (VOLUME, DIR, FILE). `mac_disk` is the name of the Mac's
/// startup disk, for a Mac (files under /Volumes/NAME are on the disk NAME).
pub fn location(path: &str, mac_disk: Option<&str>) -> (String, String, String) {
    let p = plain_path(path);
    let b = p.as_bytes();
    let (vol, rest) = if b.len() > 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        (p[..2].to_string(), p[2..].to_string())
    } else if let Some(disk) = mac_disk {
        match p.strip_prefix("/Volumes/").and_then(|r| r.split_once('/')) {
            Some((name, r)) => (name.to_string(), format!("/{r}")),
            None => (disk.to_string(), p.clone()),
        }
    } else {
        (String::new(), p.clone())
    };
    let (dir, file) = rest.rsplit_once('/').unwrap_or(("", &rest));
    let dir: String = dir.split('/').filter(|d| !d.is_empty()).map(|d| format!("/:{d}")).collect();
    (vol, format!("{dir}/:"), file.to_string())
}

/// the name of this Mac's startup disk ("Macintosh HD"): the entry in /Volumes that is "/"
pub fn mac_startup_disk() -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let root = std::fs::canonicalize("/").ok()?;
    let found = std::fs::read_dir("/Volumes").ok()?.flatten().find(|e| std::fs::canonicalize(e.path()).is_ok_and(|p| p == root));
    Some(found.map_or_else(|| "Macintosh HD".to_string(), |e| e.file_name().to_string_lossy().into_owned()))
}

/// a Traktor playlist file (as Traktor's own Export Playlist makes): import it in Traktor with
/// right-click on Playlists → Import Playlist
pub fn playlist_nml(name: &str, songs: &[Song], mac_disk: Option<&str>) -> String {
    use std::fmt::Write;
    let mut o = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\" ?>\n<NML VERSION=\"19\"><HEAD COMPANY=\"www.native-instruments.com\" PROGRAM=\"Traktor\"></HEAD>\n<MUSICFOLDERS></MUSICFOLDERS>\n");
    let mut keys = Vec::new();
    let mut seen = HashSet::new();
    let mut entries = String::new();
    for s in songs {
        let l = s.loc.clone().unwrap_or_else(|| {
            let (volume, dir, file) = location(&s.path, mac_disk);
            Loc { volume, dir, file, volume_id: String::new() }
        });
        let key = l.key();
        keys.push(key.clone());
        if !seen.insert(key) {
            continue;
        }
        let _ = writeln!(
            entries,
            "<ENTRY TITLE=\"{}\" ARTIST=\"{}\"><LOCATION DIR=\"{}\" FILE=\"{}\" VOLUME=\"{}\" VOLUMEID=\"{}\"></LOCATION><ALBUM TITLE=\"{}\"></ALBUM><INFO FILESIZE=\"{}\"></INFO></ENTRY>",
            xml_attr(&s.title), xml_attr(&s.artist), xml_attr(&l.dir), xml_attr(&l.file), xml_attr(&l.volume), xml_attr(&l.volume_id), xml_attr(&s.album), s.size.div_ceil(1024)
        );
    }
    let _ = write!(o, "<COLLECTION ENTRIES=\"{}\">\n{entries}</COLLECTION>\n<SETS ENTRIES=\"0\"></SETS>\n", seen.len());
    let uuid = sha1_smol::Sha1::from(format!("{name}{}", chrono::Local::now())).digest().to_string();
    let _ = write!(
        o,
        "<PLAYLISTS><NODE TYPE=\"FOLDER\" NAME=\"$ROOT\"><SUBNODES COUNT=\"1\">\n<NODE TYPE=\"PLAYLIST\" NAME=\"{}\"><PLAYLIST ENTRIES=\"{}\" TYPE=\"LIST\" UUID=\"{}\">\n",
        xml_attr(name), keys.len(), &uuid[..32]
    );
    for k in &keys {
        let _ = writeln!(o, "<ENTRY><PRIMARYKEY TYPE=\"TRACK\" KEY=\"{}\"></PRIMARYKEY></ENTRY>", xml_attr(k));
    }
    o.push_str("</PLAYLIST></NODE>\n</SUBNODES></NODE></PLAYLISTS></NML>\n");
    o
}

// ---------------------------------------------------------------------------- to rekordbox

/// a grid that can be right: the stick keeps the tempo ×100 in 16 bits, and an anchor a day away is
/// nonsense (far enough out, adding a beat no longer moves the time: the beats never ended)
pub fn grid_ok(bpm: f64, anchor_ms: f64) -> bool {
    (1.0..=655.0).contains(&bpm) && (-86_400_000.0..=86_400_000.0).contains(&anchor_ms)
}

/// beats for the stick from Traktor's grid: one tempo, beat 1 on the anchor, from the first
/// beat at or after the start to the end of the song. A grid that can't be right (a damaged
/// collection: no tempo, a tempo or anchor out of range) gives none, and never more than MAX_BEATS
pub fn beats(bpm: f64, anchor_ms: f64, duration_ms: f64) -> Vec<rbl_anlz::Beat> {
    const MAX_BEATS: usize = 100_000; // 5½ hours at 300 BPM
    if !grid_ok(bpm, anchor_ms) || duration_ms.is_nan() || duration_ms <= 0.0 {
        return Vec::new();
    }
    let end = duration_ms.min(f64::from(u32::MAX));
    let period = 60_000.0 / bpm;
    let tempo_x100 = (bpm * 100.0).round() as u16;
    let first = (-anchor_ms / period).ceil() as i64; // beats before the anchor, as a negative count
    let mut out = Vec::new();
    for k in first..first + MAX_BEATS as i64 + 2 {
        let t = anchor_ms + k as f64 * period;
        if t > end || out.len() >= MAX_BEATS {
            break;
        }
        if t >= 0.0 {
            out.push(rbl_anlz::Beat { beat_number: (k.rem_euclid(4) + 1) as u16, tempo_x100, time_ms: t.round() as u32 });
        }
    }
    out
}

/// the colour a rekordbox player shows (1-64) nearest to an RGB one
pub fn hot_cue_code(rgb: u32) -> u8 {
    let [r, g, b] = [(rgb >> 16) & 255, (rgb >> 8) & 255, rgb & 255].map(|v| v as i32);
    (1..=64u8)
        .min_by_key(|&code| {
            // slot 5 (E) has no default colour, so this is the code's own
            let [pr, pg, pb] = rbl_anlz::cues::export_colour(code, 5).map(i32::from);
            (pr - r).pow(2) + (pg - g).pow(2) + (pb - b).pow(2)
        })
        .unwrap_or(0)
}

/// a DJ app's cue points as rekordbox ones: hot cues 1-8 become A-H (in their colour, when they
/// have one), other cues and loops become memory cues. The automatic grid marker and fade
/// markers are left out.
pub fn cues(e: &Entry) -> Vec<rbl_anlz::cues::ExportCue> {
    let mut out = Vec::new();
    for c in &e.cues {
        let loop_end = (c.kind == 5 && c.len_ms > 0.0).then(|| (c.start_ms + c.len_ms).round().max(0.0) as u32);
        let kind = match c.hotcue {
            // rekordbox kinds: A-C are 1-3, D-P are 5-17 (4 is the active loop)
            Some(h) => if h < 3 { h + 1 } else { h + 2 },
            None if matches!(c.kind, 0 | 3 | 5) => 0,
            None => continue, // a plain grid or fade marker
        };
        let comment = if c.name.is_empty() || c.name == "n.n." || c.name == "AutoGrid" { String::new() } else { c.name.clone() };
        out.push(rbl_anlz::cues::ExportCue {
            kind,
            time_ms: c.start_ms.round().max(0.0) as u32,
            loop_time_ms: loop_end,
            comment,
            color_code: c.color.filter(|_| c.hotcue.is_some()).map_or(0, hot_cue_code),
            ..Default::default()
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_and_play_counts() {
        assert_eq!(day("2026/3/9"), "2026-03-09");
        assert_eq!(day("2026-12-13 23:37:12"), "2026-12-13");
        assert_eq!(day("2026-12-13T23:37:12Z"), "2026-12-13");
        for bad in ["", "never", "2026/13/1", "26/1/1", "2026/1"] {
            assert_eq!(day(bad), "", "{bad}");
        }
        let nml = parse(NML).unwrap();
        let e = nml.entries.values().find(|e| e.title == "Nightdrive with You").unwrap();
        assert_eq!((e.plays, e.last_played.as_str()), (7, "2026-03-09"));
        let u = nml.entries.values().find(|e| e.title == "Untitled").unwrap();
        assert_eq!((u.plays, u.last_played.as_str()), (0, ""));
    }

    const NML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="no" ?>
<NML VERSION="19"><HEAD COMPANY="www.native-instruments.com" PROGRAM="Traktor"></HEAD>
<COLLECTION ENTRIES="2">
<ENTRY MODIFIED_DATE="2024/1/1" TITLE="Nightdrive with You" ARTIST="Anoraak"><LOCATION DIR="/:Users/:dj/:Music/:Anoraak/:" FILE="01 - Nightdrive with You.flac" VOLUME="C:" VOLUMEID="abc"></LOCATION>
<ALBUM TRACK="1" TITLE="Nightdrive with You"></ALBUM><INFO BITRATE="1000000" FILESIZE="36326" PLAYCOUNT="7" LAST_PLAYED="2026/3/9"></INFO>
<TEMPO BPM="117.999969" BPM_QUALITY="100.000000"></TEMPO><MUSICAL_KEY VALUE="21"></MUSICAL_KEY>
<CUE_V2 NAME="AutoGrid" DISPL_ORDER="0" TYPE="4" START="92.5" LEN="0.000000" REPEATS="-1" HOTCUE="0"></CUE_V2>
<CUE_V2 NAME="Drop" DISPL_ORDER="0" TYPE="0" START="61234.4" LEN="0.000000" REPEATS="-1" HOTCUE="3"></CUE_V2>
<CUE_V2 NAME="n.n." DISPL_ORDER="0" TYPE="5" START="30000" LEN="8135.6" REPEATS="-1" HOTCUE="-1"></CUE_V2>
<CUE_V2 NAME="n.n." DISPL_ORDER="0" TYPE="1" START="500" LEN="0" REPEATS="-1" HOTCUE="-1"></CUE_V2>
</ENTRY>
<ENTRY TITLE="Untitled"><LOCATION DIR="/:Users/:dj/:Music/:" FILE="track.mp3" VOLUME="Macintosh HD"></LOCATION></ENTRY>
</COLLECTION>
<PLAYLISTS><NODE TYPE="FOLDER" NAME="$ROOT"><SUBNODES COUNT="3">
<NODE TYPE="SMARTLIST" NAME="Recently added"><SMARTLIST UUID="x"></SMARTLIST></NODE>
<NODE TYPE="PLAYLIST" NAME="Preparation"><PLAYLIST ENTRIES="0" TYPE="LIST" UUID="a"></PLAYLIST></NODE>
<NODE TYPE="FOLDER" NAME="Gigs"><SUBNODES COUNT="1"><NODE TYPE="PLAYLIST" NAME="Friday"><PLAYLIST ENTRIES="3" TYPE="LIST" UUID="b">
<ENTRY><PRIMARYKEY TYPE="TRACK" KEY="Macintosh HD/:Users/:dj/:Music/:track.mp3"></PRIMARYKEY></ENTRY>
<ENTRY><PRIMARYKEY TYPE="TRACK" KEY="C:/:Users/:dj/:Music/:Anoraak/:01 - Nightdrive with You.flac"></PRIMARYKEY></ENTRY>
<ENTRY><PRIMARYKEY TYPE="TRACK" KEY="C:/:Users/:dj/:Music/:gone.mp3"></PRIMARYKEY></ENTRY>
</PLAYLIST></NODE></SUBNODES></NODE>
</SUBNODES></NODE></PLAYLISTS></NML>"#;

    #[test]
    fn leaves_out_traktors_own_recordings() {
        let nml = NML.replace(
            r#"<NODE TYPE="PLAYLIST" NAME="Preparation">"#,
            r#"<NODE TYPE="PLAYLIST" NAME="_RECORDINGS"><PLAYLIST ENTRIES="1" TYPE="LIST" UUID="r"><ENTRY><PRIMARYKEY TYPE="TRACK" KEY="Macintosh HD/:Users/:dj/:Music/:track.mp3"></PRIMARYKEY></ENTRY></PLAYLIST></NODE><NODE TYPE="PLAYLIST" NAME="Preparation">"#,
        );
        let n = parse(&nml).unwrap();
        assert!(n.playlists.iter().any(|p| p.name == "_RECORDINGS"));
        assert!(playlists_with_songs(&n).iter().all(|(name, _)| name != "_RECORDINGS"));
        let c = Collection::new(n);
        assert!(c.recorded("/home/me/Music/track.mp3", 1234), "found by name, as everywhere");
        assert!(!c.recorded("/home/me/Music/Anoraak/01 - Nightdrive with You.flac", 36326 * 1024));
        assert!(!Collection::new(parse(NML).unwrap()).recorded("/home/me/Music/track.mp3", 1234));
    }

    #[test]
    fn reads_collection_and_playlists() {
        let n = parse(NML).unwrap();
        let e = &n.entries["C:/:Users/:dj/:Music/:Anoraak/:01 - Nightdrive with You.flac"];
        assert_eq!(e.path, "C:/Users/dj/Music/Anoraak/01 - Nightdrive with You.flac");
        assert_eq!((e.artist.as_str(), e.album.as_str(), e.size_kb), ("Anoraak", "Nightdrive with You", 36326));
        assert_eq!(e.key.as_deref(), Some("Am"));
        assert_eq!(e.grid_ms, Some(92.5));
        assert_eq!(n.entries["Macintosh HD/:Users/:dj/:Music/:track.mp3"].path, "/Users/dj/Music/track.mp3");
        // the empty "Preparation" and the smart list aren't offered
        assert_eq!(playlists_with_songs(&n), vec![("Gigs / Friday".to_string(), 3)]);
        let rows = playlist_rows(&n, None).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].label.as_deref(), Some("Anoraak - Nightdrive with You"));
        assert_eq!(rows[1].path, "C:/Users/dj/Music/Anoraak/01 - Nightdrive with You.flac");
        // a song the collection doesn't describe still comes with its path
        assert_eq!((rows[2].path.as_str(), rows[2].label.as_deref()), ("C:/Users/dj/Music/gone.mp3", Some("gone.mp3")));
        assert!(playlist_rows(&n, Some("Nope")).is_err());
    }

    #[test]
    fn several_playlists_need_a_choice() {
        let two = NML.replace(
            r#"<NODE TYPE="PLAYLIST" NAME="Preparation"><PLAYLIST ENTRIES="0" TYPE="LIST" UUID="a"></PLAYLIST></NODE>"#,
            r#"<NODE TYPE="PLAYLIST" NAME="Preparation"><PLAYLIST ENTRIES="1" TYPE="LIST" UUID="a"><ENTRY><PRIMARYKEY TYPE="TRACK" KEY="C:/:x.mp3"></PRIMARYKEY></ENTRY></PLAYLIST></NODE>"#,
        );
        let n = parse(&two).unwrap();
        assert_eq!(playlist_rows(&n, None).unwrap_err(), CHOOSE);
        assert_eq!(playlist_rows(&n, Some("Preparation")).unwrap().len(), 1);
        assert!(parse("<html></html>").is_err());
    }

    #[test]
    fn finds_by_name_and_size() {
        let c = Collection::new(parse(NML).unwrap());
        // 36326 KB in Traktor; the file here is the same size (rounded up to whole KB)
        let e = c.find("/data/dl/Anoraak/01 - Nightdrive with You.flac", 36326 * 1024 - 100).unwrap();
        assert_eq!(e.title, "Nightdrive with You");
        assert!(c.find("/x/01 - Nightdrive with You.flac", 10 * 1024 * 1024).is_none(), "another size is another file");
        assert!(c.find("/x/track.mp3", 5).is_some(), "no size recorded, only one of that name");
    }

    #[test]
    fn grid_and_cues_for_rekordbox() {
        let n = parse(NML).unwrap();
        let e = &n.entries["C:/:Users/:dj/:Music/:Anoraak/:01 - Nightdrive with You.flac"];
        // 120 BPM = 500 ms a beat, anchor at 1200: beats at 200 (bar beat 3), 700, 1200 (1), …
        let b = beats(120.0, 1200.0, 3000.0);
        assert_eq!(b.iter().map(|x| (x.time_ms, x.beat_number)).collect::<Vec<_>>(), [(200, 3), (700, 4), (1200, 1), (1700, 2), (2200, 3), (2700, 4)]);
        assert_eq!(b[0].tempo_x100, 12000);
        // a damaged grid gives no beats instead of looping forever or filling the memory
        for (bpm, anchor, dur) in [
            (0.0, 0.0, 3000.0),
            (f64::NAN, 0.0, 3000.0),
            (-120.0, 0.0, 3000.0),
            (1e12, 0.0, 3000.0),
            (120.0, f64::NAN, 3000.0),
            (120.0, f64::NEG_INFINITY, 3000.0),
            (120.0, -5e21, 3000.0),
            (120.0, 1e300, 3000.0),
            (120.0, 0.0, f64::NAN),
            (120.0, 0.0, -1.0),
        ] {
            assert!(beats(bpm, anchor, dur).is_empty(), "{bpm} {anchor} {dur}");
        }
        assert_eq!(beats(120.0, 0.0, f64::INFINITY).len(), 100_000);
        assert_eq!(beats(120.0, -86_400_000.0, 1000.0).len(), 3); // 0, 500, 1000
        let c = cues(e);
        // AutoGrid set as hot cue 1 -> A; "Drop" on hot cue 4 -> D (kind 5); the loop -> memory;
        // the fade-in marker is left out
        assert_eq!(c.iter().map(|x| (x.kind, x.time_ms, x.loop_time_ms)).collect::<Vec<_>>(), [(1, 93, None), (5, 61234, None), (0, 30000, Some(38136))]);
        assert_eq!((c[0].comment.as_str(), c[1].comment.as_str()), ("", "Drop"));
    }
}
