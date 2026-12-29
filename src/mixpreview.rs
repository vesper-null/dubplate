//! Hear a transition before you play it: the mix from one song of a set into the next, made the
//! way a DJ would do it on the decks, as a short WAV for the page to play.
//!
//! Both songs play at the set's tempo (or the new one at the song before's), beat-matched on
//! their song maps' beat grids (crate::songmap), with key lock on or off as the set says. The new
//! song comes in on its first beat, timed so that the old one's beat ends where the mix does:
//! a few bars of the song before, then the two together (the new one with its lows cut, a bass
//! swap halfway, the old one fading out), then a few bars of the new one alone. How long they
//! play together comes from the old song's outro and the new one's intro (the room each has to
//! mix in), or from the bars asked for.

use crate::paths::{self, join};
use crate::songmap::Map;
use serde_json::{json, Value};
use std::path::Path;

/// the preview's sample rate
const RATE: u32 = 44_100;
/// bars of the song before heard ahead of the mix, and of the new one after it
const PRE: u16 = 8;
const POST: u16 = 8;
/// the mix lengths offered, in bars
pub const LENGTHS: [u16; 3] = [8, 16, 32];
/// where the lows are cut for the bass swap (Hz)
const LOWS: f64 = 200.0;
/// how far from its own tempo a song is taken (a speed of 0.6 to 1.6)
const MOST: f64 = 0.6;
/// previews kept in the cache folder (each about 10 MB)
const KEEP: usize = 24;
/// changes when the sound of a preview changes: the old ones are made again
const VERSION: u32 = 1;

/// which of the two songs a problem is with
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Which {
    Before,
    Next,
}

/// how the mix goes, in bars of each song's map (bar 1 is the first)
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct Plan {
    /// bars the two play together; chosen from their outro and intro (`auto`) or asked for
    pub len: u16,
    pub auto: bool,
    /// the lengths of LENGTHS that both songs have the beat for
    pub fits: Vec<u16>,
    /// bars of the song before heard first, and of the new one after the mix
    pub pre: u16,
    pub post: u16,
    /// the song before: the bar the preview starts on, the first bar of the mix, its last bar
    /// of beat (where the mix ends)
    pub a_from: u16,
    pub a_in: u16,
    pub a_last: u16,
    /// the new song's bar that comes in at `a_in` (its first bar of beat)
    pub b_in: u16,
    /// bars into the mix that the lows swap over
    pub swap: u16,
}

fn total(m: &Map) -> u32 {
    m.parts.iter().map(|p| u32::from(p[0])).sum()
}

/// a map's first and last bar of beat (None: no steady beat in it)
fn beat_bars(m: &Map) -> Option<(u16, u16)> {
    if !m.parts.iter().any(|p| p[1] == 1) {
        return None;
    }
    let first = u32::from(m.lead) + 1;
    let last = total(m).saturating_sub(u32::from(m.tail));
    (last >= first).then(|| (first.min(u32::from(u16::MAX)) as u16, last.min(u32::from(u16::MAX)) as u16))
}

/// the room to mix out of a song (its outro: the beat after its last break; all of its beat
/// when it has no break) and into one (its intro)
fn room(m: &Map, out: bool) -> u16 {
    let Some((first, last)) = beat_bars(m) else { return 0 };
    if m.breaks.is_empty() {
        return last - first + 1;
    }
    if out { m.outro } else { m.intro }
}

/// how the mix from `a` into `b` goes, `bars` long (0: as long as their outro and intro allow,
/// 8, 16 or 32)
pub fn plan(a: &Map, b: &Map, bars: u16) -> Result<Plan, Which> {
    let (_, a_last) = beat_bars(a).ok_or(Which::Before)?;
    let (b_in, b_last) = beat_bars(b).ok_or(Which::Next)?;
    let a_first = beat_bars(a).map_or(1, |x| x.0);
    // (never longer than either song's beat)
    let most = (a_last - a_first + 1).min(b_last - b_in + 1);
    let fits: Vec<u16> = LENGTHS.iter().copied().filter(|&n| n <= most).collect();
    let (len, auto) = if bars > 0 {
        (bars.clamp(4, 64).min(most), false)
    } else {
        let r = room(a, true).min(room(b, false));
        (LENGTHS.iter().rev().copied().find(|&n| n <= r).unwrap_or(LENGTHS[0]).min(most), true)
    };
    let a_in = a_last - len + 1;
    let pre = PRE.min(a_in - 1);
    let after = total(b) - (u32::from(b_in) + u32::from(len) - 1);
    let post = u32::from(POST).min(after) as u16;
    // the swap on a 4-bar line halfway (a short mix: halfway)
    let swap = if len >= 8 { len / 2 / 4 * 4 } else { len / 2 };
    Ok(Plan { len, auto, fits, pre, post, a_from: a_in - pre, a_in, a_last, b_in, swap })
}

