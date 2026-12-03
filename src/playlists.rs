//! Playlist files written next to copied songs: .m3u8 (any app), a Traktor .nml, a Mixxx .m3u8,
//! a rekordbox collection .xml or a VirtualDJ list (.vdjfolder). Each lists the songs where they were copied to, in the list's
//! order.
//!
//! The plain .m3u8 names each song relative to itself, so it works from any computer that opens
//! the folder. Traktor, Mixxx, rekordbox and VirtualDJ get full paths, as the computer they run on sees them:
//! songs in the Traktor collection or Mixxx library are listed where that app has them (so their
//! grids and cues come along), songs in the music folder where the DJ computer has that folder
//! (Settings → DJ apps), and anything else where it is here.

use crate::paths::{self, join};
use crate::traktor::{plain_path, xml_attr, Collection, Song};
use std::collections::HashMap;
use std::io::Write;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    M3u,
    Traktor,
    /// a .m3u8 with full paths, for Mixxx's Import Playlist
    Mixxx,
    Rekordbox,
    /// a .vdjfolder: a list in VirtualDJ's MyLists folder
    VirtualDJ,
}

impl Format {
    pub fn parse(s: &str) -> Option<Format> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "m3u" | "m3u8" => Some(Format::M3u),
            "traktor" | "nml" => Some(Format::Traktor),
            "mixxx" => Some(Format::Mixxx),
            "rekordbox" | "xml" => Some(Format::Rekordbox),
            "virtualdj" | "vdj" | "vdjfolder" => Some(Format::VirtualDJ),
            _ => None,
        }
    }
}

/// how the computer with Traktor, Mixxx or rekordbox finds the songs
#[derive(Default)]
pub struct There {
    /// this computer's music folder
    pub music: String,
    /// the same folder on the DJ computer ("D:\\", "/Volumes/Music"): Settings → DJ apps;
    /// None = the DJ app runs here
    pub at: Option<String>,
    /// the Traktor collection, or the Mixxx or rekordbox library, for a playlist for that app: it names the songs
    /// the app has the way the app does
    pub app: Option<Arc<Collection>>,
}

impl There {
    /// from the settings, for a playlist of this kind
    pub fn load(music: &str, fmt: Format) -> There {
        There {
            music: music.to_string(),
            at: crate::discover::setting_str("dj_music"),
            app: match fmt {
                Format::Traktor => crate::traktor::collection().ok().flatten(),
                Format::Mixxx => crate::mixxx::collection().ok().flatten(),
                Format::Rekordbox => crate::rekordbox_app::collection().ok().flatten(),
                Format::VirtualDJ => crate::virtualdj::collection().ok().flatten(),
                _ => None,
            },
        }
    }

    /// `path` as the DJ computer has it, when it's inside the music folder
    fn moved(&self, path: &str) -> Option<String> {
        let at = self.at.as_deref()?;
        let rest = under(path, &self.music)?;
        let sep = if mac_path(at) { "/" } else { "\\" };
        Some(format!("{}{sep}{}", at.trim_end_matches(['/', '\\']), rest.replace('/', sep)))
    }

    /// the DJ computer is a Mac (its paths start with /)
    fn mac(&self) -> bool {
        self.at.as_deref().map_or(cfg!(target_os = "macos"), mac_path)
    }
}

/// /Volumes/Music, not //server/Music
fn mac_path(p: &str) -> bool {
    p.starts_with('/') && !p.starts_with("//")
}

/// what's left of `path` inside `folder` ("Sets/Fri/x.mp3"), if it's in there; a Windows folder
/// matches whatever the case
fn under(path: &str, folder: &str) -> Option<String> {
    let (p, f) = (plain_path(path), plain_path(folder));
    let f = f.trim_end_matches('/');
    let head = p.get(..f.len())?;
    let windows = f.starts_with("//") || f.as_bytes().get(1) == Some(&b':');
    let same = if windows { head.eq_ignore_ascii_case(f) } else { head == f };
    let rest = p[f.len()..].strip_prefix('/')?;
    (same && !f.is_empty() && !rest.is_empty()).then(|| rest.to_string())
}

