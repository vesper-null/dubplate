//! Is this file really what it says? A lossy encoder (MP3, AAC) cuts the highs off with a steep
//! low-pass, at a frequency that goes with its bitrate (about 16 kHz at 128k, 18.6 at 192k, 20 and
//! up at 320k), and making a FLAC of the file afterwards doesn't bring them back. The analysis
//! measures where the sound stops; a sharp stop that low makes a song "suspect" (never "fake": a
//! few masters are cut that low on purpose).

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};
use std::sync::Arc;

/// samples per block (about 0.09 s at 44.1 kHz: bins 11 Hz apart)
const N: usize = 4096;
/// one block in every this many is measured: plenty for an average, and cheap
const EVERY: usize = 4;
/// a quieter block (mean square) is left out: silence says nothing about the highs
const QUIET: f32 = 1e-6;
/// blocks needed for an answer (about 6 s of sound)
const MIN_BLOCKS: usize = 16;
/// a cut: the level falls this much (dB) from just below it to just above it, and stays down
const DROP_DB: f64 = 25.0;
/// how wide the bands on either side are, and the gap between them (Hz): an encoder's low-pass
/// takes a few hundred Hz to close
const BAND: f64 = 500.0;
const GAP: f64 = 100.0;
/// cuts are looked for above this (Hz): lower down, a drop is the music
const LOWEST: f64 = 11_000.0;
/// a sharp stop below this (Hz) is suspect: 192k MP3s stop at about 18.6 kHz, 256k and up at
/// 19.5 or more, and a real master goes on to 20 kHz or beyond
const SUSPECT_BELOW: u32 = 19_000;
/// a lossy file below this bitrate (kbps) is low for a club system, whatever the sound says
const LOW_KBPS: u32 = 160;

/// the sound's average spectrum, from blocks taken all through a song
pub struct Spectrum {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    block: Vec<f32>,
    out: Vec<Complex<f32>>,
    /// samples still to pass over before the next block
    skip: usize,
    power: Vec<f64>,
    blocks: usize,
}

impl Spectrum {
    pub fn new() -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(N);
        let window = (0..N).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / N as f32).cos()).collect();
        let out = fft.make_output_vec();
        Self { fft, window, block: Vec::with_capacity(N), out, skip: 0, power: vec![0.0; N / 2 + 1], blocks: 0 }
    }

    /// the song's next samples (mono)
    pub fn add(&mut self, mut samples: &[f32]) {
        while !samples.is_empty() {
            if self.skip > 0 {
                let k = self.skip.min(samples.len());
                self.skip -= k;
                samples = &samples[k..];
                continue;
            }
            let k = (N - self.block.len()).min(samples.len());
            self.block.extend_from_slice(&samples[..k]);
            samples = &samples[k..];
            if self.block.len() == N {
                self.measure();
                self.block.clear();
                self.skip = N * (EVERY - 1);
            }
        }
    }

    fn measure(&mut self) {
        if self.block.iter().map(|x| x * x).sum::<f32>() / (N as f32) < QUIET {
            return;
        }
        for (x, w) in self.block.iter_mut().zip(&self.window) {
            *x *= w;
        }
        if self.fft.process(&mut self.block, &mut self.out).is_ok() {
            for (p, c) in self.power.iter_mut().zip(&self.out) {
                *p += f64::from(c.norm_sqr());
            }
            self.blocks += 1;
        }
    }

    /// where the sound stops (Hz, to 100 Hz): at a sharp cut, as an encoder leaves; 0 when there's
    /// none (the sound goes on to the top, or fades out gently); None when there was too little
    /// sound to tell
    pub fn cut(&self, rate: u32) -> Option<u32> {
        if self.blocks < MIN_BLOCKS || rate == 0 {
            return None;
        }
        let bin = f64::from(rate) / N as f64;
        let n = self.blocks as f64;
        // each bin's level (dB; a bin with nothing in it is very low, not minus infinity), summed
        // as it goes so a band's average is quick
        let mut sum = vec![0.0f64; self.power.len() + 1];
        for (k, p) in self.power.iter().enumerate() {
            sum[k + 1] = sum[k] + 10.0 * (p / n + 1e-30).log10();
        }
        let last = self.power.len() - 1;
        let level = |lo: f64, hi: f64| {
            let (a, b) = (((lo / bin).round() as usize).max(1), ((hi / bin).round() as usize).min(last));
            (b > a).then(|| (sum[b + 1] - sum[a]) / (b + 1 - a) as f64)
        };
        // (the very top is left out: some decoders roll off just below it)
        let top = f64::from(rate) / 2.0 - GAP;
        let mut best: Option<(f64, f64)> = None;
        let mut f = LOWEST;
        while f + GAP + BAND <= top {
            if let (Some(below), Some(above)) = (level(f - GAP - BAND, f - GAP), level(f + GAP, f + GAP + BAND)) {
                if best.is_none_or(|(d, _)| below - above > d) {
                    best = Some((below - above, f));
                }
            }
            f += bin;
        }
        let Some((drop, at)) = best else { return Some(0) };
        // and above the cut it stays down, all the way up (a dip isn't a cut)
        let stays = level(at - GAP - BAND, at - GAP).zip(level(at + GAP, top)).is_some_and(|(below, rest)| below - rest >= DROP_DB);
        Some(if drop >= DROP_DB && stays { (at / 100.0).round() as u32 * 100 } else { 0 })
    }
}

