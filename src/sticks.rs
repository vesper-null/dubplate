//! USB sticks: which ones are plugged in, and what's on them (a rekordbox library's playlists, or
//! plain set folders), for the Sticks view. Also a folder's songs, for making a playlist or a set
//! straight from a folder.

use crate::paths;
use serde::Serialize;
use std::path::Path;

#[derive(Serialize, Debug)]
pub struct Stick {
    pub name: String,
    pub path: String,
    pub free: String,
    pub total: String,
    /// free space in bytes (0 when unknown), for "will it fit"
    pub free_bytes: u64,
    /// the stick's size (0: not known)
    pub total_bytes: u64,
    /// it has a rekordbox library (PIONEER/rekordbox)
    pub rekordbox: bool,
    /// the library's playlists ("Folder / Name"), in the stick's order
    pub playlists: Vec<StickPlaylist>,
    /// songs in the library
    pub tracks: usize,
    /// folders at the top of the stick with songs in them (plain sets)
    pub sets: Vec<SetFolder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// its Engine DJ library: the versions it's for when dubplate made it ("Engine DJ 4.1 or
    /// newer"), "other" when something else did, "" when it has none
    pub engine: String,
    /// the schema of the one dubplate made ("3.0.0"), for the page's choice
    pub engine_schema: String,
    /// its file system and partition map, when it's a drive (not a folder used as a stick)
    pub format: Option<crate::decks::Format>,
    /// when the decks in Settings → Sticks → My decks won't read it (or, with none chosen,
    /// some decks won't)
    pub warning: Option<crate::decks::Warning>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct StickPlaylist {
    /// its id in the stick's export.pdb, for [`playlist_songs`]
    pub id: u32,
    pub name: String,
    pub songs: usize,
}

#[derive(Serialize, Debug)]
pub struct SetFolder {
    pub name: String,
    pub path: String,
    pub songs: usize,
}

/// where USB sticks are on this computer: drive letters other than the system drive (Windows),
/// mounted drives under /media and /run/media (Linux; in Docker the folder DUBPLATE_STICKS), /Volumes (Mac)
pub fn plugged_in() -> Vec<String> {
    #[cfg(windows)]
    {
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()).to_ascii_uppercase();
        let bits = crate::server::logical_drives();
        ('C'..='Z')
            .filter(|d| bits & (1 << (*d as u32 - 'A' as u32)) != 0)
            .map(|d| format!("{d}:\\"))
            .filter(|d| !d.starts_with(&system))
            // removable or fixed (USB SSDs show as fixed); not network, CD or RAM drives
            .filter(|d| matches!(drive_type(d), 2 | 3))
            .collect()
    }
    #[cfg(target_os = "macos")]
    {
        let root = std::fs::canonicalize("/").ok();
        let mut v: Vec<String> = std::fs::read_dir("/Volumes")
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir() && std::fs::canonicalize(e.path()).ok() != root)
            .map(|e| e.path().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::unix::fs::MetadataExt;
        let user = std::env::var("USER").unwrap_or_default();
        let mut bases = vec!["/media".to_string()];
        if !user.is_empty() {
            bases.push(format!("/media/{user}"));
            bases.push(format!("/run/media/{user}"));
        }
        // in Docker: only the folder passed in, where the server's sticks appear
        if let Some(d) = crate::docker::sticks_folder() {
            bases = vec![d];
        }
        let mut v = Vec::new();
        for base in bases {
            let Ok(bm) = std::fs::metadata(&base) else { continue };
            for e in std::fs::read_dir(&base).into_iter().flatten().flatten() {
                let p = e.path();
                // a mounted drive is on another device than the folder it's mounted in
                if std::fs::metadata(&p).is_ok_and(|m| m.is_dir() && m.dev() != bm.dev()) {
                    let s = p.to_string_lossy().into_owned();
                    if !v.contains(&s) {
                        v.push(s);
                    }
                }
            }
        }
        v.sort();
        v
    }
}

