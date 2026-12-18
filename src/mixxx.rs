//! Mixxx: its library (mixxxdb.sqlite), read without changing it. Its playlists and crates as
//! song lists, and its beat grids, keys and cue points for songs that go on a rekordbox stick,
//! the same way as Traktor's: the library is turned into the shape traktor.rs reads, so the
//! lookup, the playlists and the cue conversion are shared. What Traktor doesn't have comes along
//! too: hot cue colours, and track colours (as the nearest of Traktor's seven).

use crate::paths::{self, join};
use crate::traktor::{Collection, Cue, Entry, Nml, Playlist};
use std::sync::{Arc, Mutex};

/// Mixxx's key numbers (1-12 C … B major, 13-24 C … B minor) as rekordbox's names
fn key_name(id: i64) -> Option<String> {
    const N: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];
    match id {
        1..=12 => Some(N[(id - 1) as usize].to_string()),
        13..=24 => Some(format!("{}m", N[(id - 13) as usize])),
        _ => None,
    }
}

/// a Mixxx colour (any RGB) as Traktor's nearest: 1-7 = Red, Orange, Yellow, Green, Blue, Violet,
/// Magenta, by hue; 0 for greys, white and black
pub(crate) fn traktor_color(rgb: i64) -> u8 {
    let [r, g, b] = [(rgb >> 16) & 255, (rgb >> 8) & 255, rgb & 255].map(|v| v as f64 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    if max < 0.2 || d < 0.25 * max {
        return 0;
    }
    let hue = if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    // the hue each of Traktor's colours stands for (rekordbox's purple and pink fall either side of 300)
    const HUES: [(f64, u8); 7] = [(0.0, 1), (30.0, 2), (60.0, 3), (120.0, 4), (220.0, 5), (275.0, 6), (320.0, 7)];
    let off = |h: f64| (hue - h).abs().min(360.0 - (hue - h).abs());
    HUES.iter().min_by(|a, b| off(a.0).total_cmp(&off(b.0))).map_or(0, |h| h.1)
}

/// a protobuf varint at `b[*i..]`
fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
    let mut v: u64 = 0;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*i)?;
        *i += 1;
        v |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// the fields of a protobuf message: (field number, wire type, value bytes / number)
fn fields(b: &[u8]) -> Vec<(u64, u64, &[u8], u64)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let Some(key) = varint(b, &mut i) else { break };
        let (field, wire) = (key >> 3, key & 7);
        match wire {
            0 => {
                let Some(v) = varint(b, &mut i) else { break };
                out.push((field, wire, &b[0..0], v));
            }
            1 if i + 8 <= b.len() => {
                out.push((field, wire, &b[i..i + 8], 0));
                i += 8;
            }
            2 => {
                let Some(len) = varint(b, &mut i) else { break };
                let end = i.saturating_add(len as usize);
                if end > b.len() {
                    break;
                }
                out.push((field, wire, &b[i..end], 0));
                i = end;
            }
            5 if i + 4 <= b.len() => {
                out.push((field, wire, &b[i..i + 4], 0));
                i += 4;
            }
            _ => break,
        }
    }
    out
}

/// a "BeatGrid-2.0" grid: (BPM, the first beat's frame)
pub fn beatgrid(blob: &[u8]) -> Option<(f64, i64)> {
    let top = fields(blob);
    let bpm = top.iter().find(|f| f.0 == 1 && f.1 == 2).and_then(|f| {
        fields(f.2).into_iter().find(|g| g.0 == 1 && g.1 == 1).map(|g| f64::from_le_bytes(g.2.try_into().unwrap_or([0; 8])))
    })?;
    let first = top
        .iter()
        .find(|f| f.0 == 2 && f.1 == 2)
        .and_then(|f| fields(f.2).into_iter().find(|g| g.0 == 1 && g.1 == 0).map(|g| i64::from(g.3 as u32 as i32)))
        .unwrap_or(0);
    (bpm.is_finite() && bpm > 20.0 && bpm < 400.0).then_some((bpm, first))
}

/// where Mixxx keeps its library on this computer: of `find_libraries`, the one used last
pub fn find_library() -> Option<String> {
    find_libraries().into_iter().next()
}

/// every Mixxx library on this computer, the one used last first: in Mixxx's usual places, and
/// in settings folders beside them that another Mixxx uses (one started with --settingsPath,
/// like a patched build's ~/.mixxx-s8)
pub fn find_libraries() -> Vec<String> {
    find_libraries_in(&paths::home())
}

