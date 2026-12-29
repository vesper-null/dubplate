//! The song map: where a song's beat plays and where it stops (its breakdowns), where its drops
//! land and how long its intro and outro give you to mix, counted in bars on its beat grid; how
//! much is going on in it (its energy, 1 to 10); and whether its sound is clipped. All from the
//! decode the analysis already makes (crate::analysis): the sound's level in three bands, a few
//! numbers every 6 ms, kept while the song is analysed and then let go.

use serde::{Deserialize, Serialize};

/// samples per block of the bands' levels (about 5.8 ms at 44.1 kHz)
const BLOCK: usize = 256;
/// the kick and the bass are below this (Hz); the hi-hats, claps and leads' top above `HIGH_HZ`
const LOW_HZ: f32 = 150.0;
const HIGH_HZ: f32 = 2500.0;

/// what the analysis hears as a song is decoded, for its map and its clipping
pub struct Listener {
    rate: u32,
    bands: crate::wave::Bands,
    /// the block being filled: sums of squares of lows, mids, highs
    acc: [f32; 3],
    n: usize,
    /// each block's mean square, lows, mids, highs
    blocks: Vec<[f32; 3]>,
    /// blocks kept at most (the analysis's own limit: the rest of a long mix isn't mapped)
    cap: usize,
    /// clipping: the run of full-scale samples going on in each channel now, and how many runs of
    /// at least 2, 3, 4, 6 and 10 samples there were
    run: [u32; 2],
    pub(crate) runs: [u32; 5],
    pub(crate) frames: u64,
    channels: u16,
}

const RUNS: [u32; 5] = [2, 3, 4, 6, 10];

impl Listener {
    pub fn new(rate: u32, channels: u16, cap_secs: f64) -> Listener {
        let rate = rate.max(1);
        Listener {
            rate,
            bands: crate::wave::Bands::split_at(rate as f32, LOW_HZ, HIGH_HZ),
            acc: [0.0; 3],
            n: 0,
            blocks: Vec::new(),
            cap: (cap_secs * f64::from(rate) / BLOCK as f64) as usize,
            run: [0; 2],
            runs: [0; 5],
            frames: 0,
            channels: channels.clamp(1, 2),
        }
    }

    /// the next samples: the downmix, and the same frames as 16-bit stereo (as the decoder hands
    /// them out: clamped at full scale, so a clipped stretch is a run of the top value)
    pub fn push(&mut self, mono: &[f32], stereo: &[[i16; 2]]) {
        if self.blocks.len() < self.cap {
            for &x in mono {
                let [lo, mid, hi] = self.bands.run(x);
                self.acc[0] += lo * lo;
                self.acc[1] += mid * mid;
                self.acc[2] += hi * hi;
                self.n += 1;
                if self.n == BLOCK {
                    self.blocks.push(self.acc.map(|v| v / BLOCK as f32));
                    self.acc = [0.0; 3];
                    self.n = 0;
                }
            }
        }
        for f in stereo {
            for (c, v) in f.iter().enumerate().take(usize::from(self.channels)) {
                if *v >= i16::MAX || *v <= -i16::MAX {
                    self.run[c] += 1;
                } else {
                    self.end_run(c);
                }
            }
        }
        self.frames += stereo.len() as u64;
    }

    fn end_run(&mut self, c: usize) {
        let r = std::mem::take(&mut self.run[c]);
        for (k, at_least) in RUNS.iter().enumerate() {
            if r >= *at_least {
                self.runs[k] += 1;
            }
        }
    }

    pub fn secs_per_block(&self) -> f64 {
        BLOCK as f64 / f64::from(self.rate)
    }

    pub fn finish(mut self) -> Heard {
        for c in 0..2 {
            self.end_run(c);
        }
        let minutes = self.frames as f64 / f64::from(self.rate) / 60.0 * f64::from(self.channels);
        Heard { block: self.secs_per_block(), blocks: self.blocks, runs: self.runs, minutes }
    }
}

/// what a `Listener` heard
pub struct Heard {
    /// seconds per block
    pub block: f64,
    pub blocks: Vec<[f32; 3]>,
    /// runs of full-scale samples (see `Listener::runs`), and the song's length in minutes,
    /// counted once for each channel
    pub runs: [u32; 5],
    pub minutes: f64,
}