/// a song's map at the tempo nearest `tempo` that it can be played at (its own, or double or half
/// time: a 72 BPM song under a 145 BPM one plays a beat to every two), and how much faster than
/// that it has to play
fn fitted(m: &Map, tempo: f64) -> (Map, f64, f64) {
    let own = 240.0 / f64::from(m.bar.max(0.01));
    let mut k = 1.0;
    for c in [2.0, 0.5] {
        if (tempo / (own * c)).ln().abs() < (tempo / (own * k)).ln().abs() {
            k = c;
        }
    }
    let m = if k == 1.0 { m.clone() } else { m.at_tempo((own * k) as f32) };
    let speed = tempo / (240.0 / f64::from(m.bar.max(0.01)));
    (m, speed, k)
}

// ---------------------------------------------------------------------------- sound

/// part of a song's sound, as stereo at its own rate: frame k is the file's frame `at` + k (on the
/// analysis's timeline, where its map's bars are)
struct Part {
    at: i64,
    rate: u32,
    frames: Vec<[f32; 2]>,
}

/// the song's sound from `from` to `to` seconds (silence where that's outside the song)
fn part(path: &str, from: f64, to: f64) -> Result<Part, String> {
    let mut s = rbl_audio::MonoStream::open(Path::new(&paths::longp(path))).map_err(|e| format!("can't read the audio ({e})"))?;
    let rate = s.sample_rate().max(1);
    let i0 = (from * f64::from(rate)).floor() as i64;
    let i1 = (to * f64::from(rate)).ceil() as i64;
    let mut frames = Vec::with_capacity(usize::try_from(i1 - i0).unwrap_or(0));
    if i0 < 0 {
        frames.resize(usize::try_from((-i0).min(i1 - i0).max(0)).unwrap_or(0), [0.0; 2]);
    }
    let mut pos = 0i64;
    while pos < i1 {
        let Some((_, st)) = s.next_frames() else { break };
        let n = st.len() as i64;
        let (a, b) = ((i0 - pos).clamp(0, n) as usize, (i1 - pos).clamp(0, n) as usize);
        frames.extend(st[a..b].iter().map(|f| [f32::from(f[0]) / 32768.0, f32::from(f[1]) / 32768.0]));
        pos += n;
    }
    Ok(Part { at: i0, rate, frames })
}

/// the frames of `x` at a place between two of them (Catmull-Rom; silence outside)
fn cubic(x: &[[f32; 2]], p: f64) -> [f32; 2] {
    let i = p.floor() as i64;
    let t = (p - p.floor()) as f32;
    let at = |k: i64| if k < 0 || k >= x.len() as i64 { [0.0; 2] } else { x[k as usize] };
    let (a, b, c, d) = (at(i - 1), at(i), at(i + 1), at(i + 2));
    let f = |a: f32, b: f32, c: f32, d: f32| b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)));
    [f(a[0], b[0], c[0], d[0]), f(a[1], b[1], c[1], d[1])]
}

/// `n` frames of `x` from frame `i0` on, `speed` times as fast but at the same pitch (key lock),
/// by WSOLA: pieces of about 40 ms laid down every 20 ms, each taken from where the song should
/// be by then, moved by up to 8 ms to line up with how the piece before carries on (so beats and
/// tones stay whole instead of smearing). Moved mostly one way: the piece that carries on best
/// is the one just after the last, which falls behind (faster) or runs ahead (slower) of where the
/// song should be, and taking it every time would leave the whole song 8 ms late or early; this
/// way it stays within 2 ms
fn stretch(x: &[[f32; 2]], i0: i64, speed: f64, rate: u32, n: usize) -> Vec<[f32; 2]> {
    let len = ((f64::from(rate) * 0.040) as usize) & !1;
    let hop = len / 2;
    let tol = (f64::from(rate) * 0.008) as i64;
    let win: Vec<f32> = (0..len).map(|k| (0.5 - 0.5 * (std::f64::consts::TAU * k as f64 / len as f64).cos()) as f32).collect();
    let at = |i: i64| if i < 0 || i >= x.len() as i64 { [0.0; 2] } else { x[i as usize] };
    let mono = |i: i64| {
        let f = at(i);
        f[0] + f[1]
    };
    let mut out = vec![[0.0f32; 2]; n + len];
    let mut prev = i0;
    let mut m = 0usize;
    while m * hop < n {
        let o = m * hop;
        let nominal = i0 + (o as f64 * speed).round() as i64;
        let pos = if m == 0 {
            nominal
        } else {
            // how the piece before carries on: the place most like it, near where the song should be
            let want = prev + hop as i64;
            let (mut best, mut bd) = (f32::MIN, 0i64);
            let (lo, hi) = if speed > 1.0 { (-tol / 4, tol) } else { (-tol, tol / 4) };
            let mut d = lo;
            while d <= hi {
                let c = nominal + d;
                let mut s = 0.0f32;
                let mut k = 0i64;
                while k < len as i64 {
                    s += mono(c + k) * mono(want + k);
                    k += 8;
                }
                if s > best {
                    (best, bd) = (s, d);
                }
                d += 2;
            }
            nominal + bd
        };
        for (k, w) in win.iter().enumerate() {
            let f = at(pos + k as i64);
            out[o + k][0] += f[0] * w;
            out[o + k][1] += f[1] * w;
        }
        prev = pos;
        m += 1;
    }
    out.truncate(n);
    out
}

