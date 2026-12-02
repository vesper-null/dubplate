//! Serato: its library, read without changing it. Serato keeps a `_Serato_` folder in the Music
//! folder (for songs on the computer's own disk) and one at the top of each drive with songs on it:
//! "database V2" lists the songs, Subcrates/*.crate the crates. Its crates as song lists, and its
//! keys, beat grids and cue points for songs that go on a rekordbox stick, the same way as
//! Traktor's and Mixxx's: the library is turned into the shape traktor.rs reads.
//!
//! Serato keeps cue points, saved loops, beat grids and track colours in the song files' own tags
//! ("Serato Markers2", "Serato BeatGrid"), not in its library, so those are read from a song's file
//! when it's first looked up (traktor::Collection::with_files), never for the whole library.

use crate::paths::{self, join};
use crate::traktor::{Collection, Cue, Entry, Nml, Playlist};
use std::sync::{Arc, Mutex};

const FOLDER: &str = "_Serato_";
const DATABASE: &str = "database V2";

/// the fields of a Serato record: a 4-letter name, the value's length (big-endian), the value
fn fields(b: &[u8]) -> Vec<(&[u8], &[u8])> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 8 <= b.len() {
        let len = u32::from_be_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]) as usize;
        let Some(v) = b.get(i + 8..(i + 8).saturating_add(len)) else { break };
        out.push((&b[i..i + 4], v));
        i += 8 + len;
    }
    out
}

/// a text field: UTF-16, big-endian
fn text(b: &[u8]) -> String {
    let u: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
    String::from_utf16_lossy(&u).trim_end_matches('\0').trim().to_string()
}

/// a key as Serato writes it ("Am", "A#m", "Bbm", "F#", or Camelot "8A", Open Key "1m") in
/// rekordbox's names, as Mixxx's are
pub(crate) fn key_name(k: &str) -> Option<String> {
    const N: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];
    let name = |pc: i64, minor: bool| Some(format!("{}{}", N[pc.rem_euclid(12) as usize], if minor { "m" } else { "" }));
    let k = k.trim();
    // Camelot (8A = A minor, 8B = C major) and Open Key (1m = A minor, 1d = C major): a step is a fifth
    let digits = k.chars().take_while(char::is_ascii_digit).count();
    if let Ok(n @ 1..=12) = k[..digits].parse::<i64>() {
        let (n, minor) = match k[digits..].to_ascii_lowercase().as_str() {
            "a" => (n, true),
            "b" => (n, false),
            "m" => ((n + 6) % 12 + 1, true),
            "d" => ((n + 6) % 12 + 1, false),
            _ => return None,
        };
        return name(if minor { 9 } else { 0 } + 7 * (n - 8), minor);
    }
    let pc = match k.chars().next()?.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest = &k[1..];
    let (shift, rest) = if let Some(r) = rest.strip_prefix('#').or_else(|| rest.strip_prefix('♯')) {
        (1, r)
    } else if let Some(r) = rest.strip_prefix('b').or_else(|| rest.strip_prefix('♭')) {
        (-1, r)
    } else {
        (0, rest)
    };
    let minor = match rest.trim().to_ascii_lowercase().as_str() {
        "" | "maj" | "major" => false,
        "m" | "min" | "minor" => true,
        _ => return None,
    };
    name(pc + shift, minor)
}

/// the folder a library's song paths start from: the drive it's on, or (for the one in the Music
/// folder) the computer's own disk. As Mixxx reads Serato's libraries.
fn root_of(serato: &str) -> String {
    let parent = paths::dirname(serato).to_string();
    if paths::WINDOWS {
        // D:\Music\_Serato_ → D:\
        return match parent.as_bytes() {
            [d, b':', ..] if d.is_ascii_alphabetic() => format!("{}:\\", *d as char),
            _ => parent,
        };
    }
    let home = paths::home();
    if parent == home || parent.starts_with(&format!("{}/", home.trim_end_matches('/'))) {
        "/".to_string()
    } else {
        parent
    }
}

/// a song path as Serato's library has it (from the drive's top) as a full path
fn full(root: &str, rel: &str) -> String {
    let rel = rel.trim_start_matches(['/', '\\']);
    if paths::WINDOWS {
        join(root, &rel.replace('/', "\\"))
    } else {
        join(root, rel)
    }
}

