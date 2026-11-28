//! BPM, key and loudness for every song in the library. The same analysis rekordbox sticks get
//! (rbxport's, with the same settings, so the page and the stick agree), plus a loudness meter
//! (EBU R128). Only the results are kept, a few hundred bytes a song, until the file changes:
//! the stick's waveforms are made when a song goes on a stick.

use crate::paths::{self, join};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

/// what the analysis found in one song
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub bpm: f32,
    /// "Ebm", "F#" (rekordbox's names), "" when no key was heard
    pub key: String,
    /// "2A"
    pub camelot: String,
    /// integrated loudness, LUFS
    pub lufs: Option<f32>,
    /// loudness range, LU
    pub lra: Option<f32>,
    pub secs: f32,
}

/// one file's analysis, valid while the file has this size and date
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Entry {
    size: u64,
    mtime: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    facts: Option<Facts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[derive(Default)]
struct Store {
    map: HashMap<String, Entry>,
    loaded: bool,
    unsaved: usize,
}

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(Default::default);

fn store_file() -> String {
    join(&paths::app_dir(), "library-facts.json")
}

fn with_store<T>(f: impl FnOnce(&mut Store) -> T) -> T {
    let mut s = STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !s.loaded {
        s.loaded = true;
        if let Ok(b) = std::fs::read(store_file()) {
            s.map = serde_json::from_slice(&b).unwrap_or_default();
        }
    }
    f(&mut s)
}

fn save_store() {
    let bytes = with_store(|s| {
        s.unsaved = 0;
        serde_json::to_vec(&s.map).ok()
    });
    if let Some(b) = bytes {
        let _ = std::fs::create_dir_all(paths::app_dir());
        let _ = paths::write_atomic(&store_file(), &b);
    }
}

fn stamp(path: &str) -> Option<(u64, u64)> {
    let m = std::fs::metadata(paths::longp(path)).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some((m.len(), t))
}

/// the song's analysis, if it has one for the file as it is now: Ok(facts), Err(why it couldn't
/// be analysed), or None (not analysed yet)
pub fn lookup(path: &str, size: u64, mtime: u64) -> Option<Result<Facts, String>> {
    with_store(|s| {
        let e = s.map.get(path).filter(|e| e.size == size && e.mtime == mtime)?;
        Some(match (&e.facts, &e.error) {
            (Some(f), _) => Ok(f.clone()),
            (None, Some(err)) => Err(err.clone()),
            (None, None) => Err("not analysed".into()),
        })
    })
}

/// the same, looking the file up on disk
pub fn facts_of(path: &str) -> Option<Facts> {
    let (size, mtime) = stamp(path)?;
    lookup(path, size, mtime)?.ok()
}

fn record(path: &str, size: u64, mtime: u64, r: Result<Facts, String>) {
    let save = with_store(|s| {
        let (facts, error) = match r {
            Ok(f) => (Some(f), None),
            Err(e) => (None, Some(e)),
        };
        s.map.insert(path.to_string(), Entry { size, mtime, facts, error });
        s.unsaved += 1;
        s.unsaved >= 50
    });
    if save {
        save_store();
    }
}

/// Camelot code for a key name ("Ebm" → "2A"), as rbxport computes it
pub fn camelot(name: &str) -> String {
    const NAMES: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];
    let (root, minor) = match name.strip_suffix('m') {
        Some(r) => (r, true),
        None => (name, false),
    };
    let Some(tonic) = NAMES.iter().position(|n| *n == root) else { return String::new() };
    let anchor = if minor { 8 } else { 11 };
    let number = ((tonic as i32 - anchor).rem_euclid(12) * 7).rem_euclid(12) + 1;
    format!("{number}{}", if minor { 'A' } else { 'B' })
}

/// keys that mix well with `c` on the Camelot wheel: itself, one step either way, and its
/// relative major / minor
pub fn compatible(c: &str) -> Vec<String> {
    let (n, l) = c.split_at(c.len().saturating_sub(1));
    let Ok(n) = n.parse::<i32>() else { return Vec::new() };
    let other = if l == "A" { "B" } else { "A" };
    let wrap = |k: i32| (k - 1).rem_euclid(12) + 1;
    vec![c.to_string(), format!("{}{l}", wrap(n + 1)), format!("{}{l}", wrap(n - 1)), format!("{n}{other}")]
}