fn find_libraries_in(home: &str) -> Vec<String> {
    let home = home.to_string();
    let mut c: Vec<String> = Vec::new();
    // (a folder to look in for other settings folders, how their names start)
    let mut near: Vec<(String, &str)> = Vec::new();
    if paths::WINDOWS {
        if let Ok(la) = std::env::var("LOCALAPPDATA") {
            c.push(join(&join(&la, "Mixxx"), "mixxxdb.sqlite"));
            near.push((la, "mixxx"));
        }
    } else if cfg!(target_os = "macos") {
        c.push(join(&home, "Library/Containers/org.mixxx.mixxx/Data/Library/Application Support/Mixxx/mixxxdb.sqlite"));
        c.push(join(&home, "Library/Application Support/Mixxx/mixxxdb.sqlite"));
        near.push((join(&home, "Library/Application Support"), "mixxx"));
    } else {
        c.push(join(&home, ".mixxx/mixxxdb.sqlite"));
        c.push(join(&home, ".var/app/org.mixxx.Mixxx/.mixxx/mixxxdb.sqlite")); // Flatpak
        c.push(join(&home, ".local/share/mixxx/mixxxdb.sqlite"));
        near.push((home.clone(), ".mixxx"));
        near.push((join(&home, ".local/share"), "mixxx"));
    }
    for (dir, start) in near {
        let Ok(rd) = std::fs::read_dir(paths::longp(&dir)) else { continue };
        let mut found: Vec<String> = rd
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().to_lowercase().starts_with(start) && e.path().is_dir())
            .map(|e| join(&join(&dir, &e.file_name().to_string_lossy()), "mixxxdb.sqlite"))
            .collect();
        found.sort();
        c.extend(found);
    }
    let mut seen = std::collections::HashSet::new();
    let mut v: Vec<(u64, String)> = c
        .into_iter()
        .filter(|f| seen.insert(paths::normcase(f)) && paths::isfile(f))
        .map(|f| {
            let t = std::fs::metadata(paths::longp(&f)).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            (t, f)
        })
        .collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.0)); // (stable: the usual place first when both are as recent)
    v.into_iter().map(|x| x.1).collect()
}

/// the songs in a Mixxx library, counted (quickly, for Settings); None if it can't be read
pub fn count_songs(file: &str) -> Option<usize> {
    use rusqlite::OpenFlags;
    let db = rusqlite::Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()?;
    db.query_row(
        "SELECT COUNT(*) FROM library l JOIN track_locations tl ON tl.id = l.location
          WHERE COALESCE(l.mixxx_deleted, 0) = 0 AND COALESCE(tl.fs_deleted, 0) = 0",
        [],
        |r| r.get::<_, i64>(0),
    )
    .ok()
    .map(|n| n.max(0) as usize)
}

/// Settings: "mixxx_folder" is the folder with mixxxdb.sqlite (or the file itself), "off" to not
/// use Mixxx; not set = Mixxx's usual place on this computer, if it's there
pub fn library_file() -> Result<Option<String>, String> {
    match crate::discover::setting_str("mixxx_folder").as_deref() {
        Some("off") => Ok(None),
        Some(f) => {
            let file = if f.to_lowercase().ends_with(".sqlite") { f.to_string() } else { join(f, "mixxxdb.sqlite") };
            if paths::isfile(&file) {
                Ok(Some(file))
            } else {
                Err(format!("there's no mixxxdb.sqlite in {f} (Settings → DJ apps)"))
            }
        }
        None => Ok(find_library()),
    }
}