/// one beat as the map reads it
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct BeatSound {
    pub at: f64,
    pub n: u16,
    /// how much louder the lows are on the beat than over the whole beat: a kick stands out
    pub contrast: f32,
    /// the lows on the beat, dB
    pub low_db: f32,
    /// the whole sound over the beat, dB, and its highs
    pub all_db: f32,
    pub high_db: f32,
    pub mid_db: f32,
    /// how many times the highs jump up in it (hi-hats, claps, snares): how busy it is
    pub hits: u8,
}

fn db(v: f32) -> f32 {
    10.0 * v.max(1e-12).log10()
}

impl Heard {
    fn index(&self, secs: f64) -> usize {
        ((secs / self.block).max(0.0) as usize).min(self.blocks.len())
    }

    /// the highs' jumps in blocks `a..b`: a block at least 4 times (6 dB) as loud as the four
    /// before it, and not far below the loudest highs around (so a quiet tick doesn't count)
    fn hits(&self, a: usize, b: usize) -> u8 {
        let mut n = 0u8;
        let mut k = a.max(4);
        while k < b {
            let before = self.blocks[k - 4..k].iter().map(|x| x[2]).sum::<f32>() / 4.0;
            let x = self.blocks[k][2];
            if x > 4.0 * before.max(1e-9) && x > 1e-6 {
                n = n.saturating_add(1);
                k += 8; // one hit, not its own tail
            } else {
                k += 1;
            }
        }
        n
    }

    /// each beat of the grid (seconds, number 1-4) as it sounds
    pub fn beats(&self, grid: &[(f64, u16)]) -> Vec<BeatSound> {
        let mut out = Vec::with_capacity(grid.len());
        for (i, &(at, n)) in grid.iter().enumerate() {
            let period = grid.get(i + 1).map_or_else(|| if i > 0 { at - grid[i - 1].0 } else { 0.5 }, |next| next.0 - at);
            if period <= 0.0 {
                continue;
            }
            let (a, b) = (self.index(at), self.index(at + period));
            if b <= a {
                break; // past what was heard
            }
            let on = &self.blocks[self.index(at - 0.015)..self.index(at + (0.3 * period).min(0.09)).max(self.index(at - 0.015) + 1).min(self.blocks.len())];
            let span = &self.blocks[a..b];
            let mean = |k: usize| span.iter().map(|x| x[k]).sum::<f32>() / span.len() as f32;
            let low_on = on.iter().map(|x| x[0]).fold(0.0, f32::max);
            let (low, mid, high) = (mean(0), mean(1), mean(2));
            out.push(BeatSound { at, n, contrast: low_on / low.max(1e-12), low_db: db(low_on), all_db: db(low + mid + high), high_db: db(high), mid_db: db(mid), hits: self.hits(a, b) });
        }
        out
    }
}

// ---------------------------------------------------------------------------- reading a song

/// what the song map reads in a song (crate::analysis keeps it in the song's facts)
pub struct Reading {
    pub map: Option<Map>,
    pub energy: Option<f32>,
    /// see `Heard::clips`
    pub clip: f32,
}

/// read a song: what was heard as it was decoded, and its beat grid (`bpm` the tempo it was
/// heard at)
pub fn read(heard: Heard, beats: &[rbl_analysis::Beat], bpm: f32) -> Reading {
    let grid: Vec<(f64, u16)> = beats.iter().map(|b| (f64::from(b.time_ms) / 1000.0, b.beat_number)).collect();
    let sounds = heard.beats(&grid);
    let map = map_of(&sounds);
    let energy = energy(&sounds, bpm);
    Reading { map, energy, clip: heard.clips() }
}

// ---------------------------------------------------------------------------- energy