/// what a sharp stop at `cut` Hz sounds like, and the bitrate that goes with it
fn sounds_like(cut: u32) -> (&'static str, u32) {
    match cut {
        ..15_000 => ("an MP3 below 128k", 96),
        15_000..17_200 => ("a 128k MP3", 128),
        17_200..18_200 => ("a 160k MP3", 160),
        _ => ("a 192k MP3", 192),
    }
}

fn is_lossless(ext: &str, kbps: u32) -> bool {
    matches!(ext, "flac" | "wav" | "aif" | "aiff" | "aifc") || matches!(ext, "m4a" | "mp4" | "alac") && kbps >= 500
}

/// what the file says it is: "a FLAC", "a 320k MP3"
fn claim(ext: &str, kbps: u32) -> String {
    let lossy = |kind: &str| if kbps > 0 { format!("a {kbps}k {kind}") } else { format!("an {kind} file") };
    match ext {
        "flac" => "a FLAC".into(),
        "wav" => "a WAV".into(),
        "aif" | "aiff" | "aifc" => "an AIFF".into(),
        "m4a" | "mp4" | "alac" if is_lossless(ext, kbps) => "an ALAC".into(),
        "m4a" | "mp4" | "aac" => lossy("AAC"),
        "ogg" | "oga" => lossy("Ogg"),
        "mp3" => lossy("MP3"),
        _ => format!("a .{ext} file"),
    }
}

/// clipped stretches a minute (crate::songmap::Heard::clips) from which a song counts as clipped
/// (the page says so from here too: CLIP_SOME), and heavily clipped (CLIP_HEAVY). Measured on 468
/// of the author's songs: 1 in 8 is over 30 (loud masters: hardstyle, hyperpop), 1 in 20 over 300
pub const CLIP_SOME: f32 = 30.0;

/// is a song clipped (`clip`: as the analysis measured it, None: not measured)?
pub fn clipped(clip: Option<f32>) -> bool {
    clip.is_some_and(|c| c >= CLIP_SOME)
}