#[cfg(windows)]
fn drive_type(root: &str) -> u32 {
    use std::os::windows::ffi::OsStrExt;
    let w: Vec<u16> = std::ffi::OsStr::new(root).encode_wide().chain([0]).collect();
    unsafe { GetDriveTypeW(w.as_ptr()) }
}

/// the stick's name: its volume label on Windows, else its folder's name
pub(crate) fn label(path: &str) -> String {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let w: Vec<u16> = std::ffi::OsStr::new(path).encode_wide().chain([0]).collect();
        let mut name = [0u16; 261];
        let ok = unsafe {
            GetVolumeInformationW(w.as_ptr(), name.as_mut_ptr(), name.len() as u32, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0)
        };
        let n = name.iter().position(|c| *c == 0).unwrap_or(0);
        let l = String::from_utf16_lossy(&name[..n]);
        let drive = path.trim_end_matches(['\\', '/']);
        if ok != 0 && !l.trim().is_empty() {
            return format!("{} ({drive})", l.trim());
        }
        return drive.to_string();
    }
    #[allow(unreachable_code)]
    {
        let b = paths::basename(path.trim_end_matches('/'));
        if b.is_empty() { path.to_string() } else { b.to_string() }
    }
}

/// what's on a stick (or a folder used as one)
pub fn info(path: &str) -> Stick {
    let (free, total) = crate::server::disk_space(path);
    let mut s = Stick {
        name: label(path),
        path: path.to_string(),
        free: if free == u64::MAX { String::new() } else { paths::human(free) },
        total: if total == 0 { String::new() } else { paths::human(total) },
        free_bytes: if free == u64::MAX { 0 } else { free },
        total_bytes: total,
        rekordbox: crate::rekordbox::has_library(path),
        playlists: Vec::new(),
        tracks: 0,
        sets: Vec::new(),
        error: None,
        engine: String::new(),
        engine_schema: String::new(),
        format: crate::decks::format(path),
        warning: None,
    };
    s.warning = s.format.as_ref().and_then(|f| crate::decks::check(f, &crate::decks::chosen()));
    // write-protected, or the computer stopped writing to it after finding damage
    if paths::read_only(path) {
        s.warning = Some(crate::decks::Warning { bad: true, text: crate::rekordbox::read_only_text() });
    }
    if !paths::isdir(path) {
        s.error = Some(format!("{path} isn't there (is the stick plugged in?)"));
        return s;
    }
    if s.rekordbox {
        match playlists(path) {
            Ok((p, t)) => (s.playlists, s.tracks) = (p, t),
            Err(e) => s.error = Some(e),
        }
    }
    s.sets = set_folders(path);
    match crate::enginestick::on_stick(path) {
        crate::enginestick::OnStick::Ours { version, .. } => {
            s.engine = crate::enginestick::version_name(&version).unwrap_or_default().to_string();
            s.engine_schema = version;
        }
        crate::enginestick::OnStick::Other => s.engine = "other".into(),
        crate::enginestick::OnStick::Nothing => {}
    }
    s
}

/// a rekordbox stick's playlists, read from its export.pdb (made by dubplate, rekordbox or
/// anything else), with how many songs each has; and how many songs the library holds
/// A song's path from the stick's top as [`track_files`] keys it: forward slashes, no leading
/// one, composed accents (exFAT on a Mac may store them decomposed), lower case
pub fn track_key(rel: &str) -> String {
    rbl_core::durable::nfc_path(Path::new(rel.trim_start_matches(['/', '\\'])))
        .to_string_lossy()
        .replace('\\', "/")
        .to_lowercase()
}

/// the songs the stick's rekordbox library lists, by [`track_key`]
pub fn track_files(stick: &str) -> Result<std::collections::HashSet<String>, String> {
    let file = rbl_export::export_root(Path::new(stick)).join("rekordbox").join("export.pdb");
    let bytes = std::fs::read(&file).map_err(|e| format!("can't read the stick's library ({e})"))?;
    let pdb = rbl_pdb::Pdb::parse(&bytes).map_err(|e| format!("can't read the stick's library ({e})"))?;
    let rows = pdb.table(rbl_pdb::PageType::Tracks).map(|t| pdb.track_rows(t)).unwrap_or_default();
    Ok(rows.iter().map(|r| track_key(&r.file_path)).collect())
}