/// how much is going on in a song, 1 (calm) to 10 (all out), from its full parts (its bars within
/// 6 dB of its loudest): how loud they are, how much of their sound is highs, mids and lows, and
/// its tempo. On the scale of puppi3's Track Analyzer's hype: a straight line fitted to the hype it
/// gave 743 of the author's songs (each 1-10 on a tenth of them), then cut into tenths of those
/// songs the same way. It ranks songs as hers does about as well as a second listener would
/// (rank correlation 0.72 when tried on songs it wasn't fitted to); half the songs come out
/// within one of her hype. None for a song too short to tell
pub fn energy(beats: &[BeatSound], bpm: f32) -> Option<f32> {
    let mut bars: Vec<(f32, &[BeatSound])> = Vec::new();
    let mut i = beats.iter().position(|b| b.n == 1)?;
    while i < beats.len() {
        let j = (i + 1..beats.len()).find(|&k| beats[k].n == 1).unwrap_or(beats.len());
        let all = beats[i..j].iter().map(|b| 10f32.powf(b.all_db / 10.0)).sum::<f32>() / (j - i) as f32;
        bars.push((db(all), &beats[i..j]));
        i = j;
    }
    if bars.len() < 8 || beats.len() < 40 {
        return None;
    }
    let alls: Vec<f32> = bars.iter().map(|b| b.0).collect();
    let top = pct(&alls, 0.95);
    let full: Vec<&BeatSound> = bars.iter().filter(|b| b.0 > top - 6.0).flat_map(|b| b.1.iter()).collect();
    let of = |f: fn(&BeatSound) -> f32| median(&full.iter().map(|b| f(b)).collect::<Vec<_>>());
    let x = [pct(&alls, 0.75), of(|b| b.high_db - b.all_db), bpm, of(|b| b.low_db - b.all_db), of(|b| b.mid_db - b.all_db)];
    let raw = ENERGY_B + x.iter().zip(ENERGY_MU).zip(ENERGY_SD).zip(ENERGY_W).map(|(((v, mu), sd), w)| w * (v - mu) / sd).sum::<f32>();
    raw.is_finite().then(|| tenths(raw))
}

/// the fit (see `energy`): each measure's mean and spread over the 743 songs, its weight, and the
/// line's middle
const ENERGY_MU: [f32; 5] = [-14.708, -17.754, 135.39, 0.639, -5.897];
const ENERGY_SD: [f32; 5] = [4.992, 4.238, 23.205, 5.944, 3.952];
const ENERGY_W: [f32; 5] = [1.5558, 1.1297, 0.4706, 0.0607, 0.2387];
const ENERGY_B: f32 = 5.7279;
/// where the fitted line cuts those songs into tenths: below the first is a 1, above the last a 10
const ENERGY_CUTS: [f32; 9] = [3.136, 4.363, 5.066, 5.603, 6.067, 6.386, 6.807, 7.143, 8.005];

/// the fitted line's value on the 1-10 scale: each cut is halfway between two steps (1.5, 2.5 …),
/// in between in proportion, past the ends as the nearest stretch goes
fn tenths(raw: f32) -> f32 {
    let c = ENERGY_CUTS;
    let k = c.iter().position(|v| raw < *v).unwrap_or(c.len()).clamp(1, c.len() - 1);
    let (a, b) = (c[k - 1], c[k]);
    let y = k as f32 + 0.5 + (raw - a) / (b - a);
    (y.clamp(1.0, 10.0) * 10.0).round() / 10.0
}

impl Heard {
    /// how often a minute (of each channel) the sound is cut off at full scale for CLIP_RUN
    /// samples or more: a clipped master, or a file made louder than it can go
    pub fn clips(&self) -> f32 {
        if self.minutes <= 0.0 {
            return 0.0;
        }
        (f64::from(self.runs[CLIP_RUN_AT]) / self.minutes) as f32
    }
}

/// `Listener::runs` counts runs of at least 2, 3, 4, 6 and 10 samples: this one counts
const CLIP_RUN_AT: usize = 2;

// ---------------------------------------------------------------------------- the map

/// a song's map, bar by bar from bar 1 of its beat grid (the analysis's grid, at the tempo it
/// heard; see `Map::at_tempo` for the BPM it's shown at)
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Map {
    /// seconds: where bar 1 starts, and how long a bar is
    pub at: f32,
    pub bar: f32,
    /// the song in parts, from bar 1: [bars, 1 with a beat or 0 without, how full it sounds 0-9]
    pub parts: Vec<[u16; 3]>,
    /// bars without a beat before it starts and after it stops for good
    #[serde(default)]
    pub lead: u16,
    #[serde(default)]
    pub tail: u16,
    /// bars of beat before the first break and after the last one: the room to mix in and out.
    /// 0 when it has no break (the beat runs from start to end)
    #[serde(default)]
    pub intro: u16,
    #[serde(default)]
    pub outro: u16,
    /// the breaks, each [the bar it starts on (bar 1 is the first), how many bars]
    #[serde(default)]
    pub breaks: Vec<[u16; 2]>,
    /// the bars the beat comes back on after a break, and the one after the longest break (0: none)
    #[serde(default)]
    pub drops: Vec<u16>,
    #[serde(default)]
    pub main: u16,
}

/// the memory cue colours (a deck's colour rows): green, blue, red, orange
const GREEN: u8 = 5;
const BLUE: u8 = 7;
const RED: u8 = 2;
const ORANGE: u8 = 3;