/// one song's lane of the preview: `n` frames at RATE from its second `t0` on, played `speed`
/// times as fast: with key lock stretched at its own pitch, else sped up like a turntable (its
/// pitch moves with the tempo, as on the decks)
fn lane(p: &Part, t0: f64, speed: f64, lock: bool, n: usize) -> Vec<[f32; 2]> {
    let r = f64::from(p.rate);
    if !lock || (speed - 1.0).abs() < 1e-4 {
        let step = speed * r / f64::from(RATE);
        let start = t0 * r - p.at as f64;
        return (0..n).map(|j| cubic(&p.frames, start + j as f64 * step)).collect();
    }
    let i0 = (t0 * r).round() as i64 - p.at;
    let need = (n as f64 * r / f64::from(RATE)).ceil() as usize + 4;
    let st = stretch(&p.frames, i0, speed, p.rate, need);
    let step = r / f64::from(RATE);
    (0..n).map(|j| cubic(&st, j as f64 * step)).collect()
}

/// `x` with its lows (below LOWS) taken out: a 2nd-order high-pass
fn without_lows(x: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let w0 = std::f64::consts::TAU * LOWS / f64::from(RATE);
    let (cs, alpha) = (w0.cos(), w0.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2));
    let a0 = 1.0 + alpha;
    let (b0, b1, b2) = ((1.0 + cs) / 2.0 / a0, -(1.0 + cs) / a0, (1.0 + cs) / 2.0 / a0);
    let (a1, a2) = (-2.0 * cs / a0, (1.0 - alpha) / a0);
    let mut st = [[0.0f64; 4]; 2];
    x.iter()
        .map(|f| {
            let mut o = [0.0f32; 2];
            for c in 0..2 {
                let [x1, x2, y1, y2] = st[c];
                let x0 = f64::from(f[c]);
                let y0 = b0 * x0 + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
                st[c] = [x0, x1, y0, y1];
                o[c] = y0 as f32;
            }
            o
        })
        .collect()
}

fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// the two lanes put together (times in seconds of the preview): the song before at full until
/// `swap`, then its lows out and fading to nothing by `end`; the new one coming in from `start`
/// with its lows cut, up to full over `rise`, its lows in at `swap`. `beat`: how long the swap takes
#[allow(clippy::too_many_arguments)]
fn mix(a: &[[f32; 2]], b: &[[f32; 2]], start: f64, swap: f64, end: f64, rise: f64, beat: f64, gains: (f32, f32)) -> Vec<[f32; 2]> {
    let (ah, bh) = (without_lows(a), without_lows(b));
    let nb = (start * f64::from(RATE)).round() as usize;
    let n = a.len().max(nb + b.len());
    let mut out = vec![[0.0f32; 2]; n];
    for (j, o) in out.iter_mut().enumerate() {
        let t = j as f64 / f64::from(RATE);
        let swapped = smooth((t - swap) / beat);
        if j < a.len() {
            let g = if t < swap { 1.0 } else { (std::f64::consts::FRAC_PI_2 * ((t - swap) / (end - swap).max(1e-3)).min(1.0)).cos() };
            let (g, lows) = ((g as f32) * gains.0, (1.0 - swapped) as f32);
            for c in 0..2 {
                o[c] += g * (ah[j][c] + lows * (a[j][c] - ah[j][c]));
            }
        }
        if j >= nb && j - nb < b.len() {
            let k = j - nb;
            let g = (std::f64::consts::FRAC_PI_2 * ((t - start) / rise.max(1e-3)).min(1.0)).sin();
            let (g, lows) = ((g as f32) * gains.1, swapped as f32);
            for c in 0..2 {
                o[c] += g * (bh[k][c] + lows * (b[k][c] - bh[k][c]));
            }
        }
    }
    // a quick fade in, a slower one out, and kept from clipping
    let (fin, fout) = ((0.25 * f64::from(RATE)) as usize, (1.5 * f64::from(RATE)) as usize);
    for (j, o) in out.iter_mut().enumerate() {
        let g = (j as f32 / fin as f32).min(1.0) * ((n - j) as f32 / fout as f32).min(1.0);
        o[0] *= g;
        o[1] *= g;
    }
    let peak = out.iter().flatten().fold(0.0f32, |m, v| m.max(v.abs()));
    if peak > 0.97 {
        let k = 0.97 / peak;
        out.iter_mut().flatten().for_each(|v| *v *= k);
    }
    out
}