/// read a Mixxx library (read-only: Mixxx may be open)
pub fn load(file: &str) -> Result<Nml, String> {
    use rusqlite::OpenFlags;
    let err = |e: rusqlite::Error| format!("can't read the Mixxx library {file} ({e})");
    let db = rusqlite::Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(err)?;
    let mut nml = Nml::default();
    // colours are RGB from Mixxx 2.3 on, when tracks got theirs; before, a cue's was a palette number
    let rgb = db.prepare("SELECT color FROM library LIMIT 0").is_ok();
    let (track_color, cue_color) = if rgb { ("l.color", "color") } else { ("NULL", "NULL") };
    // play counts; the last time played only from Mixxx 2.4 on
    let has = |col: &str| db.prepare(&format!("SELECT {col} FROM library LIMIT 0")).is_ok();
    let plays = if has("timesplayed") { "l.timesplayed" } else { "0" };
    let last = if has("last_played_at") { "CAST(l.last_played_at AS TEXT)" } else { "NULL" };
    let mut by_id: std::collections::HashMap<i64, String> = std::collections::HashMap::new();
    {
        let mut st = db
            .prepare(&format!(
                "SELECT l.id, tl.location, COALESCE(tl.filesize, 0), COALESCE(l.artist, ''), COALESCE(l.title, ''), COALESCE(l.album, ''),
                        COALESCE(l.bpm, 0), COALESCE(l.key_id, 0), l.beats, COALESCE(l.beats_version, ''), COALESCE(l.samplerate, 0),
                COALESCE(l.genre, ''), COALESCE(l.comment, ''), COALESCE(l.rating, 0), {track_color},
                COALESCE({plays}, 0), {last}
                 FROM library l JOIN track_locations tl ON tl.id = l.location
                 WHERE COALESCE(l.mixxx_deleted, 0) = 0 AND COALESCE(tl.fs_deleted, 0) = 0"
            ))
            .map_err(err)?;
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, f64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, Option<Vec<u8>>>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, i64>(10)?,
                    r.get::<_, String>(11)?,
                    r.get::<_, String>(12)?,
                    r.get::<_, i64>(13)?,
                    r.get::<_, Option<i64>>(14)?,
                    r.get::<_, i64>(15)?,
                    r.get::<_, Option<String>>(16)?,
                ))
            })
            .map_err(err)?;
        for row in rows.flatten() {
            let (id, location, size, artist, title, album, bpm, key_id, beats, beats_version, rate, genre, comment, rating, color, plays, last) = row;
            let grid = (beats_version == "BeatGrid-2.0" && rate > 0).then(|| beats.as_deref().and_then(beatgrid)).flatten();
            let entry = Entry {
                artist: artist.trim().to_string(),
                title: title.trim().to_string(),
                album: album.trim().to_string(),
                path: location.clone(),
                loc: Default::default(), // Traktor's own; a Mixxx song isn't put in Traktor playlists by it
                size_kb: (size.max(0) as u64).div_ceil(1024),
                // with a grid, its BPM (the one the beats follow); else Mixxx's figure
                bpm: grid.map(|g| g.0).or(Some(bpm)).filter(|b| *b > 20.0 && *b < 400.0),
                key: key_name(key_id),
                grid_ms: grid.map(|(_, frame)| frame as f64 * 1000.0 / rate as f64),
                cues: Vec::new(),
                genre: genre.trim().to_string(),
                comment: comment.trim().to_string(),
                rating: rating.clamp(0, 5) as u8,
                color: color.map_or(0, traktor_color),
                plays: u32::try_from(plays).unwrap_or(0),
                last_played: last.as_deref().map(local_day).unwrap_or_default(),
            };
            by_id.insert(id, location.clone());
            nml.entries.insert(location, entry);
        }
    }
    // cue points: positions are in samples of the stereo signal (2 per frame)
    let rates: std::collections::HashMap<i64, f64> = {
        let mut st = db.prepare("SELECT id, COALESCE(samplerate, 0) FROM library").map_err(err)?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as f64))).map_err(err)?;
        rows.flatten().collect()
    };
    {
        let mut st = db.prepare(&format!("SELECT track_id, type, position, COALESCE(length, 0), COALESCE(hotcue, -1), COALESCE(label, ''), {cue_color} FROM cues")).map_err(err)?;
        let rows = st
            .query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, f64>(2)?, r.get::<_, f64>(3)?, r.get::<_, i64>(4)?, r.get::<_, String>(5)?, r.get::<_, Option<i64>>(6)?))
            })
            .map_err(err)?;
        for (track, kind, pos, len, hot, label, color) in rows.flatten() {
            let (Some(loc), Some(rate)) = (by_id.get(&track), rates.get(&track).filter(|r| **r > 0.0)) else { continue };
            if pos < 0.0 {
                continue;
            }
            let ms = |samples: f64| samples / 2.0 / rate * 1000.0;
            // Mixxx: 1 hot cue, 2 main cue, 4 loop; 3 beat, 5 jump, 6 intro, 7 outro, 8 silence are
            // its own markers. As Traktor's kinds: 0 cue, 3 load, 5 loop.
            let kind = match kind {
                1 => 0,
                2 => 3,
                4 => 5,
                _ => continue,
            };
            let hotcue = u8::try_from(hot).ok().filter(|h| *h < 16);
            if let Some(e) = nml.entries.get_mut(loc) {
                // a hot cue's colour (the main cue's is always Mixxx's own orange)
                let color = color.filter(|_| hotcue.is_some()).map(|c| (c & 0xff_ffff) as u32);
                e.cues.push(Cue { name: label.trim().to_string(), kind, start_ms: ms(pos), len_ms: if kind == 5 { ms(len.max(0.0)) } else { 0.0 }, hotcue, color });
            }
        }
    }
    // playlists (Auto DJ and set logs too) and crates
    let mut add_lists = |sql: &str, name_of: &dyn Fn(&str, i64) -> Option<String>| -> Result<(), String> {
        let mut st = db.prepare(sql).map_err(err)?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))).map_err(err)?;
        let mut lists: Vec<(i64, String, Vec<String>)> = Vec::new();
        for (id, name, kind, track) in rows.flatten() {
            let Some(name) = name_of(&name, kind) else { continue };
            if lists.last().is_none_or(|l| l.0 != id) {
                lists.push((id, name, Vec::new()));
            }
            if let (Some(l), Some(loc)) = (lists.last_mut(), by_id.get(&track)) {
                l.2.push(loc.clone());
            }
        }
        nml.playlists.extend(lists.into_iter().map(|(_, name, keys)| Playlist { name, keys }));
        Ok(())
    };
    add_lists(
        "SELECT p.id, p.name, COALESCE(p.hidden, 0), t.track_id FROM Playlists p JOIN PlaylistTracks t ON t.playlist_id = p.id ORDER BY p.hidden, p.position, p.id, t.position",
        &|name, hidden| match hidden {
            0 => Some(name.to_string()),
            1 => Some("Auto DJ".to_string()),
            2 => Some(format!("History / {name}")),
            _ => None,
        },
    )?;
    add_lists(
        "SELECT c.id, c.name, 0, t.track_id FROM crates c JOIN crate_tracks t ON t.crate_id = c.id ORDER BY c.name, c.id",
        &|name, _| Some(format!("Crates / {name}")),
    )?;
    Ok(nml)
}