/// read a Serato library: the `_Serato_` folder's song list and crates (read-only: Serato may be open)
pub fn load(serato: &str) -> Result<Nml, String> {
    let root = root_of(serato);
    let file = join(serato, DATABASE);
    let data = std::fs::read(paths::longp(&file)).map_err(|e| format!("can't read the Serato library {file} ({e})"))?;
    let mut nml = Nml::default();
    for (_, track) in fields(&data).into_iter().filter(|(t, _)| *t == b"otrk") {
        let mut e = Entry::default();
        let mut missing = false;
        for (t, v) in fields(track) {
            match t {
                b"pfil" => e.path = full(&root, &text(v)),
                b"tsng" => e.title = text(v),
                b"tart" => e.artist = text(v),
                b"talb" => e.album = text(v),
                b"tgen" => e.genre = text(v),
                b"tcom" => e.comment = text(v),
                b"tbpm" => e.bpm = text(v).parse::<f64>().ok().filter(|b| *b > 20.0 && *b < 400.0),
                b"tkey" => e.key = key_name(&text(v)),
                b"bmis" => missing = v.first().is_some_and(|b| *b != 0),
                _ => {}
            }
        }
        if !e.path.is_empty() && !missing {
            nml.entries.insert(e.path.clone(), e);
        }
    }
    // crates: Subcrates/NAME.crate, a crate inside another as "Parent%%Child.crate"
    let mut crates: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(paths::longp(&join(serato, "Subcrates")))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|d| {
            let name = d.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix(".crate")?.to_string();
            Some((stem, d.path()))
        })
        .collect();
    crates.sort_by_key(|c| c.0.to_lowercase());
    for (name, f) in crates {
        let Ok(data) = std::fs::read(&f) else { continue };
        let keys = fields(&data)
            .into_iter()
            .filter(|(t, _)| *t == b"otrk")
            .filter_map(|(_, v)| fields(v).into_iter().find(|(t, _)| *t == b"ptrk").map(|(_, p)| full(&root, &text(p))))
            .filter(|k| nml.entries.contains_key(k))
            .collect();
        nml.playlists.push(Playlist { name: format!("Crates / {}", name.replace("%%", " / ")), keys });
    }
    Ok(nml)
}

/// several libraries (the Music folder's and the drives') as one, as Serato shows them: crates of
/// the same name are one crate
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

// ---------------------------------------------------------------------------- the song files' tags