/// analyse one file: BPM, key, loudness and length
pub fn analyse(path: &str) -> Result<Facts, String> {
    let mut stream = rbl_audio::MonoStream::open(std::path::Path::new(&paths::longp(path))).map_err(|e| format!("can't read the audio ({e})"))?;
    let rate = stream.sample_rate();
    let cap = (crate::rekordbox::DECODE_CAP_SECS * f64::from(rate)) as usize;
    let mut head: Vec<f32> = Vec::with_capacity(stream.expected_frames().map_or(1 << 22, |f| usize::try_from(f).unwrap_or(cap)).min(cap));
    let mut meter = ebur128::EbuR128::new(1, rate, ebur128::Mode::I | ebur128::Mode::LRA).ok();
    let mut frames_total: u64 = 0;
    while let Some((chunk, _stereo)) = stream.next_frames() {
        frames_total += chunk.len() as u64;
        if let Some(m) = meter.as_mut() {
            if m.add_frames_f32(chunk).is_err() {
                meter = None;
            }
        }
        if head.len() < cap {
            let take = chunk.len().min(cap - head.len());
            head.extend_from_slice(&chunk[..take]);
        }
    }
    if head.is_empty() {
        return Err("the file has no audio in it".into());
    }
    let analysis = rbl_analysis::analyse_with(&head, rate, rbl_analysis::AnalysisPreset::Rekordbox.options());
    let finite = |v: f64| (v.is_finite() && v > -70.0).then_some(v as f32);
    let (lufs, lra) = meter.map_or((None, None), |m| (m.loudness_global().ok().and_then(finite), m.loudness_range().ok().filter(|v| v.is_finite()).map(|v| v as f32)));
    let key = analysis.key.as_ref();
    Ok(Facts {
        bpm: analysis.tempo.bpm as f32,
        key: key.map(|k| k.name.clone()).unwrap_or_default(),
        camelot: key.map(rbl_analysis::MusicalKey::camelot).unwrap_or_default(),
        lufs,
        lra,
        secs: frames_total as f32 / rate.max(1) as f32,
    })
}

// ---------------------------------------------------------------------------- the job

#[derive(Serialize, Clone, Default)]
pub struct Job {
    pub running: bool,
    pub paused: bool,
    pub done: usize,
    pub total: usize,
    pub errors: usize,
    /// the songs being analysed right now
    pub current: Vec<String>,
    /// about how long the rest takes, in seconds
    pub eta: Option<u64>,
    /// what was asked for: "the whole library", or a folder
    pub scope: String,
    #[serde(skip)]
    started: Option<std::time::Instant>,
}

static JOB: LazyLock<Mutex<Job>> = LazyLock::new(Default::default);
static PAUSE: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

pub fn job() -> Job {
    let mut j = JOB.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    j.paused = PAUSE.load(Ordering::SeqCst);
    if let (Some(t), true) = (j.started, j.done > 0 && j.running) {
        let per = t.elapsed().as_secs_f64() / j.done as f64;
        j.eta = Some((per * (j.total - j.done) as f64).round() as u64);
    }
    j
}

pub fn pause(on: bool) {
    PAUSE.store(on, Ordering::SeqCst);
}

pub fn stop() {
    STOP.store(true, Ordering::SeqCst);
    PAUSE.store(false, Ordering::SeqCst);
}

/// the files of `all` that have no analysis for their current state
pub fn todo(all: &[(String, u64, u64)]) -> Vec<String> {
    with_store(|s| all.iter().filter(|(p, size, mtime)| !s.map.get(p).is_some_and(|e| e.size == *size && e.mtime == *mtime)).map(|(p, _, _)| p.clone()).collect())
}