/// a time Mixxx wrote (UTC: "2026-12-15 21:03:00", maybe with a T, fractions or a Z)
fn utc(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let s = s.trim();
    chrono::DateTime::parse_from_rfc3339(s).map(|t| t.with_timezone(&chrono::Utc)).ok().or_else(|| {
        ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M"]
            .iter()
            .find_map(|f| chrono::NaiveDateTime::parse_from_str(s.trim_end_matches('Z'), f).ok())
            .map(|d| d.and_utc())
    })
}

/// the day a Mixxx time fell on here ("2026-12-15"); a bare date as it is
fn local_day(s: &str) -> String {
    utc(s).map_or_else(|| crate::traktor::day(s), |t| t.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string())
}

/// the live set log: the Mixxx history session with the newest song (Mixxx adds each song it
/// plays to the day's history as it goes), its songs in order with the time each came on (UTC,
/// "2026-12-15T21:03:00Z"), and how long ago the last one did. Only that session is read, so it
/// can be asked every few seconds while Mixxx plays.
pub fn live() -> serde_json::Value {
    use serde_json::json;
    match library_file() {
        Ok(Some(f)) => live_in(&f),
        Ok(None) => json!({"mixxx": false}),
        Err(e) => json!({"mixxx": false, "error": e}),
    }
}

fn live_in(file: &str) -> serde_json::Value {
    use serde_json::json;
    let read = || -> rusqlite::Result<(String, Vec<serde_json::Value>, String)> {
        let db = rusqlite::Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
        db.busy_timeout(std::time::Duration::from_millis(500))?;
        let newest = db.query_row(
            "SELECT p.id, p.name FROM Playlists p JOIN PlaylistTracks t ON t.playlist_id = p.id
             WHERE p.hidden = 2 ORDER BY COALESCE(t.pl_datetime_added, '') DESC, p.id DESC LIMIT 1",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        );
        let (id, name) = match newest {
            Ok(v) => v,
            Err(rusqlite::Error::QueryReturnedNoRows) => return Ok((String::new(), Vec::new(), String::new())),
            Err(e) => return Err(e),
        };
        let mut st = db.prepare(
            "SELECT COALESCE(l.artist, ''), COALESCE(l.title, ''), COALESCE(l.album, ''), COALESCE(tl.location, ''), COALESCE(t.pl_datetime_added, '')
             FROM PlaylistTracks t JOIN library l ON l.id = t.track_id LEFT JOIN track_locations tl ON tl.id = l.location
             WHERE t.playlist_id = ?1 ORDER BY t.position",
        )?;
        let mut last = String::new();
        let songs = st
            .query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?)))?
            .flatten()
            .map(|(artist, title, album, path, at)| {
                // Mixxx keeps UTC, "2026-12-15 21:03:00"
                let at = utc(&at).map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string()).unwrap_or_default();
                if at > last {
                    last.clone_from(&at);
                }
                let title = if title.trim().is_empty() { crate::paths::splitext(crate::paths::basename(&path)).0.to_string() } else { title.trim().to_string() };
                json!({"artist": artist.trim(), "title": title, "album": album.trim(), "path": path, "at": at})
            })
            .collect();
        Ok((name, songs, last))
    };
    match read() {
        Ok((name, songs, last)) => {
            let ago = chrono::DateTime::parse_from_rfc3339(&last).ok().map(|t| (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds().max(0));
            json!({"mixxx": true, "name": name, "songs": songs, "last": last, "ago": ago})
        }
        Err(e) => json!({"mixxx": true, "error": format!("can't read Mixxx's history ({e})")}),
    }
}