/// why a song may not sound as good as its file says, from its extension, bitrate and where its
/// sound stops (as the analysis measured it); None when nothing's suspect or it wasn't measured
pub fn suspect(ext: &str, kbps: u32, cut: Option<u32>) -> Option<String> {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    let (lossless, what) = (is_lossless(&ext, kbps), claim(&ext, kbps));
    let low_kbps = !lossless && matches!(ext.as_str(), "mp3" | "m4a" | "mp4" | "aac" | "ogg" | "oga") && (1..LOW_KBPS).contains(&kbps);
    let Some(cut) = cut.filter(|c| (1..SUSPECT_BELOW).contains(c)) else {
        return low_kbps.then(|| format!("{what}: low for a club system"));
    };
    let (like, like_kbps) = sounds_like(cut);
    let at = format!("{:.1} kHz", f64::from(cut) / 1000.0);
    if lossless || kbps >= like_kbps + 64 {
        Some(format!("{what}, but the sound stops at {at}, like {like}"))
    } else if low_kbps || like_kbps < LOW_KBPS {
        Some(format!("{what}: low for a club system (the sound stops at {at})"))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// white noise (a fixed pseudo-random sequence), with everything above `cut` Hz taken out
    /// (a brick wall, like an encoder's low-pass); `cut` 0: left as it is
    fn noise(rate: u32, secs: f32, cut: f32) -> Vec<f32> {
        let mut x: u32 = 12345;
        let n = (rate as f32 * secs) as usize & !1;
        let mut white: Vec<f32> = (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (x as f32 / u32::MAX as f32 - 0.5) * 0.5
            })
            .collect();
        if cut == 0.0 {
            return white;
        }
        let mut planner = RealFftPlanner::<f32>::new();
        let mut spec = planner.plan_fft_forward(n).make_output_vec();
        planner.plan_fft_forward(n).process(&mut white, &mut spec).unwrap();
        let first = (cut / rate as f32 * n as f32) as usize;
        spec.iter_mut().skip(first).for_each(|c| *c = Complex::new(0.0, 0.0));
        let mut out = vec![0.0; n];
        planner.plan_fft_inverse(n).process(&mut spec, &mut out).unwrap();
        out.iter().map(|v| v / n as f32).collect()
    }

    fn cut_of(samples: &[f32], rate: u32) -> Option<u32> {
        let mut s = Spectrum::new();
        for chunk in samples.chunks(1152) {
            s.add(chunk);
        }
        s.cut(rate)
    }

    #[test]
    fn a_sharp_cut_is_found_where_it_is() {
        let c = cut_of(&noise(44_100, 8.0, 16_000.0), 44_100).unwrap();
        assert!((15_800..=16_200).contains(&c), "{c}");
        let c = cut_of(&noise(48_000, 8.0, 19_500.0), 48_000).unwrap();
        assert!((19_300..=19_700).contains(&c), "{c}");
    }

    #[test]
    fn full_range_sound_has_no_cut() {
        assert_eq!(cut_of(&noise(44_100, 8.0, 0.0), 44_100), Some(0));
    }

    #[test]
    fn a_gentle_fade_is_no_cut() {
        // the highs fading out slowly (a one-pole low-pass, 6 dB an octave): no encoder did that
        let mut y = 0.0f32;
        let soft: Vec<f32> = noise(44_100, 8.0, 0.0)
            .into_iter()
            .map(|x| {
                y += 0.3 * (x - y);
                y
            })
            .collect();
        assert_eq!(cut_of(&soft, 44_100), Some(0));
    }

    #[test]
    fn silence_and_short_songs_tell_nothing() {
        assert_eq!(cut_of(&vec![0.0; 44_100 * 10], 44_100), None);
        assert_eq!(cut_of(&noise(44_100, 1.0, 0.0), 44_100), None);
    }

    /// real files: DUBPLATE_QUALITY_DIR=<folder> [DUBPLATE_QUALITY_MAX=n] cargo test --release
    /// quality_of_real_files -- --ignored --nocapture (each file's bitrate, cut and verdict)
    #[test]
    #[ignore = "needs a folder of real songs"]
    fn quality_of_real_files() {
        let dir = std::env::var("DUBPLATE_QUALITY_DIR").expect("DUBPLATE_QUALITY_DIR");
        let max = std::env::var("DUBPLATE_QUALITY_MAX").ok().and_then(|m| m.parse().ok()).unwrap_or(100);
        let (t0, mut n, mut bad) = (std::time::Instant::now(), 0, 0);
        for p in crate::sticks::folder_songs(&dir, max) {
            let kbps = crate::rekordbox::read_tags(&p).bitrate;
            let cut = crate::analysis::measure_cut(&p);
            let why = suspect(crate::paths::splitext(&p).1, kbps, cut);
            n += 1;
            bad += usize::from(why.is_some());
            println!("{kbps:>5}k {:>7} {} | {}", cut.map_or("-".into(), |c| c.to_string()), why.as_deref().unwrap_or("ok"), crate::paths::basename(&p));
        }
        println!("{n} files, {bad} suspect, {:.1} s", t0.elapsed().as_secs_f32());
    }

    #[test]
    fn what_is_suspect_and_why() {
        assert_eq!(suspect(".flac", 900, Some(16_000)).as_deref(), Some("a FLAC, but the sound stops at 16.0 kHz, like a 128k MP3"));
        assert_eq!(suspect("mp3", 320, Some(16_000)).as_deref(), Some("a 320k MP3, but the sound stops at 16.0 kHz, like a 128k MP3"));
        assert_eq!(suspect("mp3", 128, Some(16_900)).as_deref(), Some("a 128k MP3: low for a club system (the sound stops at 16.9 kHz)"));
        assert_eq!(suspect("m4a", 128, Some(0)).as_deref(), Some("a 128k AAC: low for a club system"));
        assert_eq!(suspect("wav", 1411, Some(18_000)).as_deref(), Some("a WAV, but the sound stops at 18.0 kHz, like a 160k MP3"));
        // honest, and good enough: a 192k MP3, a 320k MP3, a real FLAC (cut by its master at 20 kHz)
        assert_eq!(suspect("mp3", 192, Some(18_600)), None);
        assert_eq!(suspect("mp3", 320, Some(20_500)), None);
        assert_eq!(suspect("flac", 900, Some(20_000)), None);
        assert_eq!(suspect("flac", 900, Some(0)), None);
        // not measured: nothing said
        assert_eq!(suspect("flac", 0, None), None);
        // an ALAC is lossless, an AAC in the same .m4a isn't
        assert!(suspect("m4a", 1000, Some(16_000)).is_some_and(|w| w.starts_with("an ALAC, but")));
    }
}