/// a bar the map is made from
struct Bar {
    at: f64,
    /// the lows on its beats (median, dB), the whole sound (dB), beats with a kick standing out,
    /// and how far apart its beats' lows are (dB)
    low: f32,
    all: f32,
    kicks: usize,
    spread: f32,
}

/// a kick stands out of the lows this much (see `BeatSound::contrast`)
const KICK: f32 = 2.0;
/// a bar has a beat with its lows within this of the loudest lows around it (dB)...
const BEAT_DB: f32 = 8.0;
/// ...or, with a steady kick (3 of its 4 beats, their lows within STEADY_DB), within QUIET_DB
/// of the song's loudest lows: a lighter kick than the drop's
const STEADY_DB: f32 = 4.0;
const QUIET_DB: f32 = 14.0;
/// "around it": this many bars either side
const AROUND: usize = 24;
/// a stretch without a beat shorter than this is a fill, not a break; a beat shorter than
/// LONE bars among them is a hit, not the beat
const FILL: usize = 4;
const LONE: usize = 2;
/// one step of `Map::parts`' fullness, dB
const LEVEL_DB: f32 = 1.5;

fn pct(v: &[f32], q: f32) -> f32 {
    let mut v = v.to_vec();
    v.sort_by(f32::total_cmp);
    v.get(((q * v.len() as f32) as usize).min(v.len().saturating_sub(1))).copied().unwrap_or(0.0)
}

fn median(v: &[f32]) -> f32 {
    pct(v, 0.5)
}

/// the runs of equal values: (value, from, to)
fn runs<T: PartialEq + Copy>(v: &[T]) -> Vec<(T, usize, usize)> {
    let mut out: Vec<(T, usize, usize)> = Vec::new();
    for (i, x) in v.iter().enumerate() {
        match out.last_mut() {
            Some(r) if r.0 == *x => r.2 = i + 1,
            _ => out.push((*x, i, i + 1)),
        }
    }
    out
}

/// a song's map from how the beats of its grid sound (`Heard::beats`); None for one too short
/// to map (under 8 bars) or a grid without downbeats
pub fn map_of(beats: &[BeatSound]) -> Option<Map> {
    let mut bars: Vec<Bar> = Vec::new();
    let mut i = beats.iter().position(|b| b.n == 1)?;
    while i < beats.len() {
        let j = (i + 1..beats.len()).find(|&k| beats[k].n == 1).unwrap_or(beats.len());
        let these = &beats[i..j];
        let lows: Vec<f32> = these.iter().map(|b| b.low_db).collect();
        let all = these.iter().map(|b| 10f32.powf(b.all_db / 10.0)).sum::<f32>() / these.len() as f32;
        bars.push(Bar {
            at: these[0].at,
            low: median(&lows),
            all: db(all),
            kicks: these.iter().filter(|b| b.contrast >= KICK).count(),
            spread: lows.iter().copied().fold(f32::MIN, f32::max) - lows.iter().copied().fold(f32::MAX, f32::min),
        });
        i = j;
    }
    let n = bars.len();
    if n < 8 {
        return None;
    }
    let steps: Vec<f32> = bars.windows(2).map(|w| (w[1].at - w[0].at) as f32).collect();
    let bar = median(&steps);
    let top_all = pct(&bars.iter().map(|b| b.all).collect::<Vec<_>>(), 0.95);
    let sound: Vec<bool> = bars.iter().map(|b| b.all > top_all - 35.0).collect();
    let lows: Vec<f32> = bars.iter().zip(&sound).filter(|(_, s)| **s).map(|(b, _)| b.low).collect();
    let top_low = pct(&lows, 0.9);
    let mut beat: Vec<bool> = (0..n)
        .map(|i| {
            let around: Vec<f32> = (i.saturating_sub(AROUND)..(i + AROUND + 1).min(n)).filter(|&k| sound[k]).map(|k| bars[k].low).collect();
            let top = if around.is_empty() { top_low } else { pct(&around, 0.9).clamp(top_low - 12.0, top_low) };
            let b = &bars[i];
            sound[i] && (b.low >= top - BEAT_DB || (b.kicks >= 3 && b.spread <= STEADY_DB && b.low >= top_low - QUIET_DB))
        })
        .collect();
    // a short stop of the beat is a fill; then a lone bar or two of beat is a hit
    let r = runs(&beat);
    for (k, &(v, a, b)) in r.iter().enumerate() {
        if !v && k > 0 && k + 1 < r.len() && b - a < FILL {
            beat[a..b].iter_mut().for_each(|x| *x = true);
        }
    }
    for (v, a, b) in runs(&beat) {
        if v && b - a < LONE {
            beat[a..b].iter_mut().for_each(|x| *x = false);
        }
    }
    // a change a bar off a 4-bar line is on the line: music changes in fours, the bars are heard
    let snap = |e: usize| match e % 4 {
        1 => e - 1,
        3 => e + 1,
        _ => e,
    };
    let mut edges: Vec<usize> = runs(&beat).iter().skip(1).map(|r| snap(r.1)).filter(|e| (1..n).contains(e)).collect();
    edges.dedup();
    let mut bounds = vec![0];
    bounds.extend(edges);
    bounds.push(n);
    let mut flags: Vec<(bool, usize, usize)> = Vec::new();
    for w in bounds.windows(2) {
        let (a, b) = (w[0], w[1]);
        if b <= a {
            continue;
        }
        let v = beat[a..b].iter().filter(|x| **x).count() * 2 >= b - a;
        match flags.last_mut() {
            Some(l) if l.0 == v => l.2 = b,
            _ => flags.push((v, a, b)),
        }
    }
    let level = |b: &Bar| (9.0 + ((b.all - top_all) / LEVEL_DB).round()).clamp(0.0, 9.0);
    let parts = flags
        .iter()
        .map(|&(v, a, b)| [u16::try_from(b - a).unwrap_or(u16::MAX), u16::from(v), median(&bars[a..b].iter().map(level).collect::<Vec<_>>()) as u16])
        .collect();
    Some(Map::from_parts(bars[0].at as f32, bar, parts))
}

