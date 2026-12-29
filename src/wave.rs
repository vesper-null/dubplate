//! The waveform in the song panel: a small overview of the whole song in three bands (lows, mids,
//! highs, coloured the way rekordbox's decks colour theirs), made from the file the first time
//! its panel opens and kept in dubplate's folder, with the song's cue points, loops and beat grid
//! from the DJ app that knows it. Nothing is written into the song or the DJ app.

use crate::paths::{self, join};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};

/// columns in the overview, whatever the song's length
pub const COLS: usize = 720;
/// bumped when the way it's made changes, so saved ones are made again
const VERSION: u32 = 1;
/// overviews kept at most; past that the oldest go (each is about 2 KB)
const KEEP: usize = 5000;
/// samples per block: the overview is put together from blocks once the song's length is known
/// (a file's own idea of its length can be wrong)
const BLOCK: usize = 512;
/// where the lows end and the highs start (Hz)
const LOW_HZ: f32 = 220.0;
const HIGH_HZ: f32 = 2200.0;

/// a song's overview: its length, and for each column the lows, mids and highs, 0-255 on a
/// square-root scale (the loudest column of the song reaches 255; quiet highs still show)
#[derive(Debug, PartialEq)]
pub struct Wave {
    pub secs: f64,
    pub bands: Vec<[u8; 3]>,
}

/// a one-pole filter: its low-pass, or the high-pass that's the rest (6 dB per octave)
struct Pole {
    a: f32,
    y: f32,
}

impl Pole {
    fn new(hz: f32, rate: f32) -> Pole {
        Pole { a: (-std::f32::consts::TAU * hz / rate.max(1.0)).exp(), y: 0.0 }
    }
    fn low(&mut self, x: f32) -> f32 {
        self.y = x + self.a * (self.y - x);
        self.y
    }
    fn high(&mut self, x: f32) -> f32 {
        x - self.low(x)
    }
}

/// how many poles at each band's edges (6 dB per octave each)
const POLES: usize = 3;

/// the three bands, each through its own filters, so a band never takes in another's sound the
/// way subtracting one from another would (the song map's are split elsewhere: crate::songmap)
pub(crate) struct Bands {
    low: [Pole; POLES],
    mid_hp: [Pole; POLES],
    mid_lp: [Pole; POLES],
    high: [Pole; POLES],
}

impl Bands {
    fn new(rate: f32) -> Bands {
        Bands::split_at(rate, LOW_HZ, HIGH_HZ)
    }
    /// lows below `low` Hz, highs above `high`, mids between
    pub(crate) fn split_at(rate: f32, low: f32, high: f32) -> Bands {
        let p = |hz| std::array::from_fn(|_| Pole::new(hz, rate));
        Bands { low: p(low), mid_hp: p(low), mid_lp: p(high), high: p(high) }
    }
    pub(crate) fn run(&mut self, x: f32) -> [f32; 3] {
        let low = |ps: &mut [Pole; POLES], x: f32| ps.iter_mut().fold(x, |v, p| p.low(v));
        let high = |ps: &mut [Pole; POLES], x: f32| ps.iter_mut().fold(x, |v, p| p.high(v));
        let m = high(&mut self.mid_hp, x);
        [low(&mut self.low, x), low(&mut self.mid_lp, m), high(&mut self.high, x)]
    }
}

/// builds an overview from mono samples as they're decoded
pub struct Builder {
    rate: u32,
    bands: Bands,
    /// the block being filled: sums of squares of lows, mids, highs
    acc: [f32; 3],
    n: usize,
    blocks: Vec<[f32; 3]>,
    samples: u64,
}

impl Builder {
    pub fn new(rate: u32) -> Builder {
        let r = rate.max(1) as f32;
        Builder { rate: rate.max(1), bands: Bands::new(r), acc: [0.0; 3], n: 0, blocks: Vec::new(), samples: 0 }
    }

    pub fn push(&mut self, chunk: &[f32]) {
        for &x in chunk {
            let [lo, mid, hi] = self.bands.run(x);
            self.acc[0] += lo * lo;
            self.acc[1] += mid * mid;
            self.acc[2] += hi * hi;
            self.n += 1;
            if self.n == BLOCK {
                self.blocks.push(self.acc);
                self.acc = [0.0; 3];
                self.n = 0;
            }
        }
        self.samples += chunk.len() as u64;
    }