/// base64 as Serato writes it: line breaks, padding left out, sometimes a stray last letter
fn unbase64(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for &c in s {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => break, // the zeros a tag is padded with
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

/// FLAC and M4A files keep a tag as base64 of what an MP3's ID3 frame holds, after a header that
/// names it ("application/octet-stream\0\0Serato Markers2\0"): what follows the name
fn unwrap_base64(s: &str, name: &str) -> Option<Vec<u8>> {
    let d = unbase64(s.as_bytes());
    let head = format!("{name}\0");
    let at = d.windows(head.len()).position(|w| w == head.as_bytes())?;
    Some(d[at + head.len()..].to_vec())
}

/// "Serato Markers2" (as an MP3's ID3 frame holds it: two version bytes, then base64): its hot
/// cues, saved loops and the track colour (as Serato stores it)
fn markers(tag: &[u8]) -> (Vec<Cue>, Option<u32>) {
    let (mut cues, mut color) = (Vec::new(), None);
    let Some(d) = tag.strip_prefix(b"\x01\x01").map(unbase64) else { return (cues, color) };
    let Some(d) = d.strip_prefix(b"\x01\x01") else { return (cues, color) };
    // entries: a name ending in a zero, the length (big-endian), the data; an empty name ends them
    let mut i = 0;
    while let Some(nul) = d.get(i..).and_then(|r| r.iter().position(|b| *b == 0)) {
        let kind = &d[i..i + nul];
        i += nul + 1;
        let Some(len) = d.get(i..i + 4).filter(|_| !kind.is_empty()) else { break };
        let len = u32::from_be_bytes([len[0], len[1], len[2], len[3]]) as usize;
        i += 4;
        let Some(v) = d.get(i..i.saturating_add(len)) else { break };
        i += len;
        let be = |o: usize| u32::from_be_bytes([v[o], v[o + 1], v[o + 2], v[o + 3]]);
        let rgb = |o: usize| (u32::from(v[o]) << 16) | (u32::from(v[o + 1]) << 8) | u32::from(v[o + 2]);
        let label = |o: usize| {
            let s = &v[o..];
            String::from_utf8_lossy(&s[..s.iter().position(|b| *b == 0).unwrap_or(s.len())]).trim().to_string()
        };
        match kind {
            b"COLOR" if v.len() >= 4 => color = Some(rgb(1)),
            // 0, slot, position (ms), 0, colour, 0 0, name
            b"CUE" if v.len() >= 13 => cues.push(Cue {
                name: label(12),
                kind: 0,
                start_ms: f64::from(be(2)),
                len_ms: 0.0,
                hotcue: Some(v[1]).filter(|h| *h < 8),
                color: Some(rgb(7)),
            }),
            // 0, slot, start, end (ms), ff ff ff ff, 0, colour, 0, locked, name. Serato's saved
            // loops have their own slots, so on the stick they're loops of their own, not hot cues
            b"LOOP" if v.len() >= 21 && be(6) > be(2) => cues.push(Cue {
                name: label(20),
                kind: 5,
                start_ms: f64::from(be(2)),
                len_ms: f64::from(be(6) - be(2)),
                hotcue: None,
                color: None,
            }),
            _ => {}
        }
    }
    (cues, color)
}

/// a track colour as Serato stores it (0xFFFFFF: none) as the colour Serato shows
fn shown_track_color(stored: u32) -> Option<u32> {
    match stored {
        0xFF_FFFF => None,
        0x99_9999 => Some(0x09_0909),
        0 => Some(0x33_3333),
        c if c < 0x66_6666 => Some(c + 0x99_999A),
        c => Some(c - 0x66_6666),
    }
}

/// "Serato BeatGrid": (BPM, the first beat in ms), for a grid with one tempo all through (one
/// that changes tempo is left to dubplate's own analysis)
fn beatgrid(b: &[u8]) -> Option<(f64, f64)> {
    let n = u32::from_be_bytes(b.get(2..6)?.try_into().ok()?) as usize;
    if b.get(..2)? != [1, 0] || n == 0 {
        return None;
    }
    // markers of 8 bytes: position (seconds, a float), then the beats to the next marker, or for
    // the last one the BPM (a float); all big-endian
    let m = b.get(6..n.checked_mul(8)?.checked_add(6)?)?;
    let float = |o: usize| f64::from(f32::from_be_bytes([m[o], m[o + 1], m[o + 2], m[o + 3]]));
    let bpm = float(n * 8 - 4);
    for i in 0..n - 1 {
        let (at, next) = (float(i * 8), float(i * 8 + 8));
        let beats = u32::from_be_bytes([m[i * 8 + 4], m[i * 8 + 5], m[i * 8 + 6], m[i * 8 + 7]]);
        if next <= at || (f64::from(beats) * 60.0 / (next - at) - bpm).abs() > 0.02 {
            return None;
        }
    }
    let first = float(0);
    (bpm.is_finite() && bpm > 20.0 && bpm < 400.0 && first.is_finite() && first >= 0.0).then_some((bpm, first * 1000.0))
}

/// a song file's "Serato Markers2" and "Serato BeatGrid", as an MP3's ID3 frames hold them:
/// MP3s, AIFFs and WAVs keep them in ID3 (GEOB frames), FLACs and M4As in base64
fn file_tags(path: &str) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    use lofty::config::ParseOptions;
    use lofty::id3::v2::{Frame, GeneralEncapsulatedObject, Id3v2Tag};
    use lofty::mp4::{AtomData, AtomIdent};
    use lofty::prelude::*;
    let Ok(mut f) = std::fs::File::open(paths::longp(path)) else { return (None, None) };
    let opts = ParseOptions::new().read_properties(false).read_cover_art(false);
    let id3 = |t: Option<&Id3v2Tag>| {
        let geob = |name: &str| {
            t?.into_iter().find_map(|fr| match fr {
                Frame::Binary(b) if b.id().as_str() == "GEOB" => GeneralEncapsulatedObject::parse(&b.data, b.flags())
                    .ok()
                    .filter(|g| g.descriptor.as_deref() == Some(name))
                    .map(|g| g.data),
                _ => None,
            })
        };
        (geob("Serato Markers2"), geob("Serato BeatGrid"))
    };
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "mp3" => lofty::mpeg::MpegFile::read_from(&mut f, opts).map_or((None, None), |m| id3(m.id3v2())),
        "aif" | "aiff" | "aifc" => lofty::iff::aiff::AiffFile::read_from(&mut f, opts).map_or((None, None), |m| id3(m.id3v2())),
        "wav" => lofty::iff::wav::WavFile::read_from(&mut f, opts).map_or((None, None), |m| id3(m.id3v2())),
        "flac" => {
            let Ok(m) = lofty::flac::FlacFile::read_from(&mut f, opts) else { return (None, None) };
            let Some(vc) = m.vorbis_comments() else { return (None, None) };
            let get = |key: &str, name: &str| vc.get(key).and_then(|s| unwrap_base64(s, name));
            (get("SERATO_MARKERS_V2", "Serato Markers2"), get("SERATO_BEATGRID", "Serato BeatGrid"))
        }
        "m4a" | "mp4" => {
            let Ok(m) = lofty::mp4::Mp4File::read_from(&mut f, opts) else { return (None, None) };
            let Some(ilst) = m.ilst() else { return (None, None) };
            let get = |atom: &'static str, name: &str| {
                let ident = AtomIdent::Freeform { mean: "com.serato.dj".into(), name: atom.into() };
                ilst.get(&ident)?.data().find_map(|d| match d {
                    AtomData::UTF8(s) => unwrap_base64(s, name),
                    AtomData::Unknown { data, .. } => unwrap_base64(&String::from_utf8_lossy(data), name),
                    _ => None,
                })
            };
            (get("markersv2", "Serato Markers2"), get("beatgrid", "Serato BeatGrid"))
        }
        _ => (None, None),
    }
}

