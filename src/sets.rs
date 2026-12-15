//! Your sets in Mixxx: every set dubplate copied to a folder or put on a stick, in one
//! iTunes-style XML file that Mixxx shows in its sidebar (right-click iTunes → Choose Library…,
//! once). Its playlists name your own files, not the copies, so Mixxx plays them with the cues
//! and grids it already has, also when the stick is unplugged. Nothing is written into Mixxx.

use crate::paths::{self, join};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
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
    join(&paths::app_dir(), "sets.json")
}

/// the file to choose in Mixxx
pub fn xml_file() -> String {
    join(&paths::app_dir(), "dubplate sets for Mixxx.xml")
}

/// the saved sets; None when there's no file yet. A file that can't be read is an error, never
/// taken for "none yet" (that would write over the sets in it)
fn load() -> Result<Option<Vec<Set>>, String> {
    let f = file();
    if !paths::exists(&f) {
        return Ok(None);
    }
    let text = std::fs::read_to_string(&f).map_err(|e| format!("Couldn't read {f} ({e})."))?;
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
    paths::write_atomic(&file(), &serde_json::to_vec(sets).unwrap_or_default())?;
    paths::write_atomic(&xml_file(), itunes_xml(sets).as_bytes())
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
    let rows: Vec<Value> = sets
        .iter()
        .map(|s| {
            let gone = s.songs.iter().filter(|x| !paths::isfile(&x.path)).count();
            json!({"name": s.name, "dest": s.dest, "at": s.at, "songs": s.songs.len(), "gone": gone})
        })
        .collect();
    json!({"file": xml_file(), "sets": rows, "error": error})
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
    fn itunes_xml_lists_each_file_once_and_escapes() {
        let song = |p: &str, t: &str| SetSong { path: p.into(), artist: "A & B".into(), title: t.into(), album: String::new() };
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