/// 16-bit stereo WAV
fn wav(frames: &[[f32; 2]]) -> Vec<u8> {
    let data = (frames.len() * 4) as u32;
    let mut v = Vec::with_capacity(44 + data as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&RATE.to_le_bytes());
    v.extend_from_slice(&(RATE * 4).to_le_bytes());
    v.extend_from_slice(&4u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data.to_le_bytes());
    for f in frames {
        for c in f {
            v.extend_from_slice(&((c.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
        }
    }
    v
}

// ---------------------------------------------------------------------------- the page's ask

fn dir() -> String {
    join(&paths::app_dir(), "mixes")
}

/// a made preview's file, by the id `make` gave (None: not an id)
pub fn file(id: &str) -> Option<String> {
    (id.len() == 16 && id.bytes().all(|c| c.is_ascii_hexdigit())).then(|| join(&dir(), &format!("{id}.wav")))
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, c| (h ^ u64::from(c)).wrapping_mul(0x0100_0000_01b3))
}

/// keeps the newest KEEP previews
fn tidy() {
    let Ok(rd) = std::fs::read_dir(dir()) else { return };
    let mut all: Vec<(std::time::SystemTime, std::path::PathBuf)> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "wav" || x == "part"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    all.sort_by_key(|e| std::cmp::Reverse(e.0));
    for (_, p) in all.into_iter().skip(KEEP) {
        let _ = std::fs::remove_file(p);
    }
}

struct Song {
    map: Map,
    speed: f64,
    k: f64,
    lufs: Option<f32>,
    /// the DJ app whose beat grid the song is matched on (as on a stick), and that grid: where
    /// the map's bar 1 is on it and how long its bars are, seconds. None: dubplate's own (the map's)
    app: Option<&'static str>,
    grid: Option<(f64, f64)>,
}

impl Song {
    /// where bar `n` of its map starts: on its DJ app's grid, counted in that grid's bars from
    /// the map's bar 1 (bars counted on one grid and put on the other would drift, by a beat or
    /// more late in a song where the two tempos differ a little)
    fn bar_at(&self, n: u16) -> f64 {
        let k = f64::from(n.max(1) - 1);
        match self.grid {
            Some((one, bar)) => one + k * bar,
            None => f64::from(self.map.at) + k * f64::from(self.map.bar),
        }
    }
}

/// the beat grid a DJ app has for the song, the one a stick gets (the first app that knows it, in
/// the order chosen in Settings; an MP3's moved to the decks' timeline, as on a stick): its name,
/// its tempo and its beat 1 (seconds)
fn dj_grid(path: &str) -> Option<(&'static str, f64, f64)> {
    let size = std::fs::metadata(paths::longp(path)).map_or(0, |m| m.len());
    let (apps, _) = crate::mixxx::dj_collections();
    let (name, e) = apps.iter().find_map(|(name, c)| c.find(path, size).map(|e| (*name, e)))?;
    let e = crate::mp3::on_deck_timeline(path, name, e);
    let (bpm, ms) = e.bpm.zip(e.grid_ms).filter(|&(b, a)| crate::traktor::grid_ok(b, a))?;
    Some((name, bpm, ms / 1000.0))
}

fn song(path: &str, tempo: Option<f64>, which: &str) -> Result<(Song, f64), String> {
    let f = crate::analysis::facts_of(path).ok_or_else(|| format!("{which} isn't analysed yet: analyse it in the Library view first."))?;
    song_of(f, dj_grid(path), tempo, which)
}

fn song_of(f: crate::analysis::Facts, dj: Option<(&'static str, f64, f64)>, tempo: Option<f64>, which: &str) -> Result<(Song, f64), String> {
    let m = f.map.ok_or_else(|| format!("{which} was analysed before song maps: analyse it again (the button above the set does it)."))?;
    let tempo = tempo.unwrap_or(240.0 / f64::from(m.bar.max(0.01)));
    let (map, mut speed, k) = fitted(&m, tempo);
    if !(MOST..=1.0 / MOST).contains(&speed) {
        return Err(format!("{which} is too far from {} BPM to beat-match ({} BPM of its own).", tempo.round(), (240.0 / f64::from(m.bar.max(0.01))).round()));
    }
    // its DJ app's grid, where that's the tempo the map has (or twice it: a beat on every other
    // one of the app's); one an octave away, or another tempo, isn't the same song's beat
    let own = 240.0 / f64::from(map.bar.max(0.01));
    let (mut app, mut grid) = (None, None);
    if let Some((name, bpm, at)) = dj {
        let tempo_of = if (bpm / (2.0 * own) - 1.0).abs() < 0.02 { bpm / 2.0 } else { bpm };
        if (tempo_of / own - 1.0).abs() < 0.02 {
            // the map's bar 1 moved to the app's nearest beat (its own beats: at twice the map's
            // tempo, every other one is the map's)
            let beat = 60.0 / bpm;
            let one = at + ((f64::from(map.at) - at) / beat).round() * beat;
            (app, grid, speed) = (Some(name), Some((one, 240.0 / tempo_of)), tempo / tempo_of);
        }
    }
    Ok((Song { map, speed, k, lufs: f.lufs, app, grid }, tempo))
}

/// the preview of the mix from `a` into `b` (library files): both at `tempo` BPM (0: `a`'s
/// own), key lock on or off, `bars` long (0: chosen from their maps). Made once and kept; the
/// page plays it from `/api/mix/file?id=`. Its plan comes back for the page to draw and put in words
pub fn make(a: &str, b: &str, tempo: f64, lock: bool, bars: u16) -> Value {
    match make_or(a, b, tempo, lock, bars) {
        Ok(v) | Err(v) => v,
    }
}

fn make_or(a: &str, b: &str, tempo: f64, lock: bool, bars: u16) -> Result<Value, Value> {
    let err = |e: String| json!({"error": e});
    let (sa, tempo) = song(a, (tempo > 0.0).then_some(tempo), "The song before").map_err(err)?;
    let (sb, _) = song(b, Some(tempo), "This song").map_err(err)?;
    made(a, b, &sa, &sb, tempo, lock, bars)
}

/// the mix of two songs taken at `tempo`, made if it isn't kept yet
fn made(a: &str, b: &str, sa: &Song, sb: &Song, tempo: f64, lock: bool, bars: u16) -> Result<Value, Value> {
    let err = |e: String| json!({"error": e});
    let p = plan(&sa.map, &sb.map, bars).map_err(|w| {
        err(format!("{} has no steady beat to mix with.", if w == Which::Before { "The song before" } else { "This song" }))
    })?;
    let bar = 240.0 / tempo;
    let start = f64::from(p.pre) * bar;
    let end = start + f64::from(p.len) * bar;
    let swap = start + f64::from(p.swap) * bar;
    let secs = end + f64::from(p.post) * bar;
    // the louder one turned down to the other's loudness (at most 12 dB)
    let (ga, gb) = match (sa.lufs, sb.lufs) {
        (Some(la), Some(lb)) => {
            let t = la.min(lb);
            (10f32.powf(((t - la) / 20.0).max(-0.6)), 10f32.powf(((t - lb) / 20.0).max(-0.6)))
        }
        _ => (1.0, 1.0),
    };
    let stamp = |p: &str| std::fs::metadata(paths::longp(p)).map(|m| format!("{} {:?}", m.len(), m.modified().ok())).unwrap_or_default();
    let key = format!(
        "{VERSION}\n{a}\n{}\n{} {}\n{b}\n{}\n{} {}\n{tempo:.2} {lock} {}",
        stamp(a),
        sa.bar_at(p.a_from),
        sa.speed,
        stamp(b),
        sb.bar_at(p.b_in),
        sb.speed,
        p.len
    );
    let id = format!("{:016x}", fnv(&key));
    let out = file(&id).unwrap_or_default();
    if !Path::new(&out).exists() {
        // the song before from the bar the preview starts on, the new one from its first beat
        let (a0, b0) = (sa.bar_at(p.a_from), sb.bar_at(p.b_in));
        let (na, nb) = ((end * f64::from(RATE)).round() as usize, ((secs - start) * f64::from(RATE)).round() as usize);
        let pa = part(a, a0 - 0.2, a0 + end * sa.speed + 0.3).map_err(|e| err(format!("dubplate {e} of the song before.")))?;
        let pb = part(b, b0 - 0.2, b0 + (secs - start) * sb.speed + 0.3).map_err(|e| err(format!("dubplate {e} of this song.")))?;
        let la = lane(&pa, a0, sa.speed, lock, na);
        let lb = lane(&pb, b0, sb.speed, lock, nb);
        drop((pa, pb));
        let rise = f64::from(p.swap.clamp(1, 4)) * bar;
        let frames = mix(&la, &lb, start, swap, end, rise, bar / 4.0, (ga, gb));
        let _ = std::fs::create_dir_all(dir());
        // (written beside it, then put in place: two asks for the same mix at once don't mix up)
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let tmp = format!("{out}.{}-{nanos}.part", std::process::id());
        std::fs::write(&tmp, wav(&frames)).and_then(|()| std::fs::rename(&tmp, &out)).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            err(format!("dubplate couldn't save the mix ({e})."))
        })?;
        tidy();
    }
    let db = |g: f32| ((20.0 * g.log10()) * 10.0).round() / 10.0;
    Ok(json!({
        "id": id, "secs": secs, "tempo": tempo, "lock": lock, "bar": bar,
        "len": p.len, "auto": p.auto, "fits": p.fits, "pre": p.pre, "post": p.post, "swap": p.swap,
        "a": {"from": p.a_from, "in": p.a_in, "last": p.a_last, "pct": (sa.speed - 1.0) * 100.0, "half": sa.k, "db": db(ga), "grid": sa.app},
        "b": {"in": p.b_in, "to": u32::from(p.b_in) + u32::from(p.len) + u32::from(p.post) - 1, "pct": (sb.speed - 1.0) * 100.0, "half": sb.k, "db": db(gb), "grid": sb.app},
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a map from parts [bars, beat]: 4-bar intro of no beat, then what's given
    fn map_of(parts: &[[u16; 2]], bar: f32) -> Map {
        let parts: Vec<[u16; 3]> = parts.iter().map(|p| [p[0], p[1], 6]).collect();
        Map::from_parts(0.5, bar, parts)
    }

    #[test]
    fn plan_takes_the_outro_and_intro() {
        // the song before: 16 bars of beat, a break, 64 bars, a break, a 32-bar outro, 8 bars of tail
        let a = map_of(&[[16, 1], [16, 0], [64, 1], [16, 0], [32, 1], [8, 0]], 1.655);
        // the new one: 4 bars without a beat, a 16-bar intro, a break, the rest
        let b = map_of(&[[4, 0], [16, 1], [16, 0], [64, 1]], 1.655);
        assert_eq!((a.outro, b.intro, b.lead), (32, 16, 4));
        let p = plan(&a, &b, 0).unwrap();
        assert_eq!((p.len, p.auto), (16, true));
        // the mix ends with the song before's beat (bar 144 of 152)
        assert_eq!((p.a_last, p.a_in, p.pre, p.a_from), (144, 129, 8, 121));
        assert_eq!((p.b_in, p.swap, p.post), (5, 8, 8));
        assert_eq!(p.fits, vec![8, 16, 32]);
        // asked for: 32 bars, though the new song's intro is 16
        let p = plan(&a, &b, 32).unwrap();
        assert_eq!((p.len, p.auto, p.a_in, p.swap), (32, false, 113, 16));
    }

    #[test]
    fn plan_without_breaks_or_beat() {
        // beat from start to end: the longest mix that fits
        let a = map_of(&[[96, 1]], 1.6);
        let b = map_of(&[[24, 1]], 1.6);
        let p = plan(&a, &b, 0).unwrap();
        assert_eq!((p.len, p.fits.clone()), (16, vec![8, 16]));
        assert_eq!((p.a_in, p.a_last, p.b_in, p.post), (81, 96, 1, 8));
        // never longer than the shorter song's beat
        let p = plan(&a, &b, 64).unwrap();
        assert_eq!((p.len, p.post), (24, 0));
        // no beat
        let quiet = map_of(&[[40, 0]], 1.6);
        assert_eq!(plan(&quiet, &b, 0), Err(Which::Before));
        assert_eq!(plan(&a, &quiet, 0), Err(Which::Next));
        // a short outro still gets the shortest mix
        let c = map_of(&[[64, 1], [16, 0], [4, 1]], 1.6);
        let p = plan(&c, &a, 0).unwrap();
        assert_eq!((p.len, p.a_last, p.a_in), (8, 84, 77));
    }

    #[test]
    fn bars_on_a_dj_grid_dont_drift() {
        // the map heard 144.6 BPM, the DJ app's grid says 145 with beat 1 at 0.1 s
        let m = map_of(&[[200, 1]], 240.0 / 144.6);
        let (s, _) = song_of(crate::analysis::Facts { map: Some(m.clone()), ..Default::default() }, Some(("Traktor", 145.0, 0.1)), Some(145.0), "a").unwrap();
        assert_eq!(s.app, Some("Traktor"));
        assert!((s.speed - 1.0).abs() < 1e-9);
        // bar 1: the app's beat nearest the map's (0.5 s: 0.1 + one beat of 0.4138)
        assert!((s.bar_at(1) - (0.1 + 60.0 / 145.0)).abs() < 1e-6, "{}", s.bar_at(1));
        // bar 121 is 120 of the app's bars on, a whole number of its beats from its beat 1
        let beats = (s.bar_at(121) - 0.1) / (60.0 / 145.0);
        assert!((beats - beats.round()).abs() < 1e-6 && (beats.round() as i64 - 1) % 4 == 0, "{beats}");
        // an app's grid at twice the tempo: the map's bars, on the app's beats
        let (s, _) = song_of(crate::analysis::Facts { map: Some(m.clone()), ..Default::default() }, Some(("Mixxx", 290.0, 0.0)), Some(145.0), "a").unwrap();
        assert!((s.bar_at(2) - s.bar_at(1) - 240.0 / 145.0).abs() < 1e-6);
        // another tempo altogether: dubplate's own grid
        let (s, _) = song_of(crate::analysis::Facts { map: Some(m), ..Default::default() }, Some(("Mixxx", 120.0, 0.0)), Some(145.0), "a").unwrap();
        assert_eq!(s.app, None);
    }

    #[test]
    fn fitted_picks_double_or_half_time() {
        let m = map_of(&[[64, 1]], 240.0 / 72.5);
        let (f, speed, k) = fitted(&m, 145.0);
        assert_eq!(k, 2.0);
        assert!((speed - 1.0).abs() < 1e-3, "{speed}");
        assert_eq!(total(&f), 128);
        let (_, speed, k) = fitted(&map_of(&[[64, 1]], 240.0 / 140.0), 145.0);
        assert_eq!(k, 1.0);
        assert!((speed - 145.0 / 140.0).abs() < 1e-4);
    }

    /// zero crossings of the left channel (a tone's pitch)
    fn crossings(x: &[[f32; 2]]) -> usize {
        x.windows(2).filter(|w| (w[0][0] < 0.0) != (w[1][0] < 0.0)).count()
    }

    #[test]
    fn key_lock_keeps_the_pitch() {
        let rate = 44_100;
        let tone: Vec<[f32; 2]> = (0..rate * 4).map(|i| {
            let v = (std::f64::consts::TAU * 440.0 * f64::from(i) / f64::from(rate)).sin() as f32 * 0.5;
            [v, v]
        }).collect();
        let p = Part { at: 0, rate, frames: tone };
        let n = RATE as usize * 2;
        // 5% faster with key lock: 440 Hz still (2 s = 1,760 crossings); without, 462 Hz
        let locked = lane(&p, 0.5, 1.05, true, n);
        let free = lane(&p, 0.5, 1.05, false, n);
        let (cl, cf) = (crossings(&locked[2000..n - 2000]), crossings(&free[2000..n - 2000]));
        let want = 2.0 * 440.0 * (n - 4000) as f64 / f64::from(RATE);
        assert!((cl as f64 - want).abs() < want * 0.01, "locked {cl} vs {want}");
        assert!((cf as f64 - want * 1.05).abs() < want * 0.01, "free {cf} vs {}", want * 1.05);
        // and it doesn't drop out between pieces
        let quiet = locked[2000..n - 2000].chunks(441).filter(|c| c.iter().all(|f| f[0].abs() < 0.2)).count();
        assert_eq!(quiet, 0);
    }

    #[test]
    fn swap_moves_the_lows_over() {
        // a 60 Hz tone in both lanes: before the swap only the song before's lows, after only the new one's
        let n = RATE as usize * 8;
        let tone = |g: f32| -> Vec<[f32; 2]> { (0..n).map(|i| { let v = (std::f64::consts::TAU * 60.0 * i as f64 / f64::from(RATE)).sin() as f32 * g; [v, v] }).collect() };
        let (a, b) = (tone(0.4), tone(0.2));
        let out = mix(&a[..RATE as usize * 6], &b[RATE as usize * 2..], 2.0, 4.0, 6.0, 1.0, 0.5, (1.0, 1.0));
        let level = |s: f64| { let i = (s * f64::from(RATE)) as usize; out[i..i + 4410].iter().fold(0.0f32, |m, f| m.max(f[0].abs())) };
        // (a high-pass at 200 Hz lets ~9% of 60 Hz through)
        assert!((level(3.0) - 0.4).abs() < 0.06, "before the swap {}", level(3.0));
        assert!((level(5.0) - 0.2).abs() < 0.08, "after the swap {}", level(5.0));
        assert!((level(6.2) - 0.2).abs() < 0.02, "the new one alone {}", level(6.2));
    }

    #[test]
    fn wav_header_and_ids() {
        let w = wav(&[[0.0, 1.0], [-1.0, 0.5]]);
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(w.len(), 44 + 8);
        assert_eq!(u32::from_le_bytes(w[40..44].try_into().unwrap()), 8);
        assert_eq!(i16::from_le_bytes([w[46], w[47]]), 32767);
        assert!(file("0123456789abcdef").is_some());
        assert!(file("../../etc/passwd").is_none());
        assert!(file("0123456789abcde/").is_none());
    }

    /// where the kicks hit, in ms from each beat of a grid: the kick band's (below ~120 Hz)
    /// loudness, its steepest rise within a quarter beat of the grid's beat; beat by beat
    fn kicks(frames: &[[f32; 2]], rate: u32, first: f64, beat: f64) -> Vec<i64> {
        let r = f64::from(rate);
        let k = 1.0 - (-std::f64::consts::TAU * 120.0 / r).exp();
        let ke = 1.0 - (-1.0 / (0.004 * r)).exp();
        let (mut y1, mut y2, mut e) = (0.0f64, 0.0f64, 0.0f64);
        let env: Vec<f64> = frames
            .iter()
            .map(|f| {
                y1 += k * (f64::from(f[0] + f[1]) - y1);
                y2 += k * (y1 - y2);
                e += ke * (y2.abs() - e);
                e
            })
            .step_by((r / 1000.0) as usize)
            .collect();
        let mut out = Vec::new();
        let mut t = first;
        while (t + beat / 4.0) * 1000.0 + 6.0 < env.len() as f64 {
            let (a, b) = ((t * 1000.0 - beat * 250.0) as i64, (t * 1000.0 + beat * 250.0) as i64);
            if a >= 6 {
                let rise = |i: i64| env[i as usize + 3] - env[i as usize - 3];
                let best = (a..b).max_by(|&i, &j| rise(i).total_cmp(&rise(j))).unwrap();
                out.push((best as f64 - t * 1000.0).round() as i64);
            }
            t += beat;
        }
        out
    }

    fn median(v: &[i64]) -> i64 {
        let mut v = v.to_vec();
        v.sort_unstable();
        v.get(v.len() / 2).copied().unwrap_or(0)
    }

    /// how far the kicks moved from the song to the mix, beat by beat (ms, the song's scaled to
    /// the mix's tempo): the median and how many moved more than 12 ms
    fn moved(song: &[i64], mix: &[i64], speed: f64) -> (i64, usize) {
        let d: Vec<i64> = song.iter().zip(mix).map(|(s, m)| (*s as f64 / speed).round() as i64 - m).collect();
        (median(&d), d.iter().filter(|x| x.abs() > 12).count())
    }

    /// A real pair: DUBPLATE_MIXTEST="a.flac|b.mp3" cargo test --release mix_of_real_songs -- --ignored
    /// --nocapture (DUBPLATE_MIXTEMPO=145, DUBPLATE_MIXLOCK=0 for key lock off). Writes the preview
    /// to DUBPLATE_MIXOUT (default mix.wav). Checks that each song's kicks sit where they do on its
    /// own grid in the mix too (within 12 ms): the lanes follow the grids. (How well a grid fits its
    /// song is the analysis's business; the kicks' place on it is printed for both.)
    #[test]
    #[ignore]
    fn mix_of_real_songs() {
        let Ok(pair) = std::env::var("DUBPLATE_MIXTEST") else { return };
        let (a, b) = pair.split_once('|').unwrap();
        let lock = std::env::var("DUBPLATE_MIXLOCK").map_or(true, |v| v != "0");
        let tempo: f64 = std::env::var("DUBPLATE_MIXTEMPO").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
        let t0 = std::time::Instant::now();
        let facts = |p: &str| match crate::analysis::facts_of(p).filter(|f| f.map.is_some()) {
            Some(f) => f,
            None => crate::analysis::analyse(p, crate::analysis::DEFAULT_RANGE).unwrap().facts,
        };
        let (fa, fb) = (facts(a), facts(b));
        eprintln!("analysed in {:?}: {} BPM {:?} LUFS, {} BPM {:?} LUFS", t0.elapsed(), fa.bpm, fa.lufs, fb.bpm, fb.lufs);
        // (DUBPLATE_MIXOWN=1: dubplate's grids, not the DJ apps')
        let dj = |p: &str| if std::env::var("DUBPLATE_MIXOWN").is_ok() { None } else { dj_grid(p) };
        eprintln!("DJ app grids: a {:?}, b {:?}", dj(a), dj(b));
        let (sa, tempo) = song_of(fa, dj(a), (tempo > 0.0).then_some(tempo), "a").unwrap();
        let (sb, _) = song_of(fb, dj(b), Some(tempo), "b").unwrap();
        let p = plan(&sa.map, &sb.map, 0).unwrap();
        eprintln!("{p:?} speeds {:.4} {:.4}, grids {:?} {:?}", sa.speed, sb.speed, sa.app, sb.app);
        let bar = 240.0 / tempo;
        let (start, len) = (f64::from(p.pre) * bar, f64::from(p.len) * bar);
        let (a0, b0) = (sa.bar_at(p.a_from), sb.bar_at(p.b_in));
        let na = ((start + len) * f64::from(RATE)) as usize;
        let nb = ((len + f64::from(p.post) * bar) * f64::from(RATE)) as usize;
        let pa = part(a, a0 - 0.2, a0 + (start + len) * sa.speed + 0.3).unwrap();
        let pb = part(b, b0 - 0.2, b0 + nb as f64 / f64::from(RATE) * sb.speed + 0.3).unwrap();
        let t1 = std::time::Instant::now();
        let la = lane(&pa, a0, sa.speed, lock, na);
        let lb = lane(&pb, b0, sb.speed, lock, nb);
        eprintln!("lanes in {:?}", t1.elapsed());
        // in each song (its own timeline, where its grid is), then in its lane (the mix's grid)
        let own = |pt: &Part, from: f64, beat: f64| {
            let skip = ((from - pt.at as f64 / f64::from(pt.rate)) * f64::from(pt.rate)).max(0.0) as usize;
            kicks(&pt.frames[skip..], pt.rate, 0.0, beat)
        };
        let beat = |s: &Song| s.grid.map_or(f64::from(s.map.bar), |g| g.1) / 4.0;
        let (ka, kb) = (own(&pa, a0, beat(&sa)), own(&pb, b0, beat(&sb)));
        let (ma, mb) = (kicks(&la, RATE, 0.0, bar / 4.0), kicks(&lb, RATE, 0.0, bar / 4.0));
        eprintln!("kicks from their grid's beats (median ms): a {} in the song, {} in the mix; b {} in the song, {} in the mix", median(&ka), median(&ma), median(&kb), median(&mb));
        eprintln!("so in the mix the two land {} ms apart", median(&ma) - median(&mb));
        let (da, db) = (moved(&ka, &ma, sa.speed), moved(&kb, &mb, sb.speed));
        eprintln!("moved from the song to the mix: a {} ms ({} of {} beats > 12 ms), b {} ms ({} of {})", da.0, da.1, ma.len(), db.0, db.1, mb.len());
        let v = made(a, b, &sa, &sb, tempo, lock, 0).unwrap();
        eprintln!("{v}\nall in {:?}", t0.elapsed());
        let out = std::env::var("DUBPLATE_MIXOUT").unwrap_or_else(|_| "mix.wav".into());
        let _ = std::fs::copy(file(v["id"].as_str().unwrap()).unwrap(), &out);
        // (beat by beat the reading is rough where the lows rumble: the median is what counts)
        assert!(da.0.abs() <= 3 && db.0.abs() <= 3, "a lane moved its kicks");
    }
}