/// what a song's file adds to Serato's library: its size, beat grid (and the BPM the beats
/// follow), hot cues, saved loops and track colour
fn from_file(e: &mut Entry) {
    let Ok(md) = std::fs::metadata(paths::longp(&e.path)) else { return };
    e.size_kb = md.len().div_ceil(1024);
    // a file that trips up the tag reader only loses Serato's marks
    let path = e.path.clone();
    let (marks, grid) = std::panic::catch_unwind(|| file_tags(&path)).unwrap_or_default();
    if let Some((bpm, ms)) = grid.as_deref().and_then(beatgrid) {
        e.bpm = Some(bpm);
        e.grid_ms = Some(ms);
    }
    if let Some(m) = marks {
        let (cues, color) = markers(&m);
        e.cues = cues;
        if let Some(c) = color.and_then(shown_track_color) {
            e.color = crate::mixxx::traktor_color(i64::from(c));
        }
    }
}

// ---------------------------------------------------------------------------- where, and caching

/// the Serato libraries on this computer: the Music folder's, and one at the top of each drive
pub fn find_libraries() -> Vec<String> {
    let mut places = vec![join(&join(&paths::home(), "Music"), FOLDER)];
    let subdirs = |d: &str| -> Vec<String> {
        std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path().to_string_lossy().into_owned()).collect()
    };
    let drives: Vec<String> = if paths::WINDOWS {
        ('C'..='Z').map(|d| format!("{d}:\\")).collect()
    } else if cfg!(target_os = "macos") {
        subdirs("/Volumes")
    } else {
        let user = std::env::var("USER").unwrap_or_default();
        [format!("/media/{user}"), format!("/run/media/{user}"), "/media".to_string()].iter().flat_map(|d| subdirs(d)).collect()
    };
    places.extend(drives.iter().map(|d| join(d, FOLDER)));
    let mut found: Vec<String> = Vec::new();
    for p in places {
        if paths::isfile(&join(&p, DATABASE)) && !found.contains(&p) {
            found.push(p);
        }
    }
    found
}

/// the last look for libraries: drives come and go, but looking at every one each time is slow
static FOUND: Mutex<Option<(std::time::Instant, Vec<String>)>> = Mutex::new(None);

/// Settings: "serato_folder" is a `_Serato_` folder (or the folder or drive it's in), "off" to not
/// use Serato; not set = the Music folder's and every drive's
pub fn library_dirs() -> Result<Vec<String>, String> {
    match crate::discover::setting_str("serato_folder").as_deref() {
        Some("off") => Ok(Vec::new()),
        Some(f) => {
            let dir = if paths::basename(f.trim_end_matches(['/', '\\'])).eq_ignore_ascii_case(FOLDER) { f.to_string() } else { join(f, FOLDER) };
            if paths::isfile(&join(&dir, DATABASE)) {
                Ok(vec![dir])
            } else {
                Err(format!("there's no Serato library ({FOLDER} folder) in {f} (Settings → DJ apps)"))
            }
        }
        None => {
            let mut g = FOUND.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some((_, d)) = g.as_ref().filter(|(t, _)| t.elapsed().as_secs() < 30) {
                return Ok(d.clone());
            }
            let d = find_libraries();
            *g = Some((std::time::Instant::now(), d.clone()));
            Ok(d)
        }
    }
}

