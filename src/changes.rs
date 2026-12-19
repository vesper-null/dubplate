//! Recent changes: what dubplate wrote into a folder, onto a stick or into songs' tags, newest
//! first, and one undo.
//! Undo takes back the newest write only, and only once: a copy's files go (each one only while
//! it's still the file that was written), a stick's library goes back to the backup made just
//! before. Kept in dubplate's own folder (changes.json); nothing extra is written anywhere else.

use crate::paths;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Mutex;

/// changes remembered
const KEEP: usize = 40;
static LOCK: Mutex<()> = Mutex::new(());

/// a file a write made, as it was left: an undo removes it only while it's still that file
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Made {
    pub path: String,
    pub size: u64,
    pub mtime: i64,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Change {
    pub id: String,
    /// seconds since 1970
    pub at: i64,
    /// "copy": songs copied into a folder (or a plain set folder on a stick); "stick": a
    /// rekordbox playlist written to a stick; "tags": songs' tags changed
    pub kind: String,
    /// in words: "27 songs to dark-disco"
    pub what: String,
    /// the folder, or the stick
    pub dest: String,
    /// a copy: the songs it copied or converted (not those already there)
    #[serde(default)]
    pub files: Vec<Made>,
    /// a copy: the folders it made, removed by an undo once empty
    #[serde(default)]
    pub dirs: Vec<String>,
    /// a copy: the playlist file it wrote (always a new file: they're never written over)
    #[serde(default)]
    pub playlist: Option<Made>,
    /// a stick: the backup of its library made just before (none: it had no library)
    #[serde(default)]
    pub backup: Option<String>,
    /// "tags": each song's changed fields, as they were and as they were left
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<crate::tagedit::Edit>,
    /// the review table's ticks when it was written, given back by an undo
    #[serde(default)]
    pub ticks: Value,
    /// when it was undone, and what the undo did
    #[serde(default)]
    pub undone: Option<i64>,
    #[serde(default)]
    pub note: String,
    /// the computer that made it (`this_computer`): Recent changes are shared with a home's
    /// guests, but a change is undone only where its files are. "" = made before this was kept
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub on: String,
}

/// this computer, as Recent changes knows it: a random name kept in its own data folder (not
/// shared with a home, and not in a saved copy of the data)
pub fn this_computer() -> String {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let f = paths::data_file("this-computer");
        if let Some(id) = std::fs::read_to_string(paths::longp(&f)).ok().map(|s| s.trim().to_string()).filter(|s| s.len() == 16) {
            return id;
        }
        let mut b = [0u8; 8];
        let _ = getrandom::getrandom(&mut b);
        let id: String = b.iter().map(|x| format!("{x:02x}")).collect();
        let _ = std::fs::create_dir_all(paths::longp(&paths::data_dir()));
        let _ = paths::write_atomic(&f, id.as_bytes());
        id
    })
    .clone()
}

/// made on another computer (a guest's, or the home's): undone there
pub fn elsewhere(c: &Change) -> bool {
    !c.on.is_empty() && c.on != this_computer()
}


