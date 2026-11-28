//! Playlist files written next to copied songs: .m3u8 (any app), a Traktor .nml, or a rekordbox
//! collection .xml. Each lists the songs where they were copied to, in the list's order.

use crate::paths::{self, join};
use crate::traktor::{xml_attr, Song};
use std::collections::HashMap;
use std::io::Write;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    M3u,
    Traktor,
    Rekordbox,
}

impl Format {
    pub fn parse(s: &str) -> Option<Format> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "m3u" | "m3u8" => Some(Format::M3u),
            "traktor" | "nml" => Some(Format::Traktor),
            "rekordbox" | "xml" => Some(Format::Rekordbox),
            _ => None,
        }
    }
}

/// write the playlist into `dest` without replacing anything: "playlist.m3u8" (or "NAME.nml",
/// "NAME.xml"), then " (2)" and so on. -> the file written
pub fn write(dest: &str, name: &str, songs: &[Song], fmt: Format) -> std::io::Result<String> {
    let name = if name.trim().is_empty() { "playlist" } else { name.trim() };
    let (stem, ext, body) = match fmt {
        Format::M3u => ("playlist".to_string(), "m3u8", m3u(dest, songs)),
        Format::Traktor => (crate::copy::safe(name), "nml", crate::traktor::playlist_nml(name, songs, crate::traktor::mac_startup_disk().as_deref())),
        Format::Rekordbox => (crate::copy::safe(name), "xml", rekordbox_xml(name, songs)),
    };
    let mut k = 1;
    loop {
        let file = if k == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({k}).{ext}") };
        let path = join(dest, &file);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(paths::longp(&path)) {
            Ok(mut f) => {
                f.write_all(body.as_bytes())?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && k < 1000 => k += 1,
            Err(e) => return Err(e),
        }
    }
}

fn m3u(dest: &str, songs: &[Song]) -> String {
    let mut o = String::from("#EXTM3U\n");
    for s in songs {
        o.push_str(&paths::relpath(&s.path, dest));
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

/// the songs copied (src, where it went), with each source's artist / title / album where known
/// (otherwise from its file name), for a playlist file
pub fn songs(pairs: &[(String, String)], meta: &HashMap<String, [String; 3]>) -> Vec<Song> {
    pairs
        .iter()
        .map(|(src, dst)| {
            let [artist, title, album] = meta.get(src).cloned().unwrap_or_default();
            let title = if title.is_empty() { paths::splitext(paths::basename(dst)).0.to_string() } else { title };
            Song { path: dst.clone(), artist, title, album, size: std::fs::metadata(paths::longp(dst)).map_or(0, |m| m.len()) }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(path: &str, artist: &str, title: &str) -> Song {
        Song { path: path.into(), artist: artist.into(), title: title.into(), album: "Al & Co".into(), size: 5000 }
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
        let a = write(&d, "Fri", &songs, Format::Traktor).unwrap();
        let b = write(&d, "Fri", &songs, Format::Traktor).unwrap();
        assert!(a.ends_with("Fri.nml") && b.ends_with("Fri (2).nml"));
        let m = write(&d, "Fri", &songs, Format::M3u).unwrap();
        assert_eq!(std::fs::read_to_string(m).unwrap(), "#EXTM3U\nx.mp3\n");
        assert!(write(&d, "Fri", &songs, Format::Rekordbox).unwrap().ends_with("Fri.xml"));
    }
}