/// the libraries' files as they are now: the song lists and every crate
type Stamp = Vec<(String, Option<std::time::SystemTime>, u64)>;

fn stamp(dirs: &[String]) -> Stamp {
    let mut st = Vec::new();
    for d in dirs {
        let crates: Vec<String> = std::fs::read_dir(paths::longp(&join(d, "Subcrates")))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path().to_string_lossy().into_owned())
            .collect();
        for f in std::iter::once(join(d, DATABASE)).chain(crates) {
            let md = std::fs::metadata(paths::longp(&f)).ok();
            st.push((f, md.as_ref().and_then(|m| m.modified().ok()), md.map_or(0, |m| m.len())));
        }
    }
    st.sort();
    st
}

/// a library read: its crates, and its songs to look up
type Loaded = (Arc<Nml>, Arc<Collection>);

/// the last libraries read, kept until they change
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
    let crates = Nml { entries: nml.entries.clone(), playlists: nml.playlists.clone() };
    let (n, c) = (Arc::new(crates), Arc::new(Collection::with_files(nml, from_file)));
    *g = Some((st, (n.clone(), c.clone())));
    Ok(Some((n, c)))
}

/// the Serato library (Settings → DJ apps), for finding songs by file
pub fn collection() -> Result<Option<Arc<Collection>>, String> {
    Ok(loaded()?.map(|(_, c)| c))
}