    pub fn finish(mut self) -> Wave {
        if self.n > 0 {
            // the last, short block counts as a whole one at its own level
            let k = BLOCK as f32 / self.n as f32;
            self.blocks.push(self.acc.map(|v| v * k));
        }
        let secs = self.samples as f64 / f64::from(self.rate);
        let nb = self.blocks.len();
        let mut cols = vec![[0f32; 3]; COLS];
        if nb > 0 {
            for (c, col) in cols.iter_mut().enumerate() {
                // the blocks under this column (at least one, so a short song still fills it)
                let a = c * nb / COLS;
                let b = ((c + 1) * nb / COLS).max(a + 1).min(nb);
                let span = &self.blocks[a..b];
                for band in 0..3 {
                    // the loudest block of the column, so a kick shows as tall as it sounds
                    let m = span.iter().map(|x| x[band]).fold(0.0, f32::max);
                    col[band] = (m / BLOCK as f32).sqrt();
                }
            }
        }
        // one scale for the three bands, set by the loudest column of the whole song
        let top = cols.iter().map(|c| (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt()).fold(0.0, f32::max);
        let bands = cols.iter().map(|c| c.map(|v| if top > 0.0 { ((v / top).sqrt() * 255.0).round().clamp(0.0, 255.0) as u8 } else { 0 })).collect();
        Wave { secs, bands }
    }
}

/// read the whole file and make its overview
fn make(path: &str) -> Result<Wave, String> {
    let mut stream = rbl_audio::MonoStream::open(std::path::Path::new(&paths::longp(path))).map_err(|e| format!("can't read the audio ({e})"))?;
    let mut b = Builder::new(stream.sample_rate());
    while let Some((chunk, _)) = stream.next_frames() {
        b.push(chunk);
    }
    if b.samples == 0 {
        return Err("the file has no audio in it".into());
    }
    Ok(b.finish())
}

/// where this exact file's (path, size, date) overview is kept
fn saved_at(path: &str) -> Option<String> {
    let m = std::fs::metadata(paths::longp(path)).ok()?;
    let mtime = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    let h = sha1_smol::Sha1::from(format!("{VERSION}\n{path}\n{}\n{mtime}", m.len())).digest().to_string();
    Some(join(&join(&dir(), &h[..2]), &h[2..]))
}

fn dir() -> String {
    join(&paths::app_dir(), "waves")
}

/// saved: the length (seconds, f64 little-endian), then three bytes a column
fn load(file: &str) -> Option<Wave> {
    let b = std::fs::read(file).ok()?;
    if b.len() != 8 + COLS * 3 {
        return None;
    }
    let secs = f64::from_le_bytes(b[..8].try_into().ok()?);
    Some(Wave { secs, bands: b[8..].as_chunks::<3>().0.to_vec() })
}

fn save(file: &str, w: &Wave) {
    let mut b = Vec::with_capacity(8 + COLS * 3);
    b.extend_from_slice(&w.secs.to_le_bytes());
    for c in &w.bands {
        b.extend_from_slice(c);
    }
    if let Some(d) = std::path::Path::new(file).parent() {
        let _ = std::fs::create_dir_all(d);
    }
    // written beside and moved into place, so a half-written one is never read
    let tmp = format!("{file}.part");
    if std::fs::write(&tmp, &b).is_ok() && std::fs::rename(&tmp, file).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    static SAVED: AtomicUsize = AtomicUsize::new(0);
    if SAVED.fetch_add(1, Ordering::Relaxed) % 100 == 99 {
        tidy(&dir(), KEEP);
    }
}

/// keep the newest `keep` overviews in `root`, and nothing left over from a write that stopped
fn tidy(root: &str, keep: usize) {
    let mut all: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
    for sub in std::fs::read_dir(root).into_iter().flatten().flatten() {
        for f in std::fs::read_dir(sub.path()).into_iter().flatten().flatten() {
            let p = f.path();
            if p.extension().is_some_and(|e| e == "part") {
                // (a write in progress is seconds old; one stopped by a crash is older)
                let old = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|e| e.as_secs() > 600);
                if old {
                    let _ = std::fs::remove_file(&p);
                }
                continue;
            }
            if let Ok(t) = f.metadata().and_then(|m| m.modified()) {
                all.push((t, p));
            }
        }
    }
    if all.len() > keep {
        all.sort();
        for (_, p) in &all[..all.len() - keep] {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// a song's overview, saved or made now
pub fn of(path: &str) -> Result<Wave, String> {
    let file = saved_at(path);
    if let Some(w) = file.as_deref().and_then(load) {
        return Ok(w);
    }
    let w = make(path)?;
    if let Some(f) = file {
        save(&f, &w);
    }
    Ok(w)
}

/// the DJ app's cue points and loops for the song, as the panel draws them: hot cues (numbered
/// 1-8 as Traktor, Mixxx and Serato show them, lettered A-H for rekordbox; in their colour when
/// they have one), memory cues, load points (Mixxx's main cue too) and loops. Everything on a hot
/// cue goes in, as it goes on a stick: Traktor puts its grid marker on hot cue 1 itself, and
/// pressing it jumps there. Fade and grid markers that aren't on one are left out.
pub fn cues(e: &crate::traktor::Entry, letters: bool) -> Vec<Value> {
    let mut out = Vec::new();
    for c in &e.cues {
        let kind = match (c.hotcue, c.kind) {
            (_, 5) if c.len_ms > 0.0 => "loop",
            (Some(_), _) => "hot",
            (None, 3) => "load",
            (None, 0 | 5) => "cue",
            _ => continue,
        };
        let name = match c.name.trim() {
            "AutoGrid" => "Grid",
            "n.n." => "",
            n => n,
        };
        let hot = c.hotcue.map(|h| if letters { json!(char::from(b'A' + h.min(25)).to_string()) } else { json!(h + 1) });
        out.push(json!({
            "kind": kind,
            "at": (c.start_ms.max(0.0) / 1000.0),
            "len": if kind == "loop" { c.len_ms / 1000.0 } else { 0.0 },
            "hot": hot,
            "name": name,
            "color": c.color.filter(|_| c.hotcue.is_some()).map(|rgb| format!("#{rgb:06x}")),
        }));
    }
    out.sort_by(|a, b| a["at"].as_f64().partial_cmp(&b["at"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
    out
}

/// what the song panel draws: the overview, and the cues and beat grid of the first DJ app that
/// knows the song (the one chosen in Settings first, as for sticks)
pub fn view(path: &str, size: u64) -> Value {
    let (apps, _) = crate::mixxx::dj_collections();
    // (find, not find_listed: Serato keeps its cues and grid in the song's own tags)
    let found = apps.iter().find_map(|(name, c)| c.find(path, size).map(|e| (*name, e)));
    let (app, cue_list, grid) = match found {
        Some((name, e)) => {
            let grid = match (e.bpm, e.grid_ms) {
                (Some(bpm), Some(ms)) if crate::traktor::grid_ok(bpm, ms) => json!({"bpm": bpm, "at": ms / 1000.0}),
                _ => Value::Null,
            };
            (json!(name), cues(e, name == "rekordbox"), grid)
        }
        None => (Value::Null, Vec::new(), Value::Null),
    };
    drop(apps);
    // its song map and energy, from its analysis (crate::songmap; none before it's analysed)
    let facts = crate::analysis::facts_of(path);
    let map = facts.as_ref().and_then(|f| f.map.clone());
    let energy = facts.as_ref().and_then(|f| f.energy);
    match of(path) {
        Ok(w) => json!({"secs": w.secs, "cols": COLS, "w": w.bands.iter().flatten().collect::<Vec<_>>(), "app": app, "cues": cue_list, "grid": grid, "map": map, "energy": energy}),
        Err(e) => json!({"error": format!("dubplate {e}."), "app": app, "cues": cue_list, "grid": grid, "map": map, "energy": energy}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, rate: u32, secs: f32, amp: f32) -> Vec<f32> {
        (0..(rate as f32 * secs) as usize).map(|i| amp * (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin()).collect()
    }

    #[test]
    fn bands_and_length() {
        // a low tone, then a high one at half the level, then silence: 3 s each
        let rate = 44100;
        let mut b = Builder::new(rate);
        b.push(&tone(60.0, rate, 3.0, 0.8));
        b.push(&tone(8000.0, rate, 3.0, 0.4));
        b.push(&vec![0.0; rate as usize * 3]);
        let w = b.finish();
        assert!((w.secs - 9.0).abs() < 0.01, "{}", w.secs);
        assert_eq!(w.bands.len(), COLS);
        let first = w.bands[COLS / 6];
        let second = w.bands[COLS / 2];
        let last = w.bands[COLS - 10];
        // the low tone is in the lows, near the top of the scale
        assert!(first[0] > 200 && first[1] < 40 && first[2] < 10, "{first:?}");
        // the high tone in the highs, lower than the low one (half the level, and the filters'
        // edges take a little)
        assert!(second[2] > 60 && second[2] < 140 && second[1] < second[2] / 4 && second[0] < 5, "{second:?}");
        assert_eq!(last, [0, 0, 0]);
    }

    #[test]
    fn short_and_silent_songs() {
        // shorter than one column per block: every column still has a value
        let mut b = Builder::new(8000);
        b.push(&tone(100.0, 8000, 0.05, 0.5));
        let w = b.finish();
        assert_eq!(w.bands.len(), COLS);
        assert!(w.bands.iter().all(|c| c[0] > 0));
        let mut b = Builder::new(44100);
        b.push(&[0.0; 1000]);
        assert!(b.finish().bands.iter().all(|c| *c == [0, 0, 0]));
    }

    #[test]
    fn saved_and_tidied() {
        let d = std::env::temp_dir().join(format!("dubplate-wave-{}", std::process::id()));
        let root = d.to_string_lossy().to_string();
        let w = Wave { secs: 201.5, bands: (0..COLS).map(|i| [i as u8, 7, 9]).collect() };
        for (i, name) in ["aa/one", "aa/two", "bb/three"].iter().enumerate() {
            let f = join(&root, name);
            save(&f, &w);
            assert_eq!(load(&f).as_ref(), Some(&w));
            let t = std::time::SystemTime::now() - std::time::Duration::from_secs(100 - i as u64 * 10);
            std::fs::File::options().write(true).open(&f).unwrap().set_modified(t).unwrap();
        }
        // a damaged one isn't taken
        std::fs::write(join(&root, "bb/four"), b"short").unwrap();
        assert!(load(&join(&root, "bb/four")).is_none());
        std::fs::remove_file(join(&root, "bb/four")).unwrap();
        tidy(&root, 2);
        assert!(load(&join(&root, "aa/one")).is_none(), "the oldest goes");
        assert!(load(&join(&root, "aa/two")).is_some() && load(&join(&root, "bb/three")).is_some());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cue_points() {
        use crate::traktor::{Cue, Entry};
        let c = |name: &str, kind: u8, start_ms: f64, len_ms: f64, hotcue: Option<u8>, color: Option<u32>| Cue { name: name.into(), kind, start_ms, len_ms, hotcue, color };
        let e = Entry {
            cues: vec![
                c("Drop", 0, 64_000.0, 0.0, Some(1), Some(0xc02626)),
                c("AutoGrid", 4, 120.0, 0.0, None, None),
                c("AutoGrid", 4, 92.5, 0.0, Some(0), None),
                c("n.n.", 0, 1_000.0, 0.0, None, None),
                c("Main", 3, 2_000.0, 0.0, None, None),
                c("", 5, 96_000.0, 4_000.0, Some(2), None),
                c("fade", 2, 200_000.0, 0.0, None, None),
            ],
            ..Default::default()
        };
        let v = cues(&e, false);
        let got: Vec<(String, f64, Option<u64>, String)> = v.iter().map(|x| (x["kind"].as_str().unwrap().into(), x["at"].as_f64().unwrap(), x["hot"].as_u64(), x["name"].as_str().unwrap().into())).collect();
        // Traktor's grid marker on hot cue 1 is one (as on a stick); the one on no hot cue isn't
        assert_eq!(
            got,
            vec![
                ("hot".into(), 0.0925, Some(1), "Grid".into()),
                ("cue".into(), 1.0, None, "".into()),
                ("load".into(), 2.0, None, "Main".into()),
                ("hot".into(), 64.0, Some(2), "Drop".into()),
                ("loop".into(), 96.0, Some(3), "".into())
            ]
        );
        assert_eq!(v[3]["color"], "#c02626");
        assert_eq!(v[4]["len"], 4.0);
        // rekordbox's hot cues are lettered
        let v = cues(&e, true);
        assert_eq!((v[0]["hot"].as_str(), v[3]["hot"].as_str()), (Some("A"), Some("B")));
    }
}