/// the analysis files the stick's library points to, as "pioneer/usbanlz/p016/0000875e/anlz0000"
/// (lowercase, without the extension: a song's .DAT, .EXT and .2EX go together)
pub fn analysis_files(stick: &str) -> Result<std::collections::HashSet<String>, String> {
    let file = rbl_export::export_root(Path::new(stick)).join("rekordbox").join("export.pdb");
    let bytes = std::fs::read(&file).map_err(|e| format!("can't read the stick's library ({e})"))?;
    let pdb = rbl_pdb::Pdb::parse(&bytes).map_err(|e| format!("can't read the stick's library ({e})"))?;
    let rows = pdb.table(rbl_pdb::PageType::Tracks).map(|t| pdb.track_rows(t)).unwrap_or_default();
    Ok(rows
        .iter()
        .map(|r| r.analyze_path.trim_start_matches(['/', '\\']).replace('\\', "/"))
        .filter(|p| !p.is_empty())
        .map(|p| p.rsplit_once('.').map_or(p.as_str(), |(stem, _)| stem).to_lowercase())
        .collect())
}

pub fn playlists(stick: &str) -> Result<(Vec<StickPlaylist>, usize), String> {
    let file = rbl_export::export_root(Path::new(stick)).join("rekordbox").join("export.pdb");
    let bytes = std::fs::read(&file).map_err(|e| format!("can't read the stick's library ({e})"))?;
    let pdb = rbl_pdb::Pdb::parse(&bytes).map_err(|e| format!("can't read the stick's library ({e})"))?;
    let nodes = pdb.table(rbl_pdb::PageType::PlaylistTree).map(|t| pdb.playlist_nodes(t)).unwrap_or_default();
    let entries = pdb.table(rbl_pdb::PageType::PlaylistEntries).map(|t| pdb.playlist_entries(t)).unwrap_or_default();
    let tracks = pdb.table(rbl_pdb::PageType::Tracks).map(|t| pdb.track_rows(t).len()).unwrap_or(0);
    Ok((playlist_list(&nodes, &entries), tracks))
}