/// a full path Traktor or rekordbox can open, on some computer: a drive (D:\…), a network folder
/// (\\server\…), or a Mac's /… — neither runs on Linux, so a Linux path can't work anywhere
fn usable(path: &str, mac: bool) -> bool {
    let p = plain_path(path);
    let b = p.as_bytes();
    (b.len() > 2 && b[1] == b':' && b[0].is_ascii_alphabetic()) || p.starts_with("//") || (mac && p.starts_with('/'))
}

/// the folder for "On the DJ computer, your music folder is at" (Settings → DJ apps), tidied:
/// a drive (D: or D:\Music), a network folder (\\server\Music) or a Mac folder (/Volumes/Music)
pub fn dj_folder(s: &str) -> Result<String, String> {
    let s = s.trim();
    let t = s.trim_end_matches(['/', '\\']);
    let b = s.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() && (b.len() == 2 || b[2] == b'\\' || b[2] == b'/') {
        // as Traktor writes it: D:\Music
        let t = format!("{}{}", t[..1].to_ascii_uppercase(), t[1..].replace('/', "\\"));
        Ok(if t.len() == 2 { format!("{t}\\") } else { t })
    } else if (s.starts_with(r"\\") || s.starts_with("//")) && t.len() > 2 {
        Ok(t.replace('/', "\\"))
    } else if mac_path(s) {
        Ok(if t.is_empty() { "/".to_string() } else { t.to_string() })
    } else {
        Err("Write the folder as the DJ computer shows it: the drive the shared folder is mapped to, like D:\\ (or D:\\Music), or on a Mac /Volumes/Music.".into())
    }
}

/// point each song where the DJ computer finds it (see the top of this file) -> the songs that
/// stay at a path the DJ computer doesn't have
pub fn place(songs: &mut [Song], fmt: Format, there: &There) -> Vec<String> {
    let mut away = Vec::new();
    if fmt == Format::M3u {
        return away; // relative paths
    }
    for s in songs.iter_mut() {
        // the app's own file (with its grid and cues) when the set goes into the library, or
        // the app is elsewhere; a set copied out for it here (a stick for another laptop) names
        // its copies
        let own = there
            .app
            .as_ref()
            .filter(|_| matches!(fmt, Format::Traktor | Format::Mixxx | Format::Rekordbox | Format::VirtualDJ) && (there.at.is_some() || under(&s.path, &there.music).is_some()));
        // a converted copy has another size than the library file the app knows
        let size = std::fs::metadata(paths::longp(&s.src)).map_or(s.size, |m| m.len());
        let found = own.and_then(|c| c.find_listed(&s.src, size));
        if let Some(e) = found.filter(|_| fmt == Format::Traktor) {
            s.loc = Some(e.loc.clone());
        } else if let Some(e) = found.filter(|e| there.at.is_none() || usable(&e.path, there.mac())) {
            // Mixxx, rekordbox and VirtualDJ: the file as the library names it (a library read here, while the
            // app runs on the DJ computer, names files that computer doesn't have: the next branch then)
            s.path = e.path.clone();
        } else if let Some(p) = there.moved(&s.path) {
            s.path = p;
        } else if there.at.is_some() || (fmt != Format::Mixxx && !usable(&s.path, cfg!(target_os = "macos"))) {
            // Mixxx also runs on Linux: with no DJ computer set, a path here is one it can open
            away.push(s.path.clone());
        }
    }
    away
}

/// a playlist file written
pub struct Written {
    pub file: String,
    /// songs listed at a path only this computer has: Traktor or rekordbox won't find them
    pub away: Vec<String>,
}