/// every change remembered, newest first
pub fn list() -> Vec<Change> {
    crate::home::read_string("changes.json").ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(v: &[Change]) -> std::io::Result<()> {
    crate::home::write("changes.json", serde_json::to_string(v)?.as_bytes())
}

pub fn now() -> i64 {
    chrono::Local::now().timestamp()
}

/// the file at `path` as it is now
pub fn made(path: &str) -> Option<Made> {
    let m = std::fs::metadata(paths::longp(path)).ok()?;
    let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
    m.is_file().then(|| Made { path: path.to_string(), size: m.len(), mtime })
}

/// remember a write (newest first); its id
pub fn add(mut c: Change) -> String {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut v = list();
    if c.id.is_empty() {
        c.id = format!("{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()) & 0xff_ffff_ffff);
    }
    c.at = now();
    c.on = this_computer();
    let id = c.id.clone();
    v.retain(|x| x.id != id);
    v.insert(0, c);
    v.truncate(KEEP);
    let _ = save(&v);
    id
}

/// what Undo takes back: the newest write, if it wasn't undone already and can be (a stick
/// written while it had no library has no backup to go back to)
pub fn undoable(v: &[Change]) -> Option<&Change> {
    v.first().filter(|c| c.undone.is_none() && !elsewhere(c) && (c.kind == "copy" || c.kind == "tags" || c.backup.is_some()))
}

/// mark a change undone, with what the undo did
pub fn mark_undone(id: &str, note: &str) {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut v = list();
    if let Some(c) = v.iter_mut().find(|c| c.id == id) {
        c.undone = Some(now());
        c.note = note.to_string();
        let _ = save(&v);
    }
}

/// the list for the page: the file lists as counts
pub fn view(v: &[Change]) -> Value {
    let undo = undoable(v).map(|c| c.id.clone());
    json!({
        "changes": v.iter().map(|c| json!({
            "id": c.id, "at": c.at, "kind": c.kind, "what": c.what, "dest": c.dest, "files": c.files.len().max(c.tags.len()),
            "playlist": c.playlist.as_ref().map(|p| &p.path), "backup": c.backup, "undone": c.undone, "note": c.note, "elsewhere": elsewhere(c),
        })).collect::<Vec<_>>(),
        "undo": undo,
    })
}

#[derive(Default, Debug)]
pub struct CopyUndone {
    /// songs removed, and whether the playlist file went too
    pub removed: usize,
    pub playlist: bool,
    /// files changed since they were written, left where they are
    pub changed: Vec<String>,
}

/// take back a copy: the files it made, each only while it's still as it was left (one changed
/// since stays), its playlist file, then the folders it made once they're empty
pub fn undo_copy(c: &Change) -> CopyUndone {
    let mut r = CopyUndone::default();
    let still = |m: &Made| made(&m.path).is_some_and(|n| n.size == m.size && n.mtime == m.mtime);
    for m in &c.files {
        if !paths::exists(&m.path) {
            continue; // gone already
        }
        if still(m) && std::fs::remove_file(paths::longp(&m.path)).is_ok() {
            r.removed += 1;
        } else {
            r.changed.push(m.path.clone());
        }
    }
    if let Some(p) = &c.playlist {
        if paths::exists(&p.path) {
            if still(p) && std::fs::remove_file(paths::longp(&p.path)).is_ok() {
                r.playlist = true;
            } else {
                r.changed.push(p.path.clone());
            }
        }
    }
    // deepest first; remove_dir leaves a folder that isn't empty
    let mut dirs = c.dirs.clone();
    dirs.sort_by_key(|d| std::cmp::Reverse(d.len()));
    for d in dirs {
        let _ = std::fs::remove_dir(paths::longp(&d));
    }
    r
}

/// the folders a copy into `files` would make: each one's folder and the ones above it that
/// aren't there yet
pub fn new_dirs<'a>(files: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    for f in files {
        let mut d = paths::dirname(f).to_string();
        while !d.is_empty() && !paths::isdir(&d) && !v.contains(&d) {
            v.push(d.clone());
            let up = paths::dirname(&d).to_string();
            if up == d {
                break;
            }
            d = up;
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_takes_back_only_the_newest_copy_and_only_what_it_made() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path().join("app"));
        let dest = tmp.path().join("Set");
        let s = |p: &std::path::Path| p.to_string_lossy().into_owned();
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("before.mp3"), b"mine").unwrap(); // there before: never touched
        let a = dest.join("Band/Album/01 Song.mp3");
        let b = dest.join("Band/Album/02 Other.mp3");
        let dirs = new_dirs([s(&a), s(&b)].iter().map(String::as_str));
        assert_eq!(dirs, vec![s(&dest.join("Band/Album")), s(&dest.join("Band"))]);
        std::fs::create_dir_all(a.parent().unwrap()).unwrap();
        std::fs::write(&a, b"one").unwrap();
        std::fs::write(&b, b"two").unwrap();
        let pl = dest.join("Set.m3u8");
        std::fs::write(&pl, b"#EXTM3U\n").unwrap();
        let older = add(Change { kind: "copy".into(), what: "older".into(), ..Default::default() });
        let id = add(Change {
            kind: "copy".into(),
            what: "2 songs to Set".into(),
            dest: s(&dest),
            files: vec![made(&s(&a)).unwrap(), made(&s(&b)).unwrap()],
            dirs,
            playlist: made(&s(&pl)),
            ticks: json!({"checked": ["x"]}),
            ..Default::default()
        });
        let v = list();
        assert_eq!(v.len(), 2);
        assert_eq!(undoable(&v).map(|c| c.id.clone()), Some(id.clone()), "only the newest");
        assert_ne!(older, id);
        assert_eq!(view(&v)["changes"][0]["files"], 2);
        // a song changed since it was copied stays
        std::fs::write(&b, b"changed since").unwrap();
        let r = undo_copy(&v[0]);
        assert_eq!(r.removed, 1);
        assert!(r.playlist);
        assert_eq!(r.changed, vec![s(&b)]);
        assert!(!a.exists() && b.exists() && !pl.exists());
        assert!(dest.join("before.mp3").exists());
        assert!(dest.join("Band/Album").is_dir(), "not empty: kept");
        mark_undone(&id, "1 song removed");
        let v = list();
        assert!(v[0].undone.is_some());
        assert!(undoable(&v).is_none(), "one undo: the older change isn't offered");
        // a stick written while it had no library can't be undone
        add(Change { kind: "stick".into(), ..Default::default() });
        assert!(undoable(&list()).is_none());
        add(Change { kind: "stick".into(), backup: Some("2026-12-11 10.00.00".into()), ..Default::default() });
        assert!(undoable(&list()).is_some());
        // one made on another computer (shared through a home) is undone there, not here
        let mut v = list();
        assert_eq!(v[0].on, this_computer());
        v[0].on = "0123456789abcdef".into();
        assert!(undoable(&v).is_none());
        assert_eq!(view(&v)["changes"][0]["elsewhere"], true);
        v[0].on.clear(); // older ones, from before
        assert!(undoable(&v).is_some());
    }
}