/// analyse these files, several at a time, in the background
pub fn start(paths: Vec<String>, scope: &str) -> Result<usize, String> {
    let mut j = JOB.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if j.running {
        return Err("The library is already being analysed.".into());
    }
    *j = Job { running: true, total: paths.len(), scope: scope.to_string(), started: Some(std::time::Instant::now()), ..Default::default() };
    drop(j);
    STOP.store(false, Ordering::SeqCst);
    PAUSE.store(false, Ordering::SeqCst);
    let n = paths.len();
    std::thread::spawn(move || {
        let next = AtomicUsize::new(0);
        let workers = crate::rekordbox::analysis_workers().min(paths.len().max(1));
        std::thread::scope(|sc| {
            for _ in 0..workers {
                sc.spawn(|| loop {
                    while PAUSE.load(Ordering::SeqCst) && !STOP.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(300));
                    }
                    if STOP.load(Ordering::SeqCst) {
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(p) = paths.get(i) else { break };
                    let Some((size, mtime)) = stamp(p) else {
                        JOB.lock().unwrap_or_else(std::sync::PoisonError::into_inner).done += 1;
                        continue; // gone since
                    };
                    let name = paths::basename(p).to_string();
                    JOB.lock().unwrap_or_else(std::sync::PoisonError::into_inner).current.push(name.clone());
                    // a file that trips up the decoder is recorded as unreadable, the rest go on
                    let r = std::panic::catch_unwind(|| analyse(p)).unwrap_or_else(|_| Err("dubplate couldn't analyse this file (it may be damaged)".into()));
                    let failed = r.is_err();
                    record(p, size, mtime, r);
                    let mut j = JOB.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    j.done += 1;
                    j.errors += usize::from(failed);
                    if let Some(k) = j.current.iter().position(|c| *c == name) {
                        j.current.remove(k);
                    }
                });
            }
        });
        save_store();
        let mut j = JOB.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        j.running = false;
        j.current.clear();
        PAUSE.store(false, Ordering::SeqCst);
    });
    Ok(n)
}

/// "Analyse new songs automatically" (Settings → Analysis), off unless the user turns it on
pub fn auto_on() -> bool {
    crate::discover::load_settings().get("analysis_auto").and_then(Value::as_bool).unwrap_or(false)
}

/// with the setting on: every minute, analyse songs that are new or changed (after a scan)
pub fn auto_loop(lib: std::sync::Arc<crate::library::Library>) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_secs(60));
        if !auto_on() || !lib.is_ready() || lib.scanning.load(Ordering::SeqCst) || job().running {
            continue;
        }
        let todo = todo(&lib.file_stamps());
        if !todo.is_empty() {
            let _ = start(todo, "new songs");
        }
    });
}

// ---------------------------------------------------------------------------- for the page

/// is Traktor's value for this song different from dubplate's? (BPM by more than one beat,
/// leaving out half / double time, or another key)
fn differs(f: &Facts, tk: &crate::traktor::Entry) -> bool {
    let bpm = tk.bpm.is_some_and(|t| {
        let ours = f64::from(f.bpm);
        ours > 0.0 && [t, t * 2.0, t / 2.0].iter().all(|x| (x - ours).abs() > 1.0)
    });
    let key = tk.key.as_deref().is_some_and(|k| !f.camelot.is_empty() && camelot(k) != f.camelot);
    bpm || key
}

/// one song for the Library view
#[derive(Serialize)]
pub struct Row {
    pub path: String,
    pub rel: String,
    pub artist: String,
    pub title: String,
    pub album: String,
    pub ext: String,
    pub size: u64,
    #[serde(flatten)]
    pub facts: Option<Facts>,
    pub error: Option<String>,
    /// Traktor's BPM and key for the song, when the collection has it
    pub tk_bpm: Option<f64>,
    pub tk_key: Option<String>,
    pub tk_cues: usize,
    pub differs: bool,
}