/// write the playlist into `dest` without replacing anything: "playlist.m3u8" (or "NAME.nml",
/// "NAME.xml"), then " (2)" and so on. `music` is this computer's music folder.
pub fn write(dest: &str, name: &str, songs: Vec<Song>, fmt: Format, music: &str) -> std::io::Result<Written> {
    write_to(dest, name, songs, fmt, &There::load(music, fmt))
}

fn write_to(dest: &str, name: &str, songs: Vec<Song>, fmt: Format, there: &There) -> std::io::Result<Written> {
    let (stem, ext, body, away) = render(dest, name, songs, fmt, there);
    let mut k = 1;
    loop {
        let file = if k == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({k}).{ext}") };
        let path = join(dest, &file);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(paths::longp(&path)) {
            Ok(mut f) => {
                f.write_all(body.as_bytes())?;
                return Ok(Written { file: path, away });
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && k < 1000 => k += 1,
            Err(e) => return Err(e),
        }
    }
}

/// a playlist to download rather than write here ("NAME.nml" and its text), and the songs it lists
/// at a path only this computer has. Not `Format::M3u`, whose paths are relative to its folder.
pub fn download(name: &str, songs: Vec<Song>, fmt: Format, music: &str) -> (String, String, Vec<String>) {
    let (stem, ext, body, away) = render("", name, songs, fmt, &There::load(music, fmt));
    (format!("{stem}.{ext}"), body, away)
}

/// a playlist's file name (without " (2)" or the extension), extension and text, and the songs
/// listed at a path only this computer has
fn render(dest: &str, name: &str, mut songs: Vec<Song>, fmt: Format, there: &There) -> (String, &'static str, String, Vec<String>) {
    let away = place(&mut songs, fmt, there);
    let songs = &songs[..];
    let name = if name.trim().is_empty() { "playlist" } else { name.trim() };
    let (stem, ext, body) = match fmt {
        Format::M3u => ("playlist".to_string(), "m3u8", m3u(dest, songs)),
        Format::Traktor => {
            // paths moved to a Mac name its startup disk "Macintosh HD", as Traktor does
            let disk = crate::traktor::mac_startup_disk().or_else(|| there.mac().then(|| "Macintosh HD".to_string()));
            (crate::copy::safe(name), "nml", crate::traktor::playlist_nml(name, songs, disk.as_deref()))
        }
        // Mixxx's Import Playlist names the playlist after the file
        Format::Mixxx => (crate::copy::safe(name), "m3u8", mixxx_m3u(songs)),
        Format::Rekordbox => (crate::copy::safe(name), "xml", rekordbox_xml(name, songs)),
        // VirtualDJ names the list after the file
        Format::VirtualDJ => (crate::copy::safe(name), "vdjfolder", vdjfolder(songs)),
    };
    (stem, ext, body, away)
}

fn m3u(dest: &str, songs: &[Song]) -> String {
    let mut o = String::from("#EXTM3U\n");
    for s in songs {
        o.push_str(&paths::relpath(&s.path, dest));
        o.push('\n');
    }
    o
}

/// a playlist for Mixxx: full paths, so it finds the songs it has already (with their grids and
/// cues), each with its "Artist - Title"
fn mixxx_m3u(songs: &[Song]) -> String {
    let line = |t: &str| t.replace(['\r', '\n'], " ");
    let mut o = String::from("#EXTM3U\n");
    for s in songs {
        if !s.artist.is_empty() && !s.title.is_empty() {
            o.push_str(&format!("#EXTINF:-1,{} - {}\n", line(&s.artist), line(&s.title)));
        }
        o.push_str(&line(&plain_path(&s.path)));
        o.push('\n');
    }
    o
}

/// file://localhost/… as rekordbox writes it: UTF-8, everything but letters, digits and - . _ ~ / :
/// percent-encoded
pub fn file_url(path: &str) -> String {
    let p = crate::traktor::plain_path(path);
    let mut o = String::from("file://localhost");
    if !p.starts_with('/') {
        o.push('/'); // E:/Music → /E:/Music
    }
    for b in p.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/:".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

fn kind(path: &str) -> &'static str {
    match paths::splitext(path).1.to_ascii_lowercase().as_str() {
        ".mp3" => "MP3 File",
        ".m4a" | ".aac" | ".mp4" => "M4A File",
        ".wav" => "WAV File",
        ".aif" | ".aiff" => "AIFF File",
        ".flac" => "FLAC File",
        _ => "",
    }
}

/// a rekordbox collection file: in rekordbox, Preferences → Advanced → rekordbox xml points at it,
/// then the playlist shows under rekordbox xml in the tree and can be dragged into your playlists
pub fn rekordbox_xml(name: &str, songs: &[Song]) -> String {
    use std::fmt::Write;
    let mut o = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<DJ_PLAYLISTS Version=\"1.0.0\">\n  <PRODUCT Name=\"dubplate\" Version=\"{}\" Company=\"\"/>\n",
        env!("CARGO_PKG_VERSION")
    );
    // each file once in the collection; the playlist may list one twice
    let mut ids: Vec<usize> = Vec::new();
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut tracks = String::new();
    for s in songs {
        let url = file_url(&s.path);
        let next = seen.len() + 1;
        let id = *seen.entry(url.clone()).or_insert_with(|| {
            let _ = writeln!(
                tracks,
                "    <TRACK TrackID=\"{next}\" Name=\"{}\" Artist=\"{}\" Album=\"{}\" Kind=\"{}\" Size=\"{}\" Location=\"{}\"/>",
                xml_attr(&s.title),
                xml_attr(&s.artist),
                xml_attr(&s.album),
                kind(&s.path),
                s.size,
                xml_attr(&url)
            );
            next
        });
        ids.push(id);
    }
    let _ = write!(
        o,
        "  <COLLECTION Entries=\"{}\">\n{tracks}  </COLLECTION>\n  <PLAYLISTS>\n    <NODE Type=\"0\" Name=\"ROOT\" Count=\"1\">\n      <NODE Name=\"{}\" Type=\"1\" KeyType=\"0\" Entries=\"{}\">\n",
        seen.len(),
        xml_attr(name),
        ids.len()
    );
    for id in ids {
        let _ = writeln!(o, "        <TRACK Key=\"{id}\"/>");
    }
    o.push_str("      </NODE>\n    </NODE>\n  </PLAYLISTS>\n</DJ_PLAYLISTS>\n");
    o
}