type Stamp = (String, Option<std::time::SystemTime>, u64, Option<std::time::SystemTime>);

/// a library read: its playlists, and its songs to look up
type Loaded = (Arc<Nml>, Arc<Collection>);

/// the last library read, kept until it changes
static LOADED: Mutex<Option<(Stamp, Loaded)>> = Mutex::new(None);

fn stamp(f: &str) -> Result<Stamp, String> {
    let md = std::fs::metadata(f).map_err(|e| format!("can't read the Mixxx library {f} ({e})"))?;
    // Mixxx writes to a journal next to it while it runs
    let wal = std::fs::metadata(format!("{f}-wal")).ok().and_then(|m| m.modified().ok());
    Ok((f.to_string(), md.modified().ok(), md.len(), wal))
}

fn loaded() -> Result<Option<Loaded>, String> {
    let Some(f) = library_file()? else { return Ok(None) };
    let st = stamp(&f)?;
    let mut g = LOADED.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((_, (n, c))) = g.as_ref().filter(|(s, _)| *s == st) {
        return Ok(Some((n.clone(), c.clone())));
    }
    let nml = load(&f)?;
    let playlists = Nml { entries: nml.entries.clone(), playlists: nml.playlists.clone() };
    let (n, c) = (Arc::new(playlists), Arc::new(Collection::new(nml)));
    *g = Some((st, (n.clone(), c.clone())));
    Ok(Some((n, c)))
}

/// the Mixxx library (Settings → DJ apps), for finding songs by file
pub fn collection() -> Result<Option<Arc<Collection>>, String> {
    Ok(loaded()?.map(|(_, c)| c))
}

/// the Mixxx library with its playlists, as a song-list source
pub fn playlists() -> Result<Option<Arc<Nml>>, String> {
    Ok(loaded()?.map(|(n, _)| n))
}

/// Settings: which DJ app's grids, keys and cues win when more than one knows a song: "traktor"
/// (the default), "mixxx", "serato", "rekordbox", "virtualdj" or "engine"
pub fn preferred() -> String {
    crate::discover::setting_str("dj_prefer").filter(|p| matches!(p.as_str(), "mixxx" | "serato" | "rekordbox" | "virtualdj" | "engine")).unwrap_or_else(|| "traktor".into())
}

/// where a DJ app's collection comes from: none when the app isn't used
pub type CollectionSource = fn() -> Result<Option<Arc<Collection>>, String>;