/// the Library view's numbers and charts, and a page of songs: `q` words to look for, `bpm`
/// a range, `keys` Camelot codes, `show` all | todo | differs | errors, `sort` title | bpm | key
/// | lufs | secs
pub fn library(lib: &crate::library::Library, b: &Value) -> Value {
    let s = |k: &str| b.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let n = |k: &str| b.get(k).and_then(Value::as_f64);
    let q: Vec<String> = crate::text::tokens(&s("q"));
    let keys: Vec<String> = b.get("keys").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    let (lo, hi) = (n("bpm_min"), n("bpm_max"));
    let show = s("show");
    let traktor = crate::traktor::collection().ok().flatten();
    let mut rows: Vec<Row> = Vec::new();
    let (mut total, mut analysed, mut errors, mut differ) = (0usize, 0usize, 0usize, 0usize);
    let mut bins = [0usize; 23]; // 70-185 BPM in 5s
    let mut key_counts: HashMap<String, usize> = HashMap::new();
    with_store(|st| {
        lib.each(|t| {
            total += 1;
            let e = st.map.get(&t.path).filter(|e| e.size == t.size && e.mtime == t.mtime);
            let facts = e.and_then(|e| e.facts.clone());
            let error = e.and_then(|e| e.error.clone());
            let tk = traktor.as_ref().and_then(|c| c.find(&t.path, t.size));
            let dif = matches!((&facts, tk), (Some(f), Some(tk)) if differs(f, tk));
            if let Some(f) = &facts {
                analysed += 1;
                if f.bpm >= 70.0 {
                    bins[(((f.bpm - 70.0) / 5.0) as usize).min(22)] += 1;
                }
                if !f.camelot.is_empty() {
                    *key_counts.entry(f.camelot.clone()).or_default() += 1;
                }
            }
            errors += usize::from(error.is_some());
            differ += usize::from(dif);
            let keep = match show.as_str() {
                "todo" => e.is_none(),
                "differs" => dif,
                "errors" => error.is_some(),
                _ => true,
            } && (q.is_empty() || {
                let hay = crate::text::norm(&format!("{} {} {} {}", t.artist, t.title, t.album, t.rel));
                q.iter().all(|w| hay.contains(w.as_str()))
            }) && (lo.is_none() && hi.is_none() || facts.as_ref().is_some_and(|f| lo.is_none_or(|l| f64::from(f.bpm) >= l) && hi.is_none_or(|h| f64::from(f.bpm) <= h)))
                && (keys.is_empty() || facts.as_ref().is_some_and(|f| keys.contains(&f.camelot)));
            if keep {
                rows.push(Row {
                    path: t.path.clone(),
                    rel: t.rel.clone(),
                    artist: t.artist.clone(),
                    title: t.title.clone(),
                    album: t.album.clone(),
                    ext: t.ext.clone(),
                    size: t.size,
                    facts,
                    error,
                    tk_bpm: tk.and_then(|e| e.bpm),
                    tk_key: tk.and_then(|e| e.key.clone()),
                    tk_cues: tk.map_or(0, |e| crate::traktor::cues(e).len()),
                    differs: dif,
                });
            }
        });
    });
    let desc = b.get("desc").and_then(Value::as_bool).unwrap_or(false);
    let num = |r: &Row, f: fn(&Facts) -> f32| r.facts.as_ref().map_or(f32::MAX, f);
    match s("sort").as_str() {
        "bpm" => rows.sort_by(|a, b| num(a, |f| f.bpm).total_cmp(&num(b, |f| f.bpm))),
        "key" => rows.sort_by_key(|r| r.facts.as_ref().map_or((99, 'Z'), |f| (f.camelot.trim_end_matches(['A', 'B']).parse::<u8>().unwrap_or(99), f.camelot.chars().last().unwrap_or('Z')))),
        "lufs" => rows.sort_by(|a, b| num(b, |f| f.lufs.unwrap_or(-99.0)).total_cmp(&num(a, |f| f.lufs.unwrap_or(-99.0)))),
        "secs" => rows.sort_by(|a, b| num(a, |f| f.secs).total_cmp(&num(b, |f| f.secs))),
        _ => rows.sort_by_cached_key(|r| (r.artist.to_lowercase(), r.title.to_lowercase())),
    }
    if desc {
        rows.reverse();
    }
    let matched = rows.len();
    let offset = b.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let limit = b.get("limit").and_then(Value::as_u64).unwrap_or(100).min(500) as usize;
    let page: Vec<Row> = rows.into_iter().skip(offset).take(limit).collect();
    let mut keys_sorted: Vec<(String, usize)> = key_counts.into_iter().collect();
    keys_sorted.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    json!({
        "total": total, "analysed": analysed, "errors": errors, "differs": differ, "traktor": traktor.is_some(),
        "bpm_bins": bins, "keys": keys_sorted, "matched": matched, "rows": page, "job": job(), "auto": auto_on(),
    })
}