impl Map {
    /// a map of these parts (bar 1 at `at` seconds, `bar` seconds a bar), with what they say
    pub fn from_parts(at: f32, bar: f32, parts: Vec<[u16; 3]>) -> Map {
        let mut m = Map { at, bar, parts, ..Default::default() };
        let first = m.parts.iter().position(|p| p[1] == 1);
        let last = m.parts.iter().rposition(|p| p[1] == 1);
        let (Some(first), Some(last)) = (first, last) else {
            m.lead = m.parts.iter().map(|p| p[0]).sum();
            return m;
        };
        let start = |k: usize| 1 + m.parts[..k].iter().map(|p| p[0]).sum::<u16>();
        m.lead = start(first) - 1;
        m.tail = m.parts[last + 1..].iter().map(|p| p[0]).sum();
        let mut longest = 0;
        for k in first + 1..last {
            if m.parts[k][1] == 0 {
                m.breaks.push([start(k), m.parts[k][0]]);
                m.drops.push(start(k + 1));
                if m.parts[k][0] > longest {
                    longest = m.parts[k][0];
                    m.main = start(k + 1);
                }
            }
        }
        if let (Some(b1), Some(bn)) = (m.breaks.first(), m.breaks.last()) {
            m.intro = b1[0] - start(first);
            m.outro = start(last + 1) - (bn[0] + bn[1]);
        }
        m
    }

    /// seconds into the song where bar `n` (1 = the first) starts
    pub fn secs(&self, n: u16) -> f32 {
        self.at + f32::from(n.max(1) - 1) * self.bar
    }

    /// memory cues for a song no DJ app has cued (Settings → Sticks): where the beat comes in,
    /// the start of each break and the drop after it (the three longest breaks), and where the
    /// beat stops for good, each as [ms, colour row, name]. `grid` is the beat grid (ms) the song
    /// goes on the stick with: each cue goes on its nearest beat, so a cue sits on the deck's grid
    pub fn cues(&self, grid: &[u32]) -> Vec<(u32, u8, &'static str)> {
        if !self.parts.iter().any(|p| p[1] == 1) {
            return Vec::new();
        }
        let on_grid = |s: f32| {
            let ms = (s.max(0.0) * 1000.0).round() as u32;
            grid.iter().copied().min_by_key(|g| g.abs_diff(ms)).unwrap_or(ms)
        };
        let mut cues = vec![(on_grid(self.secs(self.lead + 1)), GREEN, "Beat in")];
        let mut longest: Vec<usize> = (0..self.breaks.len()).collect();
        longest.sort_by_key(|&k| std::cmp::Reverse(self.breaks[k][1]));
        longest.truncate(3);
        longest.sort_unstable();
        for k in longest {
            let [at, _] = self.breaks[k];
            cues.push((on_grid(self.secs(at)), BLUE, "Break"));
            if let Some(&d) = self.drops.get(k) {
                cues.push((on_grid(self.secs(d)), RED, if d == self.main { "Main drop" } else { "Drop" }));
            }
        }
        if self.tail > 0 {
            let bars: u16 = self.parts.iter().map(|p| p[0]).sum();
            cues.push((on_grid(self.secs(bars - self.tail + 1)), ORANGE, "Beat ends"));
        }
        cues.dedup_by_key(|c| c.0);
        cues
    }