/// the DJ apps' collections in use, the preferred one first, and what went wrong reading any
pub fn dj_collections() -> (Vec<(&'static str, Arc<Collection>)>, Vec<String>) {
    let mut v = Vec::new();
    let mut problems = Vec::new();
    let apps: [(&str, CollectionSource); 6] = [
        ("Traktor", crate::traktor::collection),
        ("Mixxx", collection),
        ("Serato", crate::serato::collection),
        ("rekordbox", crate::rekordbox_app::collection),
        ("VirtualDJ", crate::virtualdj::collection),
        ("Engine DJ", crate::enginedj::collection),
    ];
    for (app, col) in apps {
        match col() {
            Ok(Some(c)) => v.push((app, c)),
            Ok(None) => {}
            Err(e) => problems.push(format!("{app}'s beat grids and cue points weren't used: {e}")),
        }
    }
    let first = preferred();
    if let Some(i) = v.iter().position(|(app, _)| app.eq_ignore_ascii_case(&first)) {
        let p = v.remove(i);
        v.insert(0, p);
    }
    (v, problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grids_and_keys() {
        // 150 BPM, first beat at frame 11281 (from a real Mixxx library)
        let blob = [0x0A, 0x09, 0x09, 0, 0, 0, 0, 0, 0xC0, 0x62, 0x40, 0x12, 0x03, 0x08, 0x91, 0x58];
        assert_eq!(beatgrid(&blob), Some((150.0, 11281)));
        assert_eq!(beatgrid(&[0x0A, 0x02, 0x09]), None, "cut short");
        assert_eq!(beatgrid(&[]), None);
        assert_eq!(key_name(1).as_deref(), Some("C"));
        assert_eq!(key_name(22).as_deref(), Some("Am"));
        assert_eq!(key_name(13).as_deref(), Some("Cm"));
        assert_eq!(key_name(0), None);
    }

    /// a library from before Mixxx 2.3: no track colours, and cue colours that aren't RGB
    #[test]
    fn old_library_without_colours() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("mixxxdb.sqlite");
        let db = rusqlite::Connection::open(&f).unwrap();
        db.execute_batch(
            "CREATE TABLE track_locations (id INTEGER PRIMARY KEY, location TEXT, filesize INTEGER, fs_deleted INTEGER);
             CREATE TABLE library (id INTEGER PRIMARY KEY, artist TEXT, title TEXT, album TEXT, location INTEGER, bpm REAL, key_id INTEGER, beats BLOB, beats_version TEXT, samplerate INTEGER, mixxx_deleted INTEGER, genre TEXT, comment TEXT, rating INTEGER);
             CREATE TABLE cues (id INTEGER PRIMARY KEY, track_id INTEGER, type INTEGER, position REAL, length REAL, hotcue INTEGER, label TEXT, color INTEGER);
             CREATE TABLE Playlists (id INTEGER PRIMARY KEY, name TEXT, position INTEGER, hidden INTEGER);
             CREATE TABLE PlaylistTracks (id INTEGER PRIMARY KEY, playlist_id INTEGER, track_id INTEGER, position INTEGER);
             CREATE TABLE crates (id INTEGER PRIMARY KEY, name TEXT);
             CREATE TABLE crate_tracks (crate_id INTEGER, track_id INTEGER);
             INSERT INTO track_locations VALUES (1, '/music/a.flac', 2048000, 0);
             INSERT INTO library VALUES (1, 'A', 'One', '', 1, 128.0, 22, NULL, NULL, 44100, 0, NULL, NULL, 3);
             INSERT INTO cues VALUES (1, 1, 1, 88200, 0, 0, 'Drop', 2);",
        )
        .unwrap();
        let nml = load(&f.to_string_lossy()).unwrap();
        let a = &nml.entries["/music/a.flac"];
        assert_eq!((a.bpm, a.rating, a.color, a.cues.len(), a.cues[0].color), (Some(128.0), 3, 0, 1, None));
    }

    #[test]
    fn colours() {
        // Mixxx's own track colours, and rekordbox's pink and purple, as Traktor's 1-7
        let got: Vec<u8> = [0xC50A08, 0xF08821, 0xF8D200, 0x31B82F, 0x42D4F4, 0x0044FF, 0xAF00CC, 0xF870F8, 0x9028E0, 0x808080, 0xffffff, 0x101010]
            .map(traktor_color)
            .to_vec();
        assert_eq!(got, [1, 2, 3, 4, 5, 5, 6, 7, 6, 0, 0, 0]);
    }

    #[test]
    fn mixxx_times() {
        let want = chrono::NaiveDate::from_ymd_opt(2026, 12, 15).unwrap().and_hms_opt(21, 3, 0).unwrap().and_utc();
        for s in ["2026-12-15 21:03:00", "2026-12-15T21:03:00Z", "2026-12-15T21:03:00.000Z", "2026-12-15 21:03:00.123", "2026-12-15T21:03:00+00:00"] {
            assert_eq!(utc(s).map(|t| t.format("%F %R").to_string()), Some(want.format("%F %R").to_string()), "{s}");
        }
        assert_eq!(utc("yesterday"), None);
        assert_eq!(local_day("2026-12-15"), "2026-12-15");
        assert_eq!(local_day(""), "");
    }

    #[test]
    fn live_set_log() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("mixxxdb.sqlite");
        let db = rusqlite::Connection::open(&f).unwrap();
        db.execute_batch(
            "CREATE TABLE track_locations (id INTEGER PRIMARY KEY, location TEXT);
             CREATE TABLE library (id INTEGER PRIMARY KEY, artist TEXT, title TEXT, album TEXT, location INTEGER);
             CREATE TABLE Playlists (id INTEGER PRIMARY KEY, name TEXT, position INTEGER, hidden INTEGER);
             CREATE TABLE PlaylistTracks (id INTEGER PRIMARY KEY, playlist_id INTEGER, track_id INTEGER, position INTEGER, pl_datetime_added TEXT);
             INSERT INTO track_locations VALUES (1, '/music/a.flac'), (2, '/music/Band - Untitled.mp3');
             INSERT INTO library VALUES (1, 'Artist A', 'Song A', 'Album', 1), (2, NULL, NULL, NULL, 2);
             INSERT INTO Playlists VALUES (1, 'Friday', 1, 0), (2, '2025-12-01', 2, 2), (3, '2025-12-15', 3, 2), (4, '2025-12-16', 4, 2);
             INSERT INTO PlaylistTracks VALUES (1, 1, 1, 1, '2026-12-20 10:00:00'),
                 (2, 2, 1, 1, '2025-12-01 20:00:00'),
                 (3, 3, 2, 2, '2025-12-15 21:04:30'), (4, 3, 1, 1, '2025-12-15 21:00:00');",
        )
        .unwrap();
        drop(db);
        // the history session with the newest song (not a playlist, not an empty session), in order
        let v = live_in(&f.to_string_lossy());
        assert_eq!(v["name"], "2025-12-15");
        let got: Vec<(&str, &str, &str)> = v["songs"].as_array().unwrap().iter().map(|x| (x["artist"].as_str().unwrap(), x["title"].as_str().unwrap(), x["at"].as_str().unwrap())).collect();
        assert_eq!(got, [("Artist A", "Song A", "2025-12-15T21:00:00Z"), ("", "Band - Untitled", "2025-12-15T21:04:30Z")]);
        assert_eq!(v["last"], "2025-12-15T21:04:30Z");
        assert!(v["ago"].as_i64().unwrap() > 0);
        // no history yet
        let g = tmp.path().join("empty.sqlite");
        let db = rusqlite::Connection::open(&g).unwrap();
        db.execute_batch(
            "CREATE TABLE track_locations (id INTEGER PRIMARY KEY, location TEXT);
             CREATE TABLE library (id INTEGER PRIMARY KEY, artist TEXT, title TEXT, album TEXT, location INTEGER);
             CREATE TABLE Playlists (id INTEGER PRIMARY KEY, name TEXT, position INTEGER, hidden INTEGER);
             CREATE TABLE PlaylistTracks (id INTEGER PRIMARY KEY, playlist_id INTEGER, track_id INTEGER, position INTEGER, pl_datetime_added TEXT);",
        )
        .unwrap();
        drop(db);
        let v = live_in(&g.to_string_lossy());
        assert_eq!((v["songs"].as_array().map(Vec::len), v["ago"].is_null()), (Some(0), true));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn finds_every_mixxx_library_the_one_used_last_first() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().to_string_lossy().into_owned();
        let at = |dir: &str, secs: u64| {
            let d = join(&home, dir);
            std::fs::create_dir_all(&d).unwrap();
            let f = std::fs::File::options().create(true).append(true).open(join(&d, "mixxxdb.sqlite")).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)).unwrap();
        };
        at(".mixxx", 2_000_000_000);
        at(".mixxx-s8", 1_000_000_000);
        std::fs::create_dir_all(join(&home, ".mixxx-empty")).unwrap(); // no library in it
        assert_eq!(find_libraries_in(&home), vec![join(&home, ".mixxx/mixxxdb.sqlite"), join(&home, ".mixxx-s8/mixxxdb.sqlite")]);
        at(".mixxx-s8", 2_100_000_000);
        assert_eq!(find_libraries_in(&home)[0], join(&home, ".mixxx-s8/mixxxdb.sqlite"), "the one used last");
    }

    #[test]
    fn reads_a_library() {
        let tmp = tempfile::tempdir().unwrap();
        let f = tmp.path().join("mixxxdb.sqlite");
        let db = rusqlite::Connection::open(&f).unwrap();
        db.execute_batch(
            "CREATE TABLE track_locations (id INTEGER PRIMARY KEY, location TEXT, filename TEXT, directory TEXT, filesize INTEGER, fs_deleted INTEGER, needs_verification INTEGER);
             CREATE TABLE library (id INTEGER PRIMARY KEY, artist TEXT, title TEXT, album TEXT, location INTEGER, bpm REAL, key_id INTEGER, beats BLOB, beats_version TEXT, samplerate INTEGER, mixxx_deleted INTEGER, genre TEXT, comment TEXT, rating INTEGER, color INTEGER, timesplayed INTEGER, last_played_at DATETIME);
             CREATE TABLE cues (id INTEGER PRIMARY KEY, track_id INTEGER, type INTEGER, position REAL, length REAL, hotcue INTEGER, label TEXT, color INTEGER);
             CREATE TABLE Playlists (id INTEGER PRIMARY KEY, name TEXT, position INTEGER, hidden INTEGER);
             CREATE TABLE PlaylistTracks (id INTEGER PRIMARY KEY, playlist_id INTEGER, track_id INTEGER, position INTEGER);
             CREATE TABLE crates (id INTEGER PRIMARY KEY, name TEXT);
             CREATE TABLE crate_tracks (crate_id INTEGER, track_id INTEGER);
             INSERT INTO track_locations VALUES (1, '/music/a.flac', 'a.flac', '/music', 2048000, 0, 0), (2, '/music/b.mp3', 'b.mp3', '/music', 1000, 0, 0);
             INSERT INTO library VALUES (1, 'Artist A', 'Song A', 'Album', 1, 150.0, 22, x'0A09090000000000C062401203089158', 'BeatGrid-2.0', 44100, 0, 'Techno', 'peak time · Hype 8', 4, 12913160, 3, '2026-12-13 23:37:12'),
                                        (2, 'Artist B', 'Song B', '', 2, 0, 0, NULL, NULL, 48000, 0, NULL, NULL, NULL, NULL, NULL, NULL);
             INSERT INTO cues VALUES (1, 1, 1, 88200, 0, 0, 'Drop', 12592678), (2, 1, 4, 176400, 88200, 1, '', NULL), (3, 1, 6, 100, 0, -1, '', 0), (4, 1, 2, 4410, 0, -1, '', 16744448);
             INSERT INTO Playlists VALUES (1, 'Friday', 1, 0), (2, 'AutoDJ', 0, 1), (3, '2026-06-29', 2, 2);
             INSERT INTO PlaylistTracks VALUES (1, 1, 2, 1), (2, 1, 1, 2), (3, 3, 1, 1);
             INSERT INTO crates VALUES (1, 'Peak');
             INSERT INTO crate_tracks VALUES (1, 1);",
        )
        .unwrap();
        drop(db);
        let nml = load(&f.to_string_lossy()).unwrap();
        assert_eq!(count_songs(&f.to_string_lossy()), Some(nml.entries.len()));
        let a = &nml.entries["/music/a.flac"];
        assert_eq!((a.bpm, a.key.as_deref(), a.size_kb), (Some(150.0), Some("Am"), 2000));
        assert_eq!((a.genre.as_str(), a.rating, a.hype()), ("Techno", 4, Some(8)));
        let b = &nml.entries["/music/b.mp3"];
        assert_eq!((b.genre.as_str(), b.comment.as_str(), b.rating, b.hype()), ("", "", 0, None));
        let here = chrono::NaiveDate::from_ymd_opt(2026, 12, 13).unwrap().and_hms_opt(23, 37, 12).unwrap().and_utc().with_timezone(&chrono::Local).format("%Y-%m-%d").to_string();
        assert_eq!((a.plays, a.last_played.as_str(), b.plays, b.last_played.as_str()), (3, here.as_str(), 0, ""));
        assert!((a.grid_ms.unwrap() - 11281.0 * 1000.0 / 44100.0).abs() < 0.01);
        // hot cue A at 1 s, a hot loop 2-3 s, the main cue as a memory cue; Mixxx's intro marker left out
        let rb = crate::traktor::cues(a);
        let got: Vec<(u8, u32, Option<u32>, &str)> = rb.iter().map(|c| (c.kind, c.time_ms, c.loop_time_ms, c.comment.as_str())).collect();
        assert_eq!(got, [(1, 1000, None, "Drop"), (2, 2000, Some(3000), ""), (0, 50, None, "")]);
        // the red hot cue stays red; no colour, and the main cue's orange, give rekordbox's own
        let codes: Vec<u8> = rb.iter().map(|c| c.color_code).collect();
        assert_eq!(codes, [crate::traktor::hot_cue_code(0xc02626), 0, 0]);
        let [r, g, bl] = rbl_anlz::cues::export_colour(codes[0], 1);
        assert!(r > 150 && g < 80 && bl < 80, "{codes:?} is red on a player");
        assert_eq!((a.color, b.color), (1, 0), "Mixxx's red track is Traktor's red; none is none");
        let names: Vec<(String, usize)> = crate::traktor::playlists_with_songs(&nml);
        assert_eq!(names, [("Friday".to_string(), 2), ("History / 2026-06-29".to_string(), 1), ("Crates / Peak".to_string(), 1)]);
        let rows = crate::traktor::playlist_rows(&nml, Some("Friday")).unwrap();
        assert_eq!((rows[0].label.as_deref(), rows[1].title.as_str()), (Some("Artist B - Song B"), "Song A"));
        let c = Collection::new(nml);
        assert!(c.find("/elsewhere/a.flac", 2048000).is_some());
        assert!(c.has("/x/other.flac", 1, "artist b", "song b"));
    }
}