/// songs from the library that would fit a set: BPM close to the set's, keys next to the set's on
/// the Camelot wheel, about as loud. Best first.
pub fn fits(lib: &crate::library::Library, set: &[String], limit: usize) -> Value {
    let mine: Vec<Facts> = set.iter().filter_map(|p| facts_of(p)).collect();
    if mine.is_empty() {
        return json!({"rows": [], "why": "none of these songs is analysed yet"});
    }
    let lo = mine.iter().map(|f| f.bpm).fold(f32::MAX, f32::min) * 0.97;
    let hi = mine.iter().map(|f| f.bpm).fold(0.0_f32, f32::max) * 1.03;
    let mut wheel: HashMap<String, u8> = HashMap::new(); // Camelot code -> 0 the same key, 1 a neighbour
    for f in &mine {
        for (k, c) in compatible(&f.camelot).into_iter().enumerate() {
            let rank = u8::from(k > 0);
            wheel.entry(c).and_modify(|r| *r = (*r).min(rank)).or_insert(rank);
        }
    }
    let mut loud: Vec<f32> = mine.iter().filter_map(|f| f.lufs).collect();
    loud.sort_by(f32::total_cmp);
    let mid = loud.get(loud.len() / 2).copied();
    let set_paths: std::collections::HashSet<&String> = set.iter().collect();
    let mut found: Vec<(f32, Value)> = Vec::new();
    with_store(|st| {
        lib.each(|t| {
            if set_paths.contains(&t.path) {
                return;
            }
            let Some(f) = st.map.get(&t.path).filter(|e| e.size == t.size && e.mtime == t.mtime).and_then(|e| e.facts.as_ref()) else { return };
            if f.bpm < lo || f.bpm > hi {
                return;
            }
            let Some(rank) = wheel.get(&f.camelot) else { return };
            let near_bpm = mine.iter().map(|m| (m.bpm - f.bpm).abs() / m.bpm.max(1.0)).fold(f32::MAX, f32::min);
            let loud_gap = match (mid, f.lufs) {
                (Some(m), Some(l)) => (m - l).abs(),
                _ => 3.0,
            };
            if loud_gap > 6.0 {
                return;
            }
            let score = f32::from(*rank) + near_bpm * 20.0 + loud_gap / 3.0;
            found.push((score, json!({
                "path": t.path, "rel": t.rel, "name": t.name, "ext": t.ext, "artist": t.artist, "album": t.album, "title": t.title, "size": t.size, "score": 1.0,
                "bpm": f.bpm, "key": f.key, "camelot": f.camelot, "lufs": f.lufs, "secs": f.secs,
            })));
        });
    });
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.truncate(limit);
    json!({"rows": found.into_iter().map(|(_, v)| v).collect::<Vec<_>>(), "bpm": [lo, hi], "keys": wheel.keys().collect::<Vec<_>>()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camelot_names() {
        assert_eq!(camelot("Am"), "8A");
        assert_eq!(camelot("C"), "8B");
        assert_eq!(camelot("Ebm"), "2A");
        assert_eq!(camelot("Abm"), "1A");
        assert_eq!(camelot("B"), "1B");
        assert_eq!(camelot("F#m"), "11A");
        assert_eq!(camelot("x"), "");
        // the same as rbxport's own
        for tonic in 0..12u8 {
            for minor in [false, true] {
                let k = rbl_analysis::MusicalKey { name: String::new(), tonic, minor };
                const N: [&str; 12] = ["C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];
                assert_eq!(camelot(&format!("{}{}", N[tonic as usize], if minor { "m" } else { "" })), k.camelot());
            }
        }
    }

    #[test]
    fn neighbours_on_the_wheel() {
        assert_eq!(compatible("8A"), ["8A", "9A", "7A", "8B"]);
        assert_eq!(compatible("12B"), ["12B", "1B", "11B", "12A"]);
        assert_eq!(compatible("1A"), ["1A", "2A", "12A", "1B"]);
        assert!(compatible("").is_empty());
    }

    #[test]
    fn traktor_differs_but_not_for_half_time() {
        let f = Facts { bpm: 128.0, camelot: "8A".into(), key: "Am".into(), ..Default::default() };
        let tk = |bpm: f64, key: &str| crate::traktor::Entry { bpm: Some(bpm), key: Some(key.into()), ..Default::default() };
        assert!(!differs(&f, &tk(128.4, "Am")));
        assert!(!differs(&f, &tk(64.0, "Am")), "half time is the same tempo");
        assert!(differs(&f, &tk(124.0, "Am")));
        assert!(differs(&f, &tk(128.0, "Em")));
    }
}