/// a VirtualDJ list, in the list's order: in VirtualDJ's MyLists folder it shows as a list (and
/// opens from anywhere in its browser); each song's size helps it find the songs it has
pub fn vdjfolder(songs: &[Song]) -> String {
    use std::fmt::Write;
    let mut o = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<VirtualFolder noDuplicates=\"no\" ordered=\"yes\">\n");
    for (i, s) in songs.iter().enumerate() {
        let _ = write!(o, " <song path=\"{}\"", xml_attr(&s.path));
        if s.size > 0 {
            let _ = write!(o, " size=\"{}\"", s.size);
        }
        for (a, v) in [("artist", &s.artist), ("title", &s.title)] {
            if !v.is_empty() {
                let _ = write!(o, " {a}=\"{}\"", xml_attr(v));
            }
        }
        let _ = writeln!(o, " idx=\"{i}\" />");
    }
    o.push_str("</VirtualFolder>\n");
    o
}

/// the songs copied (src, where it went), with each source's artist / title / album where known
/// (otherwise from its file name), for a playlist file
pub fn songs(pairs: &[(String, String)], meta: &HashMap<String, [String; 3]>) -> Vec<Song> {
    pairs
        .iter()
        .map(|(src, dst)| {
            let [artist, title, album] = meta.get(src).cloned().unwrap_or_default();
            let title = if title.is_empty() { paths::splitext(paths::basename(dst)).0.to_string() } else { title };
            let size = std::fs::metadata(paths::longp(dst)).map_or(0, |m| m.len());
            Song { path: dst.clone(), src: src.clone(), artist, title, album, size, loc: None }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(path: &str, artist: &str, title: &str) -> Song {
        Song { path: path.into(), src: path.into(), artist: artist.into(), title: title.into(), album: "Al & Co".into(), size: 5000, loc: None }
    }

    #[test]
    fn traktor_playlist_reads_back() {
        let songs = [
            song("E:\\Sets\\Fri\\001 - a.mp3", "A <x>", "One \"1\""),
            song("E:\\Sets\\Fri\\002 - b.flac", "B", "Two"),
            song("E:\\Sets\\Fri\\001 - a.mp3", "A <x>", "One \"1\""),
        ];
        let text = crate::traktor::playlist_nml("Fri & Sat", &songs, None);
        let nml = crate::traktor::parse(&text).unwrap();
        assert_eq!(nml.entries.len(), 2);
        let rows = crate::traktor::playlist_rows(&nml, None).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].path, "E:/Sets/Fri/001 - a.mp3");
        assert_eq!((rows[0].artist.as_str(), rows[0].title.as_str(), rows[0].album.as_str()), ("A <x>", "One \"1\"", "Al & Co"));
        assert_eq!(nml.playlists[0].name, "Fri & Sat");
        // dubplate's Traktor lookup finds them by name and size
        let c = crate::traktor::Collection::new(nml);
        assert!(c.find("/home/me/001 - a.mp3", 5000).is_some());
        assert!(c.has("/x/other.mp3", 1, "b", "TWO"));
        assert!(!c.has("/x/other.mp3", 1, "b", "three"));
    }

    #[test]
    fn traktor_locations() {
        use crate::traktor::location;
        let l = |p, d| location(p, d);
        assert_eq!(l("C:\\Users\\me\\x.mp3", None), ("C:".into(), "/:Users/:me/:".into(), "x.mp3".into()));
        assert_eq!(l("\\\\?\\D:\\x.mp3", None), ("D:".into(), "/:".into(), "x.mp3".into()));
        assert_eq!(l("/Users/me/x.mp3", Some("Macintosh HD")), ("Macintosh HD".into(), "/:Users/:me/:".into(), "x.mp3".into()));
        assert_eq!(l("/Volumes/DJ STICK/Set/x.mp3", Some("Macintosh HD")), ("DJ STICK".into(), "/:Set/:".into(), "x.mp3".into()));
        // a Mac path read back the way Traktor's own keys are
        let (v, d, f) = l("/Volumes/DJ/a b.mp3", Some("HD"));
        let text = crate::traktor::playlist_nml("p", &[song("/Volumes/DJ/a b.mp3", "a", "b")], Some("HD"));
        assert!(text.contains(&format!("KEY=\"{v}{d}{f}\"")));
    }

    #[test]
    fn rekordbox_xml_parses() {
        let songs = [song("E:\\Sets\\a b#1.mp3", "A", "One"), song("/home/me/é.flac", "B", "Two"), song("E:\\Sets\\a b#1.mp3", "A", "One")];
        let text = rekordbox_xml("Set <1>", &songs);
        let doc = roxmltree::Document::parse(&text).unwrap();
        let tracks: Vec<_> = doc.descendants().filter(|n| n.has_tag_name("TRACK") && n.attribute("TrackID").is_some()).collect();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].attribute("Location"), Some("file://localhost/E:/Sets/a%20b%231.mp3"));
        assert_eq!(tracks[1].attribute("Location"), Some("file://localhost/home/me/%C3%A9.flac"));
        assert_eq!(tracks[1].attribute("Kind"), Some("FLAC File"));
        let keys: Vec<_> = doc.descendants().filter_map(|n| n.attribute("Key")).collect();
        assert_eq!(keys, ["1", "2", "1"]);
        assert!(doc.descendants().any(|n| n.attribute("Name") == Some("Set <1>")));
    }

    #[test]
    fn writes_without_replacing() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().to_string_lossy().into_owned();
        let songs = [song(&join(&d, "x.mp3"), "a", "b")];
        let w = |f| write_to(&d, "Fri", songs.to_vec(), f, &There::default()).unwrap().file;
        let (a, b) = (w(Format::Traktor), w(Format::Traktor));
        assert!(a.ends_with("Fri.nml") && b.ends_with("Fri (2).nml"));
        assert_eq!(std::fs::read_to_string(w(Format::M3u)).unwrap(), "#EXTM3U\nx.mp3\n");
        assert!(w(Format::Rekordbox).ends_with("Fri.xml"));
        let m = w(Format::Mixxx);
        assert!(m.ends_with("Fri.m3u8"), "{m}");
        assert_eq!(std::fs::read_to_string(m).unwrap(), format!("#EXTM3U\n#EXTINF:-1,a - b\n{}\n", plain_path(&join(&d, "x.mp3"))));
    }

    /// a Mixxx playlist names the songs Mixxx has as its library does, the others where the DJ
    /// computer finds them; and Mixxx runs on Linux, so with no DJ computer a path here is fine
    #[test]
    fn mixxx_playlist() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("mixxxdb.sqlite");
        let db = rusqlite::Connection::open(&f).unwrap();
        db.execute_batch(
            "CREATE TABLE track_locations (id INTEGER PRIMARY KEY, location TEXT, filesize INTEGER, fs_deleted INTEGER);
             CREATE TABLE library (id INTEGER PRIMARY KEY, artist TEXT, title TEXT, album TEXT, location INTEGER, bpm REAL, key_id INTEGER, beats BLOB, beats_version TEXT, samplerate INTEGER, mixxx_deleted INTEGER, genre TEXT, comment TEXT, rating INTEGER, color INTEGER);
             CREATE TABLE cues (id INTEGER PRIMARY KEY, track_id INTEGER, type INTEGER, position REAL, length REAL, hotcue INTEGER, label TEXT, color INTEGER);
             CREATE TABLE Playlists (id INTEGER PRIMARY KEY, name TEXT, position INTEGER, hidden INTEGER);
             CREATE TABLE PlaylistTracks (id INTEGER PRIMARY KEY, playlist_id INTEGER, track_id INTEGER, position INTEGER);
             CREATE TABLE crates (id INTEGER PRIMARY KEY, name TEXT);
             CREATE TABLE crate_tracks (crate_id INTEGER, track_id INTEGER);
             INSERT INTO track_locations VALUES (1, 'D:/A/a.mp3', 5000, 0), (2, '/home/me/Music/A/a.mp3', 5000, 0);
             INSERT INTO library VALUES (1, 'A', 'One', '', 1, 0, 0, NULL, NULL, 44100, 0, NULL, NULL, NULL, NULL);",
        )
        .unwrap();
        let pc = Arc::new(Collection::new(crate::mixxx::load(&f.to_string_lossy()).unwrap()));
        let copied = |dst: &str, src: &str| Song { src: src.into(), ..song(dst, "x", "y") };
        let set = vec![
            copied("/home/me/Music/Sets/Fri/001 - a.mp3", "/home/me/Music/A/a.mp3"), // in Mixxx
            copied("/home/me/Music/Sets/Fri/002 - b.flac", "/home/me/Music/B/b.flac"), // only in the music folder
            copied("/srv/other/c.mp3", "/srv/other/c.mp3"), // outside it
        ];
        // Mixxx on a PC with the music share as D:
        let there = There { music: "/home/me/Music".into(), at: Some("D:\\".into()), app: Some(pc.clone()) };
        let mut songs = set.clone();
        assert_eq!(place(&mut songs, Format::Mixxx, &there), ["/srv/other/c.mp3"]);
        assert_eq!((songs[0].path.as_str(), songs[1].path.as_str()), ("D:/A/a.mp3", "D:\\Sets\\Fri\\002 - b.flac"));
        let text = mixxx_m3u(&songs);
        assert!(text.starts_with("#EXTM3U\n#EXTINF:-1,x - y\nD:/A/a.mp3\n#EXTINF:-1,x - y\nD:/Sets/Fri/002 - b.flac\n"), "{text}");
        assert_eq!(crate::lists::read_m3u(&text)[1].path, "D:/Sets/Fri/002 - b.flac");

        // Mixxx here: the library's own file for the one it has, everything else as it is
        db.execute_batch("UPDATE library SET location = 2").unwrap();
        let here_lib = Arc::new(Collection::new(crate::mixxx::load(&f.to_string_lossy()).unwrap()));
        let here = There { music: "/home/me/Music".into(), at: None, app: Some(here_lib) };
        let mut songs = set.clone();
        assert!(place(&mut songs, Format::Mixxx, &here).is_empty());
        assert_eq!(songs.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(), ["/home/me/Music/A/a.mp3", set[1].path.as_str(), set[2].path.as_str()]);
        // a library read here while Mixxx is on the PC: its Linux paths aren't the PC's
        let odd = There { at: Some("D:\\".into()), ..here };
        let mut songs = set[..1].to_vec();
        assert!(place(&mut songs, Format::Mixxx, &odd).is_empty());
        assert_eq!(songs[0].path, "D:\\Sets\\Fri\\001 - a.mp3");
    }

    /// the bug: dubplate on a Linux server, Traktor on a PC with the music share as D:. The
    /// playlist named /home/… paths and Traktor imported it empty.
    #[test]
    fn songs_are_named_where_the_dj_computer_has_them() {
        let nml = r#"<NML VERSION="19"><COLLECTION ENTRIES="1">
<ENTRY TITLE="One" ARTIST="A"><LOCATION DIR="/:A/:" FILE="a.mp3" VOLUME="D:" VOLUMEID="5e2a"></LOCATION><INFO FILESIZE="5"></INFO></ENTRY>
</COLLECTION></NML>"#;
        let there = There {
            music: "/home/me/Music/".into(),
            at: Some("D:\\".into()),
            app: Some(Arc::new(Collection::new(crate::traktor::parse(nml).unwrap()))),
        };
        let copied = |dst: &str, src: &str| Song { src: src.into(), ..song(dst, "x", "y") };
        let set = vec![
            copied("/home/me/Music/Sets/Fri/001 - a.mp3", "/home/me/Music/A/a.mp3"), // in Traktor
            copied("/home/me/Music/Sets/Fri/002 - b é.flac", "/home/me/Music/B/b é.flac"), // only in the music folder
            copied("/srv/other/c.mp3", "/srv/other/c.mp3"), // outside it: nothing to go by
            copied("/home/me/Musicals/d.mp3", "/home/me/Musicals/d.mp3"), // a folder that only starts the same
        ];
        let mut songs = set.clone();
        let away = place(&mut songs, Format::Traktor, &there);
        assert_eq!(away, ["/srv/other/c.mp3", "/home/me/Musicals/d.mp3"]);
        let text = crate::traktor::playlist_nml("Fri", &songs, None);
        let back = crate::traktor::parse(&text).unwrap();
        let first = &back.entries["D:/:A/:a.mp3"]; // Traktor's own file, so its grid and cues come along
        assert_eq!(first.loc.volume_id, "5e2a");
        assert_eq!(back.entries["D:/:Sets/:Fri/:002 - b é.flac"].path, "D:/Sets/Fri/002 - b é.flac");
        assert_eq!(back.playlists[0].keys[..2], ["D:/:A/:a.mp3", "D:/:Sets/:Fri/:002 - b é.flac"]);

        // rekordbox (the collection standing in for its library): a song it has at its own file,
        // so the import is that song with its grid and cues; the others as copies, at D:
        let mut songs = set.clone();
        assert_eq!(place(&mut songs, Format::Rekordbox, &there).len(), 2);
        let xml = rekordbox_xml("Fri", &songs);
        assert!(xml.contains("Location=\"file://localhost/D:/A/a.mp3\""), "{xml}");
        assert!(xml.contains("Location=\"file://localhost/D:/Sets/Fri/002%20-%20b%20%C3%A9.flac\""));

        // the .m3u8 stays relative
        let mut songs = set.clone();
        assert!(place(&mut songs, Format::M3u, &there).is_empty());
        assert_eq!(songs[0].path, set[0].path);

        // a Mac with the share mounted: the volume is the share's name
        let mac = There { music: "/home/me/Music".into(), at: Some("/Volumes/Music".into()), app: None };
        let mut songs = set[1..2].to_vec();
        assert!(place(&mut songs, Format::Traktor, &mac).is_empty() && mac.mac());
        assert_eq!(songs[0].path, "/Volumes/Music/Sets/Fri/002 - b é.flac");
        let text = crate::traktor::playlist_nml("Fri", &songs, Some("Macintosh HD"));
        assert!(text.contains("DIR=\"/:Sets/:Fri/:\" FILE=\"002 - b é.flac\" VOLUME=\"Music\""), "{text}");

        // nothing set (Traktor runs here): Linux paths are reported, and a set copied out of the
        // music folder (a stick for another laptop) names its copies, even of Traktor's songs
        let here = There { music: "/home/me/Music".into(), at: None, app: there.app.clone() };
        let mut songs = set.clone();
        if !cfg!(target_os = "macos") {
            assert_eq!(place(&mut songs, Format::Traktor, &here).len(), 3); // the first is Traktor's
        }
        let mut stick = vec![Song { src: "/home/me/Music/A/a.mp3".into(), ..song("E:\\Gig\\001 - a.mp3", "x", "y") }];
        assert!(place(&mut stick, Format::Traktor, &here).is_empty());
        assert!(stick[0].loc.is_none() && stick[0].path == "E:\\Gig\\001 - a.mp3");
        // with the DJ computer elsewhere, a drive path here isn't one there; a song its rekordbox
        // has is named at its own file there
        let bare = There { music: "/home/me/Music/".into(), at: Some("D:\\".into()), app: None };
        assert_eq!(place(&mut stick.clone(), Format::Rekordbox, &bare), ["E:\\Gig\\001 - a.mp3"]);
        assert!(place(&mut stick, Format::Rekordbox, &there).is_empty());
        assert_eq!(stick[0].path, "D:/A/a.mp3");
    }

    #[test]
    fn music_folder_on_the_dj_computer() {
        assert_eq!(under("\\\\?\\UNC\\SERVER\\music\\A\\x.mp3", "\\\\server\\Music").as_deref(), Some("A/x.mp3"));
        assert_eq!(under("C:\\Music\\x.mp3", "c:/music/").as_deref(), Some("x.mp3"));
        assert_eq!(under("/home/me/music/x.mp3", "/home/me/Music"), None); // Linux minds the case
        assert_eq!(under("/home/me/Music", "/home/me/Music"), None);
        let ok = |s: &str| dj_folder(s).unwrap();
        assert_eq!(ok("D:"), "D:\\");
        assert_eq!(ok(" D:\\ "), "D:\\");
        assert_eq!(ok("d:/Music/"), "D:\\Music");
        assert_eq!(ok("\\\\192.168.0.26\\Music\\"), "\\\\192.168.0.26\\Music");
        assert_eq!(ok("//nas/Music/"), "\\\\nas\\Music"); // a network folder, not a Mac's
        assert_eq!(ok("/Volumes/Music/"), "/Volumes/Music");
        for bad in ["", "Music", "D:x", "\\\\", "//", "~/Music"] {
            assert!(dj_folder(bad).is_err(), "{bad}");
        }
        let t = There { music: "/m".into(), at: Some("\\\\nas\\Music".into()), app: None };
        assert_eq!(t.moved("/m/A/x.mp3").as_deref(), Some("\\\\nas\\Music\\A\\x.mp3"));
    }
}