fn playlist_list(nodes: &[rbl_pdb::PlaylistNode], entries: &[rbl_pdb::PlaylistEntry]) -> Vec<StickPlaylist> {
    let by_id: std::collections::HashMap<u32, &rbl_pdb::PlaylistNode> = nodes.iter().map(|n| (n.id, n)).collect();
    // "Folder / Sub / Name", and a sort key that follows the stick's own order at every level
    // (the id after it, so two folders in the same place keep their playlists apart)
    let path_of = |n: &rbl_pdb::PlaylistNode| {
        let mut names = vec![n.name.clone()];
        let mut keys = vec![(n.sort_order, n.id)];
        let mut at = n.parent_id;
        let mut hops = 0;
        while let Some(p) = by_id.get(&at).filter(|_| at != 0 && hops < 32) {
            names.push(p.name.clone());
            keys.push((p.sort_order, p.id));
            at = p.parent_id;
            hops += 1;
        }
        names.reverse();
        keys.reverse();
        (keys, names.join(" / "))
    };
    let mut out: Vec<(Vec<(u32, u32)>, StickPlaylist)> = nodes
        .iter()
        .filter(|n| !n.is_folder)
        .map(|n| {
            let (key, name) = path_of(n);
            (key, StickPlaylist { id: n.id, name, songs: entries.iter().filter(|e| e.playlist_id == n.id).count() })
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out.into_iter().map(|(_, p)| p).collect()
}

/// one playlist of a rekordbox stick (by its id in export.pdb): its songs in the stick's order
/// (from export.pdb alone, as [`playlists`] lists them: the CDJ-3000's database isn't needed)
pub fn playlist_songs(stick: &str, id: u32) -> Result<Vec<PlayedSong>, String> {
    use rbl_pdb::PageType as T;
    let file = rbl_export::export_root(Path::new(stick)).join("rekordbox").join("export.pdb");
    let bytes = std::fs::read(&file).map_err(|e| format!("can't read the stick's library ({e})"))?;
    let pdb = rbl_pdb::Pdb::parse(&bytes).map_err(|e| format!("can't read the stick's library ({e})"))?;
    let names = |t: T| -> std::collections::HashMap<u32, String> { pdb.table(t).map(|t| pdb.named_rows(t)).unwrap_or_default().into_iter().map(|r| (r.id, r.name)).collect() };
    let (artists, albums) = (names(T::Artists), names(T::Albums));
    let tracks: Vec<rbl_export::snapshot::Track> = pdb
        .table(T::Tracks)
        .map(|t| pdb.track_rows(t))
        .unwrap_or_default()
        .into_iter()
        .map(|r| rbl_export::snapshot::Track {
            id: r.id,
            artist: artists.get(&r.artist_id).cloned().unwrap_or_default(),
            album: albums.get(&r.album_id).cloned().unwrap_or_default(),
            title: r.title,
            path: r.file_path,
            ..Default::default()
        })
        .collect();
    let nodes = pdb.table(T::PlaylistTree).map(|t| pdb.playlist_nodes(t)).unwrap_or_default();
    let entries = pdb.table(T::PlaylistEntries).map(|t| pdb.playlist_entries(t)).unwrap_or_default();
    playlist_in(&nodes, &entries, &tracks, id).ok_or_else(|| "That playlist isn't on the stick any more. Check again.".into())
}

fn playlist_in(nodes: &[rbl_pdb::PlaylistNode], entries: &[rbl_pdb::PlaylistEntry], tracks: &[rbl_export::snapshot::Track], id: u32) -> Option<Vec<PlayedSong>> {
    nodes.iter().find(|n| n.id == id && !n.is_folder)?;
    let by_id: std::collections::HashMap<u32, &rbl_export::snapshot::Track> = tracks.iter().map(|t| (t.id, t)).collect();
    let mut rows: Vec<&rbl_pdb::PlaylistEntry> = entries.iter().filter(|e| e.playlist_id == id).collect();
    rows.sort_by_key(|e| e.entry_index);
    Some(rows.iter().filter_map(|e| by_id.get(&e.track_id)).map(|t| played_song(t)).collect())
}

/// a song of the stick's library as the page shows it; one with no title is called by its file name
fn played_song(t: &rbl_export::snapshot::Track) -> PlayedSong {
    PlayedSong {
        artist: t.artist.trim().to_string(),
        title: Some(t.title.trim())
            .filter(|x| !x.is_empty())
            .map_or_else(|| paths::splitext(paths::basename(&t.path)).0.to_string(), str::to_string),
        album: t.album.trim().to_string(),
        file: t.path.clone(),
    }
}

/// a session the decks wrote on the stick (their History): what was played, in order
#[derive(Serialize, Debug, PartialEq)]
pub struct Played {
    pub id: i64,
    pub name: String,
    pub songs: Vec<PlayedSong>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct PlayedSong {
    pub artist: String,
    pub title: String,
    pub album: String,
    /// where it is on the stick ("/Contents/…")
    pub file: String,
}

/// what was played from this stick, newest session first: the History Pioneer decks write on it
/// (in export.pdb, and in exportLibrary.db on CDJ-3000s), read with rbxport. Nothing when the
/// stick has no rekordbox library or no history.
pub fn history(stick: &str) -> Result<Vec<Played>, String> {
    if !crate::rekordbox::has_library(stick) {
        return Ok(Vec::new());
    }
    let why = |e: rbl_export::ExportError| format!("can't read what was played from the stick ({e})");
    let snap = rbl_export::snapshot::Snapshot::read(Path::new(stick)).map_err(why)?;
    let sessions = rbl_export::snapshot::Snapshot::read_history_import(Path::new(stick)).map_err(why)?;
    Ok(played(&snap, &sessions))
}

fn played(snap: &rbl_export::snapshot::Snapshot, sessions: &[rbl_export::snapshot::HistoryImport]) -> Vec<Played> {
    use rbl_export::snapshot::{HistoryFormat, Library, Track};
    fn by_id(l: &Option<Library>) -> std::collections::HashMap<u32, &Track> {
        l.iter().flat_map(|l| l.tracks.iter().map(|t| (t.id, t))).collect()
    }
    let (legacy, one) = (by_id(&snap.legacy), by_id(&snap.one));
    let mut out: Vec<Played> = sessions
        .iter()
        .map(|s| (&s.history, s.source.format))
        .filter(|(h, _)| !h.folder)
        .map(|(h, from)| Played {
            id: h.id,
            name: Some(h.name.trim()).filter(|n| !n.is_empty()).map_or_else(|| format!("History {}", h.id), str::to_string),
            songs: h
                .tracks
                .iter()
                // a song by its id in the database the decks wrote this session in (older decks
                // write export.pdb only), else in the other one
                .filter_map(|id| match from {
                    HistoryFormat::DeviceLibrary => legacy.get(id).or_else(|| one.get(id)),
                    HistoryFormat::OneLibrary => one.get(id).or_else(|| legacy.get(id)),
                })
                .map(|t| played_song(t))
                .collect(),
        })
        .filter(|p| !p.songs.is_empty())
        .collect();
    out.reverse(); // the decks number sessions as they go: newest first
    out
}

/// folders at the top of a stick with songs directly inside: the sets a plain stick holds
fn set_folders(stick: &str) -> Vec<SetFolder> {
    let skip = |n: &str| {
        n.starts_with('.') || n.starts_with('$') || matches!(n.to_ascii_lowercase().as_str(), "pioneer" | "contents" | "system volume information" | "recycler")
    };
    let mut v: Vec<SetFolder> = std::fs::read_dir(stick)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if skip(&name) {
                return None;
            }
            let songs = std::fs::read_dir(e.path())
                .into_iter()
                .flatten()
                .flatten()
                .filter(|f| paths::is_audio(&f.file_name().to_string_lossy()))
                .count();
            (songs > 0).then(|| SetFolder { path: e.path().to_string_lossy().into_owned(), name, songs })
        })
        .collect();
    v.sort_by_key(|s| s.name.to_lowercase());
    v.truncate(200);
    v
}

/// every song in a folder and the folders inside it, in name order (folder by folder), at most
/// `limit`: for making a playlist or a set from a folder
pub fn folder_songs(folder: &str, limit: usize) -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<String>, limit: usize, depth: usize) {
        if depth > 16 || out.len() >= limit {
            return;
        }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        let mut items: Vec<(String, std::path::PathBuf, bool)> = rd
            .flatten()
            .map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                let d = e.file_type().is_ok_and(|t| t.is_dir());
                (n, e.path(), d)
            })
            .filter(|(n, _, _)| !n.starts_with('.') && !n.starts_with('$'))
            .collect();
        items.sort_by(|a, b| natural(&a.0, &b.0));
        for (n, p, is_dir) in &items {
            if !is_dir && paths::is_audio(n) && out.len() < limit {
                out.push(p.to_string_lossy().into_owned());
            }
        }
        for (_, p, is_dir) in items {
            if is_dir {
                walk(&p, out, limit, depth + 1);
            }
        }
    }
    let mut out = Vec::new();
    walk(Path::new(&paths::longp(folder)), &mut out, limit, 0);
    // without Windows' long-path prefix, as everywhere else
    out.iter().map(|p| p.strip_prefix(r"\\?\").unwrap_or(p).to_string()).collect()
}

/// "track 2" before "track 10"
fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    let key = |s: &str| {
        let mut out: Vec<(u8, u64, String)> = Vec::new();
        let mut num = String::new();
        let mut text = String::new();
        for c in s.to_lowercase().chars() {
            if c.is_ascii_digit() {
                if !text.is_empty() {
                    out.push((1, 0, std::mem::take(&mut text)));
                }
                num.push(c);
            } else {
                if !num.is_empty() {
                    out.push((0, num.parse().unwrap_or(u64::MAX), std::mem::take(&mut num)));
                }
                text.push(c);
            }
        }
        if !num.is_empty() {
            out.push((0, num.parse().unwrap_or(u64::MAX), num));
        }
        if !text.is_empty() {
            out.push((1, 0, text));
        }
        out
    };
    key(a).cmp(&key(b))
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn GetVolumeInformationW(
        root: *const u16,
        name: *mut u16,
        name_len: u32,
        serial: *mut u32,
        max_component: *mut u32,
        flags: *mut u32,
        fs_name: *mut u16,
        fs_name_len: u32,
    ) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_songs_in_name_order() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        for f in ["b/2 - two.mp3", "b/10 - ten.mp3", "a.flac", "notes.txt", ".hidden/x.mp3", "b/c/deep.wav"] {
            let p = d.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        let songs: Vec<String> = folder_songs(&d.to_string_lossy(), 100)
            .iter()
            .map(|p| paths::relpath(p, &d.to_string_lossy()).replace('\\', "/"))
            .collect();
        assert_eq!(songs, ["a.flac", "b/2 - two.mp3", "b/10 - ten.mp3", "b/c/deep.wav"]);
        assert_eq!(folder_songs(&d.to_string_lossy(), 2).len(), 2);
    }

    #[test]
    fn playlists_in_the_sticks_order_with_folders() {
        let n = |id, parent_id, sort_order, is_folder, name: &str| rbl_pdb::PlaylistNode { id, parent_id, sort_order, is_folder, name: name.into() };
        let nodes = [n(1, 0, 1, true, "Gigs"), n(2, 1, 0, false, "Friday"), n(3, 0, 0, false, "Warm-up"), n(4, 1, 1, false, "Saturday")];
        let e = |p, t| rbl_pdb::PlaylistEntry { entry_index: 0, track_id: t, playlist_id: p };
        let entries = [e(2, 1), e(2, 2), e(3, 1), e(4, 9)];
        let got = playlist_list(&nodes, &entries);
        let want = [("Warm-up", 1), ("Gigs / Friday", 2), ("Gigs / Saturday", 1)];
        assert_eq!(got, want.map(|(name, songs)| StickPlaylist { id: got.iter().find(|p| p.name == name).unwrap().id, name: name.into(), songs }));
        assert_eq!(got.iter().map(|p| p.id).collect::<Vec<_>>(), [3, 2, 4], "each keeps its id, for its songs");
        // two folders in the same place (a stick's tree can say so): each keeps its playlists together
        let nodes = [n(1, 0, 0, true, "A"), n(2, 0, 0, true, "B"), n(3, 1, 1, false, "a1"), n(4, 2, 0, false, "b0"), n(5, 1, 2, false, "a2")];
        let names: Vec<String> = playlist_list(&nodes, &[]).into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["A / a1", "A / a2", "B / b0"]);
    }

    #[test]
    fn played_sessions_newest_first_with_their_songs() {
        use rbl_export::snapshot::{History, HistoryFormat, HistoryImport, HistorySource, Library, Snapshot, Track};
        use HistoryFormat::{DeviceLibrary as Pdb, OneLibrary as One};
        let t = |id: u32, artist: &str, title: &str, path: &str| Track { id, artist: artist.into(), title: title.into(), path: path.into(), ..Default::default() };
        let h = |id: i64, name: &str, folder: bool, tracks: &[u32], format| HistoryImport {
            history: History { id, parent: 0, name: name.into(), folder, sequence: id, tracks: tracks.to_vec() },
            source: HistorySource { format, session_id: id, plays: vec![] },
            aliases: vec![],
        };
        let snap = Snapshot {
            // the two databases number the songs each their own way here: 1 is another song in each
            legacy: Some(Library { tracks: vec![t(1, "A", "Old", "/Contents/A/old.mp3"), t(3, "C", "Three", "/Contents/C/three.mp3")], playlists: vec![] }),
            one: Some(Library { tracks: vec![t(1, "A", "One", "/Contents/A/one.mp3"), t(2, " ", "", "/Contents/x/02 Two.flac")], playlists: vec![] }),
            ..Default::default()
        };
        let sessions = [
            h(1, "HISTORY 001", false, &[1, 2], One),
            h(2, "folder", true, &[], One),
            // written by older decks, in export.pdb only: its songs are export.pdb's
            h(3, "", false, &[3, 9, 1], Pdb),
            h(4, "HISTORY 004", false, &[9], One),
        ];
        let got = played(&snap, &sessions);
        // the empty session (a song no longer on the stick) and the folder are left out
        assert_eq!(got.iter().map(|p| (p.id, p.name.as_str())).collect::<Vec<_>>(), [(3, "History 3"), (1, "HISTORY 001")]);
        let songs = |p: &Played| p.songs.iter().map(|s| format!("{}|{}|{}", s.artist, s.title, s.file)).collect::<Vec<_>>();
        assert_eq!(songs(&got[0]), ["C|Three|/Contents/C/three.mp3", "A|Old|/Contents/A/old.mp3"]);
        assert_eq!(songs(&got[1]), ["A|One|/Contents/A/one.mp3", "|02 Two|/Contents/x/02 Two.flac"]);
        // a stick with no rekordbox library has no history, and no error
        let tmp = tempfile::tempdir().unwrap();
        assert!(history(&tmp.path().to_string_lossy()).unwrap().is_empty());
    }

    #[test]
    fn a_playlist_opens_to_its_songs_in_order() {
        use rbl_export::snapshot::Track;
        let t = |id: u32, artist: &str, title: &str, path: &str| Track { id, artist: artist.into(), title: title.into(), path: path.into(), ..Default::default() };
        let tracks = [t(1, "A", "One", "/Contents/A/one.mp3"), t(2, "", " ", "/Contents/x/02 Two.flac"), t(3, "C", "Three", "/Contents/C/three.mp3")];
        let n = |id, is_folder| rbl_pdb::PlaylistNode { id, parent_id: 0, sort_order: id, is_folder, name: format!("p{id}") };
        let nodes = [n(5, false), n(6, true)];
        // stored out of order: the entry index is the playlist's order
        let e = |entry_index, track_id| rbl_pdb::PlaylistEntry { entry_index, track_id, playlist_id: 5 };
        let entries = [e(2, 9), e(0, 3), e(3, 1), e(1, 2)];
        let got: Vec<String> = playlist_in(&nodes, &entries, &tracks, 5).unwrap().iter().map(|s| format!("{}|{}", s.artist, s.title)).collect();
        // the stick's order; a song no longer in the library is left out; no title: the file's name
        assert_eq!(got, ["C|Three", "|02 Two", "A|One"]);
        assert!(playlist_in(&nodes, &entries, &tracks, 6).is_none(), "a folder isn't a playlist");
        assert!(playlist_in(&nodes, &entries, &tracks, 7).is_none());
        let tmp = tempfile::tempdir().unwrap();
        assert!(playlist_songs(&tmp.path().to_string_lossy(), 5).is_err());
    }

    #[test]
    fn a_dubplate_stick_reads_back() {
        // the stick the rekordbox tests make is read by the same code as any stick
        let tmp = tempfile::tempdir().unwrap();
        assert!(info(&tmp.path().to_string_lossy()).playlists.is_empty());
        assert!(!info(&tmp.path().join("gone").to_string_lossy()).error.unwrap_or_default().is_empty());
    }
}