    /// the map at the BPM the song is shown at, where that's twice or half its grid's (a BPM you
    /// gave it, or one heard an octave away): at twice the tempo a bar is half as long, so there
    /// are twice as many; at half, half as many. Any other tempo (a small correction) leaves it
    /// as it is
    #[must_use]
    pub fn at_tempo(&self, now: f32) -> Map {
        let k = now / (240.0 / self.bar.max(0.01));
        let parts: Vec<[u16; 3]> = if (k - 2.0).abs() < 0.1 {
            self.parts.iter().map(|p| [p[0].saturating_mul(2), p[1], p[2]]).collect()
        } else if (k - 0.5).abs() < 0.05 {
            self.parts.iter().map(|p| [p[0].div_ceil(2), p[1], p[2]]).collect()
        } else {
            return self.clone();
        };
        Map::from_parts(self.at, self.bar / k, parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The map's measures for real songs, for tuning it: DUBPLATE_MAPTEST=list.txt (one path a
    /// line) DUBPLATE_MAPOUT=out.jsonl cargo test --release songmap_probe -- --ignored --nocapture
    /// Read only.
    #[test]
    #[ignore]
    fn songmap_probe() {
        let Ok(list) = std::env::var("DUBPLATE_MAPTEST") else { return };
        let out = std::env::var("DUBPLATE_MAPOUT").unwrap();
        let mut w = std::io::BufWriter::new(std::fs::File::create(out).unwrap());
        for p in std::fs::read_to_string(list).unwrap().lines().filter(|l| !l.trim().is_empty()) {
            let t = std::time::Instant::now();
            let Ok(mut stream) = rbl_audio::MonoStream::open(std::path::Path::new(p)) else { continue };
            let rate = stream.sample_rate();
            let mut l = Listener::new(rate, stream.source_channels(), 1800.0);
            let mut head = Vec::new();
            while let Some((m, s)) = stream.next_frames() {
                l.push(m, s);
                head.extend_from_slice(m);
            }
            let decoded = t.elapsed().as_secs_f64();
            let tempo = rbl_analysis::analyse_grid_with(&head, rate, crate::analysis::options_for(crate::analysis::DEFAULT_RANGE));
            let gridded = t.elapsed().as_secs_f64() - decoded;
            let heard = l.finish();
            let grid: Vec<(f64, u16)> = tempo.beats.iter().map(|b| (f64::from(b.time_ms) / 1000.0, b.beat_number)).collect();
            let beats = heard.beats(&grid);
            let line = serde_json::json!({"path": p, "bpm": tempo.bpm, "secs": head.len() as f64 / f64::from(rate), "runs": heard.runs, "minutes": heard.minutes,
                "decode_s": decoded, "grid_s": gridded,
                "beats": beats.iter().map(|b| [b.at as f32, f32::from(b.n), b.contrast, b.low_db, b.all_db, b.mid_db, b.high_db, f32::from(b.hits)]).collect::<Vec<_>>()});
            use std::io::Write;
            writeln!(w, "{line}").unwrap();
            eprintln!("{:.1}s {p}", t.elapsed().as_secs_f64());
        }
    }

    /// beats at 120 BPM (2 s a bar) from bar 1, each bar one of: 'B' a full beat, 'k' quieter but
    /// with a steady kick, '.' a break (sound, no kick), ' ' silence
    fn song(bars: &str) -> Vec<BeatSound> {
        let mut out = Vec::new();
        for (i, c) in bars.chars().enumerate() {
            for n in 0..4u16 {
                let (contrast, low_db, all_db) = match c {
                    'B' => (3.0, -10.0, -12.0),
                    'k' => (3.0, -20.0, -16.0),
                    '.' => (1.0, -40.0, -20.0),
                    _ => (1.0, -90.0, -90.0),
                };
                out.push(BeatSound { at: i as f64 * 2.0 + f64::from(n) * 0.5, n: n + 1, contrast, low_db, all_db, high_db: all_db - 15.0, mid_db: all_db - 6.0, hits: 2 });
            }
        }
        out
    }

    fn bars(s: &[(char, usize)]) -> String {
        s.iter().map(|&(c, n)| c.to_string().repeat(n)).collect()
    }

    fn shape(m: &Map) -> Vec<[u16; 2]> {
        m.parts.iter().map(|p| [p[0], p[1]]).collect()
    }

    #[test]
    fn a_map_finds_the_breaks_drops_intro_and_outro() {
        let m = map_of(&song(&bars(&[('B', 16), ('.', 8), ('B', 32), ('.', 16), ('B', 16), (' ', 4)]))).unwrap();
        assert_eq!(shape(&m), [[16, 1], [8, 0], [32, 1], [16, 0], [16, 1], [4, 0]]);
        assert_eq!((m.at, m.bar), (0.0, 2.0));
        assert_eq!(m.breaks, [[17, 8], [57, 16]]);
        assert_eq!(m.drops, [25, 73]);
        assert_eq!((m.main, m.lead, m.tail, m.intro, m.outro), (73, 0, 4, 16, 16));
        assert_eq!(m.secs(25), 48.0);
        // the full parts sound fuller than the breaks
        assert!(m.parts[0][2] > m.parts[1][2], "{:?}", m.parts);
    }

    #[test]
    fn a_short_stop_is_a_fill_and_a_lone_bar_of_beat_a_hit() {
        let m = map_of(&song(&bars(&[('B', 16), ('.', 2), ('B', 14), ('.', 4), ('B', 1), ('.', 7), ('B', 16)]))).unwrap();
        assert_eq!(shape(&m), [[32, 1], [12, 0], [16, 1]]);
    }

    #[test]
    fn a_change_a_bar_off_the_four_bar_line_goes_on_it() {
        let m = map_of(&song(&bars(&[('B', 33), ('.', 7), ('B', 16)]))).unwrap();
        assert_eq!(shape(&m), [[32, 1], [8, 0], [16, 1]]);
        let m = map_of(&song(&bars(&[('B', 31), ('.', 9), ('B', 16)]))).unwrap();
        assert_eq!(shape(&m), [[32, 1], [8, 0], [16, 1]]);
    }

    #[test]
    fn a_quieter_part_with_a_steady_kick_still_has_a_beat() {
        let m = map_of(&song(&bars(&[('B', 16), ('k', 8), ('B', 16)]))).unwrap();
        assert_eq!(shape(&m), [[40, 1]]);
        assert!(m.breaks.is_empty() && m.drops.is_empty());
        assert_eq!((m.intro, m.outro, m.main), (0, 0, 0));
    }

    #[test]
    fn a_map_needs_eight_bars() {
        assert!(map_of(&song("BBBBBBB")).is_none());
        assert!(map_of(&song("BBBBBBBB")).is_some());
    }

    #[test]
    fn parts_without_a_beat_lead_in_and_tail_off() {
        let m = Map::from_parts(1.5, 2.0, vec![[4, 0, 3], [60, 1, 9], [8, 0, 2]]);
        assert_eq!((m.lead, m.tail, m.intro, m.outro, m.main), (4, 8, 0, 0, 0));
        assert!(m.breaks.is_empty());
        let none = Map::from_parts(0.0, 2.0, vec![[16, 0, 2]]);
        assert_eq!((none.lead, none.tail), (16, 0));
        assert!(none.cues(&[]).is_empty());
    }

    #[test]
    fn at_twice_the_tempo_there_are_twice_the_bars_in_the_same_places() {
        let m = Map::from_parts(0.5, 4.0, vec![[8, 1, 9], [4, 0, 5], [8, 1, 9], [2, 0, 1]]);
        let twice = m.at_tempo(120.0);
        assert_eq!(shape(&twice), [[16, 1], [8, 0], [16, 1], [4, 0]]);
        assert_eq!((twice.bar, twice.breaks.clone(), twice.drops.clone()), (2.0, vec![[17, 8]], vec![25]));
        assert_eq!((m.secs(m.drops[0]), twice.secs(twice.drops[0])), (48.5, 48.5));
        let half = twice.at_tempo(60.0);
        assert_eq!(half, m);
        // a small change of tempo leaves the map as it is
        assert_eq!(m.at_tempo(61.0), m);
    }

    #[test]
    fn memory_cues_from_the_map_go_on_the_stick_grid() {
        let m = map_of(&song(&bars(&[('.', 4), ('B', 16), ('.', 8), ('B', 32), ('.', 16), ('B', 16), (' ', 4)]))).unwrap();
        assert_eq!((m.lead, m.main), (4, 77));
        // the stick's grid is 30 ms later than the map's
        let grid: Vec<u32> = (0..400).map(|i| 30 + i * 500).collect();
        let cues = m.cues(&grid);
        let names: Vec<_> = cues.iter().map(|c| c.2).collect();
        assert_eq!(names, ["Beat in", "Break", "Drop", "Break", "Main drop", "Beat ends"]);
        assert_eq!(cues[0], (8030, GREEN, "Beat in"));
        assert_eq!((cues[1].0, cues[1].1), (40_030, BLUE));
        assert_eq!((cues[2].0, cues[2].1), (56_030, RED));
        assert_eq!(cues[5], (184_030, ORANGE, "Beat ends"));
        // no grid: the map's own times
        assert_eq!(m.cues(&[])[0].0, 8000);
        // four breaks: the three longest
        let many = Map::from_parts(0.0, 2.0, vec![[8, 1, 9], [2, 0, 5], [8, 1, 9], [16, 0, 5], [8, 1, 9], [8, 0, 5], [8, 1, 9], [4, 0, 5], [8, 1, 9]]);
        let breaks: Vec<u32> = many.cues(&[]).iter().filter(|c| c.2 == "Break").map(|c| c.0).collect();
        assert_eq!(breaks, [36_000, 84_000, 116_000]);
        assert!(many.cues(&[]).len() <= 8);
    }

    #[test]
    fn energy_steps_are_tenths_of_the_songs() {
        assert_eq!(tenths(ENERGY_CUTS[0]), 1.5);
        assert_eq!(tenths(ENERGY_CUTS[8]), 9.5);
        assert_eq!(tenths((ENERGY_CUTS[3] + ENERGY_CUTS[4]) / 2.0), 5.0);
        assert_eq!((tenths(-50.0), tenths(50.0)), (1.0, 10.0));
        let mut last = 0.0;
        for k in 0..200 {
            let e = tenths(2.0 + k as f32 * 0.04);
            assert!(e >= last && (1.0..=10.0).contains(&e), "{k} {e}");
            last = e;
        }
    }

    #[test]
    fn a_louder_brighter_faster_song_has_more_energy() {
        let calm = energy(&song(&"B".repeat(40)), 100.0).unwrap();
        let mut loud = song(&"B".repeat(40));
        for b in &mut loud {
            b.all_db += 8.0;
            b.high_db += 14.0;
        }
        let loud = energy(&loud, 150.0).unwrap();
        assert!(loud > calm + 2.0, "{calm} {loud}");
        assert!(energy(&song(&"B".repeat(7)), 140.0).is_none());
    }

    #[test]
    fn clipping_counts_runs_of_full_scale_samples() {
        let mut l = Listener::new(48_000, 2, 10.0);
        let mono = vec![0.0f32; 48_000];
        let mut stereo = vec![[0i16; 2]; 48_000];
        // 30 runs of 5 full-scale samples on the left, 30 runs of 2 on the right
        for r in 0..30 {
            for k in 0..5 {
                stereo[r * 100 + k][0] = i16::MAX;
            }
            for k in 0..2 {
                stereo[r * 100 + 50 + k][1] = -i16::MAX;
            }
        }
        l.push(&mono, &stereo);
        let h = l.finish();
        assert_eq!(h.runs, [60, 30, 30, 0, 0]);
        // one second of two channels: 30 runs of 4 or more, in 2/60 of a minute
        assert!((h.clips() - 900.0).abs() < 0.01, "{}", h.clips());
        assert_eq!(Listener::new(48_000, 2, 1.0).finish().clips(), 0.0);
    }

    /// each song's energy from a probe file (as `songmap_probe` writes it), to check against the
    /// fit: DUBPLATE_MAPIN=out.jsonl cargo test --release energy_of_probe_lines -- --ignored --nocapture
    #[test]
    #[ignore]
    fn energy_of_probe_lines() {
        let Ok(input) = std::env::var("DUBPLATE_MAPIN") else { return };
        for l in std::fs::read_to_string(input).unwrap().lines() {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            let f = |x: &serde_json::Value| x.as_f64().unwrap_or(0.0);
            let beats: Vec<BeatSound> = v["beats"].as_array().unwrap().iter().map(|b| BeatSound { at: f(&b[0]), n: f(&b[1]) as u16, contrast: f(&b[2]) as f32, low_db: f(&b[3]) as f32, all_db: f(&b[4]) as f32, mid_db: f(&b[5]) as f32, high_db: f(&b[6]) as f32, hits: f(&b[7]) as u8 }).collect();
            println!("E\t{}\t{:?}", v["path"].as_str().unwrap_or(""), energy(&beats, f(&v["bpm"]) as f32));
        }
    }
}