/// the Serato library with its crates, as a song-list source
pub fn crates() -> Result<Option<Arc<Nml>>, String> {
    Ok(loaded()?.map(|(n, _)| n))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a Serato field: name, length, value
    fn field(name: &[u8; 4], v: &[u8]) -> Vec<u8> {
        let mut b = name.to_vec();
        b.extend((v.len() as u32).to_be_bytes());
        b.extend(v);
        b
    }

    fn utf16(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_be_bytes).collect()
    }

    fn base64(b: &[u8]) -> String {
        const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in b.chunks(3) {
            let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
            for i in 0..=c.len() {
                s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        s
    }

    #[test]
    fn keys() {
        for (serato, want) in [("Am", "Am"), ("A#m", "Bbm"), ("Bbm", "Bbm"), ("F#", "F#"), ("Gb", "F#"), ("Eb", "Eb"), ("C#m", "Dbm"), ("Cmin", "Cm"), ("8A", "Am"), ("8B", "C"), ("1A", "Abm"), ("12B", "E"), ("1m", "Am"), ("6m", "Abm"), ("1d", "C")] {
            assert_eq!(key_name(serato).as_deref(), Some(want), "{serato}");
        }
        assert_eq!(key_name(""), None);
        assert_eq!(key_name("13A"), None);
        assert_eq!(key_name("H"), None);
    }

    #[test]
    fn colours() {
        assert_eq!(shown_track_color(0xFF_FFFF), None);
        assert_eq!(shown_track_color(0xFF_99FF), Some(0x99_3399));
        assert_eq!(shown_track_color(0x99_9999), Some(0x09_0909));
        assert_eq!(shown_track_color(0), Some(0x33_3333));
        assert_eq!(shown_track_color(0x33_33FF), Some(0xCC_CD99));
    }

    /// a Markers2 tag as Serato writes it: entries, base64 in lines of 72 with the padding cut
    fn markers2_tag(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut d = b"\x01\x01".to_vec();
        for (name, v) in entries {
            d.extend(name.as_bytes());
            d.push(0);
            d.extend((v.len() as u32).to_be_bytes());
            d.extend(v);
        }
        d.push(0);
        let b64 = base64(&d);
        let lines: Vec<&str> = b64.as_bytes().chunks(72).map(|c| std::str::from_utf8(c).unwrap()).collect();
        let mut tag = b"\x01\x01".to_vec();
        tag.extend(lines.join("\n").as_bytes());
        tag.resize(470, 0);
        tag
    }

    fn cue(slot: u8, ms: u32, rgb: u32, name: &str) -> Vec<u8> {
        let mut v = vec![0, slot];
        v.extend(ms.to_be_bytes());
        v.push(0);
        v.extend(&rgb.to_be_bytes()[1..]);
        v.extend([0, 0]);
        v.extend(name.as_bytes());
        v.push(0);
        v
    }

    fn lp(slot: u8, start: u32, end: u32, name: &str) -> Vec<u8> {
        let mut v = vec![0, slot];
        v.extend(start.to_be_bytes());
        v.extend(end.to_be_bytes());
        v.extend([0xff, 0xff, 0xff, 0xff, 0, 0x27, 0xaa, 0xe1, 0, 0]);
        v.extend(name.as_bytes());
        v.push(0);
        v
    }

    fn grid(markers: &[(f32, u32)], bpm: f32) -> Vec<u8> {
        let mut b = vec![1, 0];
        b.extend((markers.len() as u32 + 1).to_be_bytes());
        for (at, beats) in markers {
            b.extend(at.to_be_bytes());
            b.extend(beats.to_be_bytes());
        }
        let last = markers.last().map_or(0.05, |m| m.0 + m.1 as f32 * 60.0 / bpm);
        b.extend(last.to_be_bytes());
        b.extend(bpm.to_be_bytes());
        b.push(0);
        b
    }

    #[test]
    fn markers_and_grids() {
        let tag = markers2_tag(&[
            ("COLOR", vec![0, 0xFF, 0x99, 0xFF]),
            ("CUE", cue(0, 1500, 0xCC0000, "Drop")),
            ("BPMLOCK", vec![1]),
            ("CUE", cue(3, 64_250, 0x00CC00, "")),
            ("LOOP", lp(0, 30_000, 37_500, "8 bars")),
            ("LOOP", lp(1, 5000, 5000, "empty")),
        ]);
        let (cues, color) = markers(&tag);
        assert_eq!(color, Some(0xFF_99FF));
        let got: Vec<_> = cues.iter().map(|c| (c.name.as_str(), c.kind, c.start_ms, c.len_ms, c.hotcue, c.color)).collect();
        assert_eq!(
            got,
            [("Drop", 0, 1500.0, 0.0, Some(0), Some(0xCC0000)), ("", 0, 64_250.0, 0.0, Some(3), Some(0x00CC00)), ("8 bars", 5, 30_000.0, 7500.0, None, None)]
        );
        assert_eq!(markers(b"\x01\x01"), (vec![], None));
        assert_eq!(markers(b""), (vec![], None));
        // FLAC and M4A: the same, base64 again after a header
        let mut wrapped = b"application/octet-stream\0\0Serato Markers2\0".to_vec();
        wrapped.extend(&tag);
        let s = base64(&wrapped) + "A"; // FLAC's stray last letter
        assert_eq!(markers(&unwrap_base64(&s, "Serato Markers2").unwrap()).0, cues);

        assert_eq!(beatgrid(&grid(&[], 128.0)).map(|g| (g.0, g.1.round())), Some((128.0, 50.0)));
        assert_eq!(beatgrid(&grid(&[(0.25, 64)], 140.0)).map(|g| g.0), Some(140.0), "two markers, one tempo");
        assert_eq!(beatgrid(&grid(&[(0.25, 64), (30.0, 32)], 140.0)), None, "the tempo changes");
        assert_eq!(beatgrid(&[1, 0, 0, 0, 0, 1, 0]), None, "cut short");
        assert_eq!(beatgrid(&[]), None);
    }

    #[test]
    fn library_crates_and_file_marks() {
        let tmp = tempfile::tempdir().unwrap();
        let drive = tmp.path().to_string_lossy().into_owned();
        let serato = join(&drive, FOLDER);
        std::fs::create_dir_all(join(&serato, "Subcrates")).unwrap();
        // a song on the drive, with Serato's marks in its tags (a WAV: ID3 in an "id3 " chunk)
        std::fs::create_dir_all(join(&drive, "Music")).unwrap();
        let song = join(&drive, "Music/Kölsch - Grey.wav");
        let mut wav = b"RIFF".to_vec();
        wav.extend((36u32 + 16000).to_le_bytes().iter().chain(b"WAVEfmt ").chain(&16u32.to_le_bytes()));
        wav.extend([1, 0, 1, 0]);
        wav.extend(8000u32.to_le_bytes().iter().chain(&16000u32.to_le_bytes()).chain(&[2, 0, 16, 0]).chain(b"data"));
        wav.extend(16000u32.to_le_bytes());
        wav.resize(wav.len() + 16000, 0);
        std::fs::write(&song, &wav).unwrap();
        {
            use lofty::config::WriteOptions;
            use lofty::id3::v2::{BinaryFrame, Frame, FrameId, GeneralEncapsulatedObject, Id3v2Tag};
            use lofty::prelude::*;
            use lofty::TextEncoding;
            let mut t = Id3v2Tag::default();
            for (name, data) in [("Serato Markers2", markers2_tag(&[("COLOR", vec![0, 0xFF, 0x99, 0xFF]), ("CUE", cue(1, 2000, 0xCC0000, "In"))])), ("Serato BeatGrid", grid(&[], 122.0))] {
                let g = GeneralEncapsulatedObject::new(TextEncoding::Latin1, Some("application/octet-stream".into()), None, Some(name.into()), data);
                t.insert(Frame::Binary(BinaryFrame::new(FrameId::Valid("GEOB".into()), g.as_bytes(WriteOptions::default()).unwrap())));
            }
            t.save_to_path(&song, WriteOptions::default()).unwrap();
        }
        let rel = "Music/Kölsch - Grey.wav";
        let track = |path: &str, title: &str, extra: &[u8]| {
            let mut t = field(b"pfil", &utf16(path));
            t.extend(field(b"tsng", &utf16(title)));
            t.extend(field(b"tart", &utf16("Kölsch")));
            t.extend(field(b"tbpm", &utf16("122.00")));
            t.extend(field(b"tkey", &utf16("A#m")));
            t.extend(extra);
            field(b"otrk", &t)
        };
        let mut db = field(b"vrsn", &utf16("2.0/Serato Scratch LIVE Database"));
        db.extend(track(rel, "Grey", &[]));
        db.extend(track("Music/gone.mp3", "Gone", &field(b"bmis", &[1])));
        db.extend(track("Music/other.mp3", "Other", &[]));
        std::fs::write(join(&serato, DATABASE), &db).unwrap();
        let crate_file = |songs: &[&str]| {
            let mut c = field(b"vrsn", &utf16("1.0/Serato ScratchLive Crate"));
            for s in songs {
                c.extend(field(b"otrk", &field(b"ptrk", &utf16(s))));
            }
            c
        };
        std::fs::write(join(&serato, "Subcrates/Techno%%Peak.crate"), crate_file(&[rel, "Music/gone.mp3", "Music/other.mp3"])).unwrap();
        std::fs::write(join(&serato, "Subcrates/Techno.crate"), crate_file(&[])).unwrap();

        let nml = load(&serato).unwrap();
        assert_eq!(nml.entries.len(), 2, "the missing song is left out");
        let names: Vec<_> = nml.playlists.iter().map(|p| (p.name.as_str(), p.keys.len())).collect();
        assert_eq!(names, [("Crates / Techno", 0), ("Crates / Techno / Peak", 2)]);
        let full_path = join(&drive, rel);
        let e = &nml.entries[&full_path];
        assert_eq!((e.title.as_str(), e.bpm, e.key.as_deref(), e.grid_ms, e.cues.len()), ("Grey", Some(122.0), Some("Bbm"), None, 0));

        // looked up: the grid, cue and colour come from the file, once
        let size = std::fs::metadata(&song).unwrap().len();
        let col = Collection::with_files(load(&serato).unwrap(), from_file);
        assert!(col.find_listed(&song, size).unwrap().cues.is_empty(), "listed only: the file isn't read");
        let e = col.find("/elsewhere/Kölsch - Grey.wav", size).unwrap();
        assert_eq!((e.bpm, e.grid_ms.map(|g| g.round()), e.color), (Some(122.0), Some(50.0), 7));
        assert_eq!(e.cues.iter().map(|c| (c.start_ms, c.hotcue)).collect::<Vec<_>>(), [(2000.0, Some(1))]);
        assert_eq!(col.find_listed(&song, size).unwrap().cues.len(), 1, "and kept");
        assert!(col.find(&song, size + 50_000).is_none(), "another size: another song of that name");
        // other.mp3 isn't there: its listing stands, with nothing from the file
        assert_eq!(col.find("other.mp3", 0).map(|e| e.title.as_str()), Some("Other"));
    }
}
