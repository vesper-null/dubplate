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
    /// from the file's tags, for browsing
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub genre: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub year: u16,
    /// where the sound stops (Hz): a sharp cut there, as an encoder leaves; 0 when there's none.
    /// None: too little sound to tell, or analysed before this was measured
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<u32>,
    /// the file's bitrate, kbps (0: not known)
    #[serde(default, skip_serializing_if = "is_zero")]
    pub kbps: u32,
    /// the song map (crate::songmap): where its beat plays and stops, its breaks and drops, in
    /// bars. None: too short to map, or analysed before maps were made
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map: Option<crate::songmap::Map>,
    /// how much is going on in it, 1 to 10 (crate::songmap::energy)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy: Option<f32>,
    /// how often a minute its sound is cut off at full scale (crate::songmap::Heard::clips); None:
    /// analysed before that was measured
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<f32>,
}

fn is_zero<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// what an analysis is made of now: entries from before are done again (3 and 4 only have their
/// tags read again: 3 kept no genre, 4 only a song's first genre field; 5 is only decoded again,
/// to measure where its sound stops; 5 and 6 have their beat grid found again for their song
/// map, energy and clipping, their BPM and key kept)
const VERSION: u8 = 7;

/// one file's analysis, valid while the file has this size and date
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Entry {
    size: u64,
    mtime: u64,
    #[serde(default)]
    v: u8,
    /// audio fingerprint of about 20 s from the start (Chromaprint, base64), for duplicates
    #[serde(default, skip_serializing_if = "String::is_empty")]
    fp: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    facts: Option<Facts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// the BPM range it was analysed in, when not the default (see `range`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    r: Option<(u16, u16)>,
}

impl Entry {
    /// the sound it's the analysis of, for telling whether a changed file still sounds the same
    fn sound(&self) -> Option<Sound> {
        let f = self.facts.as_ref().filter(|_| !self.fp.is_empty())?;
        Some(Sound { fp: self.fp.clone(), kbps: f.kbps, secs: f.secs })
    }
}

/// what tells one state of a song's file from another without analysing it again: the
/// fingerprint of its first 140 s (as `analyse` keeps it), its bitrate and its length. A tagger
/// (Lidarr, Picard, dubplate's own editor) changes a file's size and date but none of these.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Sound {
    pub fp: String,
    /// kbps (0: not known)
    pub kbps: u32,
    /// seconds (0: not known)
    pub secs: f32,
}

impl Sound {
    /// the same sound: the same fingerprint, and the same bitrate and about the same length
    /// where both are known (a re-encode or a cut end changes those, though its start may
    /// fingerprint the same)
    pub fn same_as(&self, other: &Sound) -> bool {
        !self.fp.is_empty()
            && self.fp == other.fp
            && (self.kbps == 0 || other.kbps == 0 || self.kbps == other.kbps)
            && (self.secs <= 0.0 || other.secs <= 0.0 || (self.secs - other.secs).abs() < 1.0)
    }
}

/// a file's sound as it is now, from decoding only as much as the fingerprint needs (a small
/// part of analysing it); `kbps` its bitrate, from its tags
pub fn sound_of(path: &str, kbps: u32) -> Option<Sound> {
    let mut stream = rbl_audio::MonoStream::open(std::path::Path::new(&paths::longp(path))).ok()?;
    let rate = stream.sample_rate();
    let secs = stream.expected_frames().map_or(0.0, |f| f as f32 / rate.max(1) as f32);
    let mut printer = Printer::new(rate);
    while let Some((chunk, _stereo)) = stream.next_frames() {
        if !printer.feed(chunk) {
            break;
        }
    }
    Some(Sound { fp: b64(&printer.finish()), kbps, secs })
}

/// a file's sound as it is now: its analysis's, if it has one for the file as it is, else
/// decoded (see `sound_of`)
pub fn sound_now(path: &str, kbps: u32) -> Option<Sound> {
    let (size, mtime) = stamp(path)?;
    let known = with_store(|s| s.map.get(path).filter(|e| e.size == size && e.mtime == mtime).and_then(Entry::sound));
    known.or_else(|| std::panic::catch_unwind(|| sound_of(path, kbps)).ok().flatten())
}

#[derive(Default)]
struct Store {
    map: HashMap<String, Entry>,
    loaded: bool,
    unsaved: usize,
    saved_at: Option<std::time::Instant>,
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
        s.saved_at = Some(std::time::Instant::now());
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

/// songs whose tags dubplate just changed (their sound is the same): each analysis stays, with
/// the file's new size and date and its tags' genre and year. Only one that was of the file as
/// it was before the change (`was`: size, seconds).
pub fn retagged(songs: &[(String, (u64, u64))]) {
    let mut any = false;
    for (path, was) in songs {
        let Some(now) = stamp(path) else { continue };
        let tags = crate::rekordbox::read_tags(path);
        with_store(|s| {
            if let Some(e) = s.map.get_mut(path).filter(|e| (e.size, e.mtime) == *was) {
                (e.size, e.mtime) = now;
                if let Some(f) = e.facts.as_mut() {
                    f.genre = tags.genres;
                    f.year = tags.year;
                }
                any = true;
            }
        });
    }
    if any {
        save_store();
    }
}

/// the song's analysis, if it has one for the file as it is now: Ok(facts), Err(why it couldn't
/// be analysed), or None (not analysed yet)
pub fn lookup(path: &str, size: u64, mtime: u64) -> Option<Result<Facts, String>> {
    let own = lookup_own(path, size, mtime);
    if own.as_ref().is_some_and(|(_, v)| *v >= VERSION) {
        return own.map(|(r, _)| r);
    }
    // one of dubplate's own copies: the same song as its original, analysed once (its own
    // analysis, from before it was known as a copy, only while the original's is no newer)
    let original = || {
        let o = crate::copy::Ledger::original(path)?;
        let (size, mtime) = stamp(&o)?;
        lookup_own(&o, size, mtime)
    };
    match (own, original()) {
        (Some((r, v)), Some((o, ov))) => Some(if ov > v && o.is_ok() { o } else { r }),
        (own, o) => own.or(o).map(|(r, _)| r),
    }
}

/// a file's own analysis as it is now, and the version of dubplate's analysis it's from
fn lookup_own(path: &str, size: u64, mtime: u64) -> Option<(Result<Facts, String>, u8)> {
    with_store(|s| {
        let e = s.map.get(path).filter(|e| e.size == size && e.mtime == mtime)?;
        let r = match (&e.facts, &e.error) {
            (Some(f), _) => Ok(f.clone()),
            (None, Some(err)) => Err(err.clone()),
            (None, None) => Err("not analysed".into()),
        };
        Some((r, e.v))
    })
}

/// the same, looking the file up on disk, with your BPM for it if you gave one (crate::bpmfix),
/// else puppi3's Track Analyzer's where no DJ app has one (crate::puppi3data::tempo)
pub fn facts_of(path: &str) -> Option<Facts> {
    let (size, mtime) = stamp(path)?;
    let mut f = lookup(path, size, mtime)?.ok()?;
    if let Some((b, _)) = tempo_of(path, size, &f) {
        f.bpm = b;
    }
    // its map in bars at that tempo (twice the tempo, twice the bars)
    let bpm = f.bpm;
    f.map = f.map.map(|m| m.at_tempo(bpm));
    Some(f)
}

/// the BPM one song is taken at instead of the one heard (`f`'s), and whether it's puppi3's
pub fn tempo_of(path: &str, size: u64, f: &Facts) -> Option<(f32, bool)> {
    if let Some(b) = crate::bpmfix::of_song(path) {
        return Some((b, false));
    }
    let p3 = crate::puppi3data::results();
    let hers = p3.of(path, Some(f.secs)).or_else(|| p3.of_song(&crate::copy::Ledger::copies(), path, Some(f.secs)))?;
    hers.bpm?;
    let (apps, _) = crate::mixxx::dj_collections();
    let app_bpm = apps.iter().find_map(|(_, c)| c.find_listed(path, size)).is_some_and(|e| e.bpm.is_some());
    crate::puppi3data::tempo(None, app_bpm, Some(hers), Some(f.bpm), crate::puppi3data::bpm_on())
}

/// the facts the analysis found, as it heard them (no BPM of yours or puppi3's)
pub fn heard_facts(path: &str) -> Option<Facts> {
    let (size, mtime) = stamp(path)?;
    lookup(path, size, mtime)?.ok()
}


/// a song's facts with your BPM for it, if you gave one, and the BPM the analysis heard then
fn with_fix<'a>(facts: Option<&'a Facts>, fix: Option<f32>) -> (Option<std::borrow::Cow<'a, Facts>>, Option<f32>) {
    match (facts, fix) {
        (Some(f), Some(b)) if (f.bpm - b).abs() > 0.004 => (Some(std::borrow::Cow::Owned(Facts { bpm: b, ..f.clone() })), Some(f.bpm)),
        (f, _) => (f.map(std::borrow::Cow::Borrowed), None),
    }
}

/// of these songs, the ones that may not sound as good as their files say ({path, why}), and the
/// ones not analysed yet, so not checked. `measure`: analyse those now, one after another (for a
/// download or two, not a whole set)
pub fn suspects(songs: &[String], measure: bool) -> Value {
    let (mut suspect, mut unchecked, mut analysed) = (Vec::new(), Vec::new(), false);
    for p in songs {
        let Some((size, mtime)) = stamp(p) else { continue };
        // Some(facts) analysed (None: it couldn't be), None not yet (or before its highs were measured)
        let mut facts = with_store(|s| s.map.get(p).filter(|e| e.size == size && e.mtime == mtime && (e.v >= VERSION || e.error.is_some())).map(|e| e.facts.clone()));
        if facts.is_none() && measure {
            let (r, its_range, _) = analyse_or_keep(p, size, mtime, range());
            facts = Some(r.as_ref().ok().map(|a| a.facts.clone()));
            record(p, size, mtime, its_range, r);
            analysed = true;
        }
        match facts {
            None => unchecked.push(p.clone()),
            Some(f) => {
                if let Some(why) = f.and_then(|f| crate::quality::suspect(paths::splitext(p).1, f.kbps, f.cut)) {
                    suspect.push(json!({"path": p, "name": paths::basename(p), "why": why}));
                }
            }
        }
    }
    // (kept now: a download's check shouldn't wait for the next save)
    if analysed {
        save_store();
    }
    json!({"suspect": suspect, "unchecked": unchecked, "analysing": job().running})
}

/// keep a song's analysis (`range`: the BPM range its BPM is from)
fn record(path: &str, size: u64, mtime: u64, range: Option<(u16, u16)>, r: Result<Analysed, String>) {
    let save = with_store(|s| {
        let (facts, error, fp, v) = match r {
            Ok(a) => (Some(a.facts), None, b64(&a.fp), a.v),
            Err(e) => (None, Some(e), String::new(), VERSION),
        };
        let r = range.filter(|r| *r != DEFAULT_RANGE);
        s.map.insert(path.to_string(), Entry { size, mtime, v, fp, facts, error, r });
        s.unsaved += 1;
        // the file grows with the library: saved every few hundred songs or minute or two
        s.unsaved >= 300 || s.saved_at.is_none_or(|t| t.elapsed().as_secs() >= 90)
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

/// a fingerprint as text, and back
fn b64(fp: &[u32]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = fp.iter().flat_map(|v| v.to_le_bytes()).collect();
    let mut o = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for k in 0..4 {
            o.push(if k <= c.len() { A[(n >> (18 - 6 * k) & 63) as usize] as char } else { '=' });
        }
    }
    o
}

fn unb64(s: &str) -> Vec<u32> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    };
    let mut bytes = Vec::with_capacity(s.len() / 4 * 3);
    for c in s.as_bytes().chunks(4) {
        let v: Vec<u8> = c.iter().filter_map(|b| val(*b)).collect();
        let n = v.iter().enumerate().fold(0u32, |n, (k, x)| n | (u32::from(*x) << (18 - 6 * k)));
        bytes.extend(n.to_be_bytes()[1..].iter().take(v.len().saturating_sub(1)));
    }
    bytes.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect()
}

/// a song's facts and its fingerprint
pub struct Analysed {
    pub facts: Facts,
    pub fp: Vec<u32>,
    /// the version of dubplate's analysis it's at: VERSION, unless what's new since couldn't be
    /// measured this time (the file couldn't be read), so it's tried again
    pub v: u8,
}

/// the fingerprint keeps blocks of the song from these times (seconds), as far as the song goes:
/// an instrumental or another mix often starts the same, so the start alone isn't enough
const FP_AT: [f32; 4] = [8.0, 40.0, 80.0, 130.0];
/// items per block (each about 0.124 s, so 5 s)
const FP_BLOCK: usize = 40;
/// how much audio the fingerprint needs: up to the end of the last block, and a little more
const FP_SECS: f32 = 140.0;

/// the fingerprint `analyse` keeps, made from the sound as it's decoded
struct Printer {
    printer: rusty_chromaprint::Fingerprinter,
    /// seconds per fingerprint item
    item: f32,
    /// samples it still wants
    left: u64,
    on: bool,
}

impl Printer {
    fn new(rate: u32) -> Printer {
        let config = rusty_chromaprint::Configuration::preset_test2();
        let mut printer = rusty_chromaprint::Fingerprinter::new(&config);
        let on = printer.start(rate, 1).is_ok();
        // enough audio for the fingerprint's items (each about 0.124 s), with some to spare
        Printer { printer, item: config.item_duration_in_seconds(), left: (FP_SECS * rate as f32) as u64, on }
    }

    /// takes in the next samples; false once it has all it wants
    fn feed(&mut self, chunk: &[f32]) -> bool {
        if self.on {
            let pcm: Vec<i16> = chunk.iter().map(|x| (x.clamp(-1.0, 1.0) * 32767.0) as i16).collect();
            self.printer.consume(&pcm);
            self.left = self.left.saturating_sub(chunk.len() as u64);
            self.on = self.left > 0;
        }
        self.on
    }

    /// the blocks the song is long enough for, one after another
    fn finish(mut self) -> Vec<u32> {
        self.printer.finish();
        let all = self.printer.fingerprint();
        FP_AT
            .iter()
            .map(|t| (t / self.item) as usize)
            .filter(|start| start + FP_BLOCK <= all.len())
            .flat_map(|start| all[start..start + FP_BLOCK].iter().copied())
            .collect()
    }
}

/// analyse one file: BPM (heard in `range`, see `range()`), key, loudness and length, and its
/// fingerprint
pub fn analyse(path: &str, range: (u16, u16)) -> Result<Analysed, String> {
    let mut stream = rbl_audio::MonoStream::open(std::path::Path::new(&paths::longp(path))).map_err(|e| format!("can't read the audio ({e})"))?;
    let _one = crate::rekordbox::one_long_at_a_time(&stream, std::fs::metadata(paths::longp(path)).map_or(0, |m| m.len()));
    let rate = stream.sample_rate();
    let cap = (crate::rekordbox::DECODE_CAP_SECS * f64::from(rate)) as usize;
    let mut head: Vec<f32> = Vec::with_capacity(stream.expected_frames().map_or(1 << 22, |f| usize::try_from(f).unwrap_or(cap)).min(cap));
    let mut meter = ebur128::EbuR128::new(1, rate, ebur128::Mode::I | ebur128::Mode::LRA).ok();
    let mut printer = Printer::new(rate);
    let mut frames_total: u64 = 0;
    let mut spectrum = crate::quality::Spectrum::new();
    let mut listener = crate::songmap::Listener::new(rate, stream.source_channels(), crate::rekordbox::DECODE_CAP_SECS);
    while let Some((chunk, stereo)) = stream.next_frames() {
        frames_total += chunk.len() as u64;
        spectrum.add(chunk);
        listener.push(chunk, stereo);
        if let Some(m) = meter.as_mut() {
            if m.add_frames_f32(chunk).is_err() {
                meter = None;
            }
        }
        if head.len() < cap {
            let take = chunk.len().min(cap - head.len());
            head.extend_from_slice(&chunk[..take]);
        }
        printer.feed(chunk);
    }
    let fp = printer.finish();
    if head.is_empty() {
        return Err("the file has no audio in it".into());
    }
    let analysis = rbl_analysis::analyse_with(&head, rate, options_for(range));
    let finite = |v: f64| (v.is_finite() && v > -70.0).then_some(v as f32);
    let (lufs, lra) = meter.map_or((None, None), |m| (m.loudness_global().ok().and_then(finite), m.loudness_range().ok().filter(|v| v.is_finite()).map(|v| v as f32)));
    let key = analysis.key.as_ref();
    let tags = crate::rekordbox::read_tags(path);
    let reading = crate::songmap::read(listener.finish(), &analysis.tempo.beats, analysis.tempo.bpm as f32);
    let facts = Facts {
        genre: tags.genres,
        year: tags.year,
        bpm: analysis.tempo.bpm as f32,
        key: key.map(|k| k.name.clone()).unwrap_or_default(),
        camelot: key.map(rbl_analysis::MusicalKey::camelot).unwrap_or_default(),
        lufs,
        lra,
        secs: frames_total as f32 / rate.max(1) as f32,
        cut: spectrum.cut(rate),
        kbps: tags.bitrate,
        map: reading.map,
        energy: reading.energy,
        clip: Some(reading.clip),
    };
    Ok(Analysed { facts, fp, v: VERSION })
}

/// a song analysed before its map, energy and clipping were measured (and, `cut_too`, where its
/// sound stops): decoded again and its beat grid found again (in `range`, the BPM range it was
/// analysed in) for them. Its BPM, key and loudness stay as they were: the same analysis of the
/// same sound finds the same ones. False when the file couldn't be opened
fn remeasure(path: &str, range: (u16, u16), facts: &mut Facts, cut_too: bool) -> bool {
    let Ok(mut stream) = rbl_audio::MonoStream::open(std::path::Path::new(&paths::longp(path))) else { return false };
    let _one = crate::rekordbox::one_long_at_a_time(&stream, std::fs::metadata(paths::longp(path)).map_or(0, |m| m.len()));
    let rate = stream.sample_rate();
    let cap = (crate::rekordbox::DECODE_CAP_SECS * f64::from(rate)) as usize;
    let mut head: Vec<f32> = Vec::with_capacity(stream.expected_frames().map_or(1 << 22, |f| usize::try_from(f).unwrap_or(cap)).min(cap));
    let mut spectrum = cut_too.then(crate::quality::Spectrum::new);
    let mut listener = crate::songmap::Listener::new(rate, stream.source_channels(), crate::rekordbox::DECODE_CAP_SECS);
    while let Some((chunk, stereo)) = stream.next_frames() {
        if let Some(sp) = spectrum.as_mut() {
            sp.add(chunk);
        }
        listener.push(chunk, stereo);
        if head.len() < cap {
            let take = chunk.len().min(cap - head.len());
            head.extend_from_slice(&chunk[..take]);
        }
    }
    if head.is_empty() {
        return true; // nothing to measure
    }
    let tempo = rbl_analysis::analyse_grid_with(&head, rate, options_for(range));
    drop(head);
    let reading = crate::songmap::read(listener.finish(), &tempo.beats, tempo.bpm as f32);
    facts.map = reading.map;
    facts.energy = reading.energy;
    facts.clip = Some(reading.clip);
    if let Some(sp) = spectrum {
        facts.cut = sp.cut(rate);
    }
    true
}

/// where a song's sound stops, from decoding it alone (a test's check on real songs)
#[cfg(test)]
pub(crate) fn measure_cut(path: &str) -> Option<u32> {
    let mut stream = rbl_audio::MonoStream::open(std::path::Path::new(&paths::longp(path))).ok()?;
    let mut spectrum = crate::quality::Spectrum::new();
    while let Some(chunk) = stream.next_chunk() {
        spectrum.add(chunk);
    }
    spectrum.cut(stream.sample_rate())
}

// ---------------------------------------------------------------------------- the job

#[derive(Serialize, Clone, Default)]
pub struct Job {
    pub running: bool,
    pub paused: bool,
    pub done: usize,
    pub total: usize,
    pub errors: usize,
    /// songs whose files changed but not their sound: their analysis was kept
    pub kept: usize,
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
pub fn todo(all: &[(String, u64, u64)], copies: &crate::library::Copies) -> Vec<String> {
    // dubplate's own copies in the library are analysed as their originals (once), as the
    // Library shows them
    let mut seen = std::collections::HashSet::new();
    let all: Vec<(String, u64, u64)> = all
        .iter()
        .map(|(p, size, mtime)| copies.get(p).map_or_else(|| (p.clone(), *size, *mtime), |o| (o.path.clone(), o.size, o.mtime)))
        .filter(|(p, _, _)| seen.insert(p.clone()))
        .collect();
    let range = range();
    with_store(|s| {
        all.iter()
            .filter(|(p, size, mtime)| !s.map.get(p).is_some_and(|e| e.size == *size && e.mtime == *mtime && (e.v >= VERSION || e.error.is_some()) && !again_in(e, range)))
            .map(|(p, _, _)| p.clone())
            .collect()
    })
}

/// one file's analysis as it is now (`size`, `mtime`), the BPM range that's from, and whether
/// an earlier one was kept because only the file's tags or date changed. Analysed again only
/// as far as needed: a file analysed before all its genres were kept, or before its highs were
/// measured, has only its tags read again and its sound decoded (no BPM or key); one whose
/// size or date changed keeps its analysis if it still sounds the same (see `Sound`), with its
/// tags read again (puppi3's Track Analyzer 2.0 does the same). Either only while the BPM range
/// wasn't changed in a way that may change its BPM.
fn analyse_or_keep(p: &str, size: u64, mtime: u64, range: (u16, u16)) -> (Result<Analysed, String>, Option<(u16, u16)>, bool) {
    let earlier = with_store(|st| {
        let e = st.map.get(p).filter(|e| e.v >= 3 && !again_in(e, range))?;
        Some((e.sound()?, e.facts.clone()?, e.v, e.r, (e.size, e.mtime) == (size, mtime)))
    });
    // (one analysed by this dubplate as the file is now is analysed again: that was asked for)
    if let Some((was, mut facts, v, its_range, same_file)) = earlier.filter(|&(_, _, v, _, same_file)| !same_file || v < VERSION) {
        let tags = crate::rekordbox::read_tags(p);
        let kept = !same_file && std::panic::catch_unwind(|| sound_of(p, tags.bitrate)).ok().flatten().is_some_and(|now| was.same_as(&now));
        if same_file || kept {
            facts.genre = tags.genres;
            facts.year = tags.year;
            facts.kbps = tags.bitrate;
            let mut now_v = VERSION;
            if v < VERSION {
                let range = its_range.unwrap_or(DEFAULT_RANGE);
                let mut again = facts.clone();
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| remeasure(p, range, &mut again, v < 6))) {
                    Ok(true) => facts = again,
                    // it couldn't be opened just now (a share that dropped, a file in use): next time
                    Ok(false) => now_v = v,
                    // one that trips up the decoder keeps what it had
                    Err(_) => {}
                }
            }
            return (Ok(Analysed { facts, fp: unb64(&was.fp), v: now_v }), its_range, kept);
        }
    }
    // a file that trips up the decoder is recorded as unreadable, the rest go on
    (std::panic::catch_unwind(|| analyse(p, range)).unwrap_or_else(|_| Err("dubplate couldn't analyse this file (it may be damaged)".into())), Some(range), false)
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
    let range = range();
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
                    let (r, its_range, kept) = analyse_or_keep(p, size, mtime, range);
                    let failed = r.is_err();
                    record(p, size, mtime, its_range, r);
                    let mut j = JOB.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    j.done += 1;
                    j.errors += usize::from(failed);
                    j.kept += usize::from(kept);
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
        let todo = todo(&lib.file_stamps(), &lib.own_copies());
        if !todo.is_empty() {
            let _ = start(todo, "new songs");
        }
    });
}

// ---------------------------------------------------------------------------- the BPM range

/// the BPM ranges songs can be analysed in (Settings → Analysis). A song is heard at a tempo
/// inside the range: one faster than its top comes out at half (190 BPM is 95 in 70-180), one
/// slower than its bottom at double. 70-180 is rbxport's and rekordbox's, and the default.
pub const RANGES: [(u16, u16); 4] = [(70, 180), (90, 180), (100, 200), (110, 220)];
pub const DEFAULT_RANGE: (u16, u16) = RANGES[0];

/// the range chosen in Settings ("analysis_range": [low, high])
pub fn range() -> (u16, u16) {
    range_in(&crate::discover::load_settings())
}

pub fn range_in(settings: &serde_json::Map<String, Value>) -> (u16, u16) {
    let r = settings.get("analysis_range").and_then(Value::as_array).and_then(|a| Some((u16::try_from(a.first()?.as_u64()?).ok()?, u16::try_from(a.get(1)?.as_u64()?).ok()?)));
    r.filter(|r| RANGES.contains(r)).unwrap_or(DEFAULT_RANGE)
}

/// the analysis's settings: rbxport's for sticks like rekordbox's, in this BPM range
pub fn options_for((lo, hi): (u16, u16)) -> rbl_analysis::AnalysisOptions {
    let mut o = rbl_analysis::AnalysisPreset::Rekordbox.options();
    if (lo, hi) != DEFAULT_RANGE {
        o.tempo.min_bpm = f64::from(lo);
        o.tempo.max_bpm = f64::from(hi);
    }
    o
}

/// is a song's BPM, heard in another range, one the range now chosen may hear differently? It
/// is when it's outside this range, or half or double of it is inside: that's the octave the
/// range decides. The rest keep their BPM, so a new range doesn't mean analysing everything.
fn again_in(e: &Entry, range: (u16, u16)) -> bool {
    let Some(f) = e.facts.as_ref().filter(|_| e.r.unwrap_or(DEFAULT_RANGE) != range) else { return false };
    let inside = |b: f32| b >= f32::from(range.0) - 0.5 && b <= f32::from(range.1) + 0.5;
    !inside(f.bpm) || inside(f.bpm * 2.0) || inside(f.bpm / 2.0)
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
    /// the genre: the DJ app's (puppi3's track analyzer fills Traktor's), else the file's tag, else
    /// the one puppi3's track analyzer heard (`p3_used` has "genre")
    pub genre_shown: String,
    /// the DJ app that knows the song (Traktor, Mixxx or Serato, the preferred one first), and its values
    pub app: Option<&'static str>,
    pub tk_bpm: Option<f64>,
    pub tk_key: Option<String>,
    pub tk_cues: usize,
    /// Traktor's colour 1-7 (0 none), "Hype NN" from its comment, stars
    pub tk_color: u8,
    pub tk_hype: Option<u8>,
    pub tk_rating: u8,
    pub differs: bool,
    /// the genres found online (Settings → Genres), and whether the song's own genre says
    /// something else
    pub online: Option<crate::genres::Online>,
    pub genre_differs: bool,
    /// why it may not sound as good as its file says (where its sound stops)
    pub suspect: Option<String>,
    /// "Analyse" would do it: never analysed, or by an older version of dubplate
    pub todo: bool,
    /// how often the DJ apps played it (all of them together), the last day one did, and by app
    /// ("Traktor 3 · Mixxx 1")
    pub plays: u32,
    pub last_played: String,
    pub plays_by: String,
    /// one of dubplate's own copies (a set copied into the music folder): its original's path
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy_of: Option<String>,
    /// your note on it (crate::notes), "" for none
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// the BPM the analysis heard, when you gave it another (crate::bpmfix; `bpm` is yours)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bpm_heard: Option<f32>,
    /// a DJ app has a beat grid for it in its collection (rekordbox sticks get that, not
    /// dubplate's); Serato's, in the song's own tags, only the song panel's waveform reads
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tk_grid: bool,
    /// to be analysed again because of the BPM range chosen in Settings
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub range_again: bool,
    /// what puppi3's Track Analyzer heard in it (crate::puppi3data), and which of that is used
    /// here because no DJ app has it: "genre", "color", "hype", "bpm" (`bpm_heard` is then dubplate's)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub p3: Option<crate::puppi3data::Song>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub p3_used: Vec<&'static str>,
}

/// "Not played lately": played before, but not in this many days
pub const NOT_LATELY_DAYS: i64 = 90;

/// a song's plays in every DJ app that knows it: (plays, last day, "Traktor 3 · Mixxx 1")
fn plays_of(apps: &[(&'static str, std::sync::Arc<crate::traktor::Collection>)], path: &str, size: u64) -> (u32, String, String) {
    let (mut n, mut last, mut by) = (0u32, String::new(), Vec::new());
    for (name, c) in apps {
        if let Some(e) = c.find_listed(path, size).filter(|e| e.plays > 0 || !e.last_played.is_empty()) {
            n = n.saturating_add(e.plays);
            if e.last_played > last {
                last.clone_from(&e.last_played);
            }
            by.push(format!("{name} {}", e.plays));
        }
    }
    (n, last, by.join(" · "))
}

pub const COLOR_NAMES: [&str; 8] = ["", "Red", "Orange", "Yellow", "Green", "Blue", "Violet", "Magenta"];

/// what a song is filed under when browsing by `group` (genres, which can be several, are
/// done in `library`)
fn group_of(group: &str, t: &crate::library::Track, facts: Option<&Facts>, color: u8) -> String {
    let or = |v: &str, none: &str| if v.trim().is_empty() { none.to_string() } else { v.trim().to_string() };
    match group {
        "artist" => or(&t.artist, "(no artist)"),
        "album" => if t.album.trim().is_empty() { "(no album)".into() } else { format!("{} – {}", or(&t.artist, "?"), t.album.trim()) },
        "key" => facts.map_or("(not analysed)".into(), |f| or(&f.camelot, "(no key heard)")),
        "color" => or(COLOR_NAMES.get(color as usize).copied().unwrap_or(""), "(no colour)"),
        _ => String::new(),
    }
}

/// browsing by folder: whether a song (`rel`, its path in the library) is inside the folder
/// `inside` (folder names from the music folder down), and if so the folder it's in one level
/// below that ("" = right in it)
fn folder_step<'a>(rel: &'a str, inside: &[&str]) -> Option<&'a str> {
    let mut dirs: Vec<&str> = rel.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    dirs.pop(); // the song's own file name
    if dirs.len() < inside.len() || dirs.iter().zip(inside).any(|(a, b)| a != b) {
        return None;
    }
    Some(dirs.get(inside.len()).copied().unwrap_or(""))
}

/// the Library view's numbers and charts, and a page of songs: `q` words to look for, `bpm_min` /
/// `bpm_max`, `keys` Camelot codes, `hype_min`, `show` all | analysed | todo | differs | genre |
/// errors (genre: the song's genre differs from the ones found online),
/// `year_min` / `year_max`, `genre` (names, a comma between them: any of them; a genre's whole
/// name is that genre, a part of one or a name ending in * every genre with it in the name),
/// `formats`, `color`,
/// `group` artist | album | genre | folder | key | color to browse by (its values come back as
/// `groups`, counted under the other filters) and `in` the value chosen (for folders, a path
/// like "Shiv/Nine Inch Nails": its songs, with its folders one level down as `groups`), `sort`
/// title | bpm | key | lufs | secs | hype. With `pairs` true: only the (artist, album) of every
/// song that matches, each once (to check their genres online).
///
/// `menus` has what the Library's menus can offer: for key, genre, year and hype, how many songs
/// each choice would leave, the other filters as they are (a choice with none isn't there).
pub fn library(lib: &crate::library::Library, b: &Value) -> Value {
    let s = |k: &str| b.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let n = |k: &str| b.get(k).and_then(Value::as_f64);
    let q: Vec<String> = crate::text::tokens(&s("q"));
    let keys: Vec<String> = b.get("keys").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
    let (lo, hi, hype_min) = (n("bpm_min"), n("bpm_max"), n("hype_min"));
    // the Library's typed filters: a genre (the song's own or one found online has it), file
    // formats, a DJ app colour (an unknown colour matches no song)
    let mut genre_want: Vec<GenreWant> = s("genre")
        .split(',')
        .map(|w| w.trim())
        .filter(|w| !w.trim_end_matches('*').trim().is_empty())
        .map(|w| {
            let part = w.trim_end_matches('*').trim();
            GenreWant { norm: crate::text::norm(part), key: crate::genres::key(part), whole: !w.ends_with('*') }
        })
        .collect();
    let (year_lo, year_hi) = (n("year_min"), n("year_max"));
    let formats: Vec<String> = b.get("formats").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_lowercase).collect()).unwrap_or_default();
    let color_want = s("color");
    // one song, by its path (the song panel opening a song from elsewhere)
    let only = s("path");
    let color_n: Option<usize> = (!color_want.trim().is_empty()).then(|| COLOR_NAMES.iter().position(|c| !c.is_empty() && c.eq_ignore_ascii_case(color_want.trim())).unwrap_or(usize::MAX));
    let show = s("show");
    let (group, chosen) = (s("group"), b.get("in").and_then(Value::as_str).map(str::to_string));
    let (apps, _) = crate::mixxx::dj_collections();
    // what puppi3's Track Analyzer heard, for what no DJ app has (and its BPM, if that's on)
    let (p3, p3_bpm) = (crate::puppi3data::results(), crate::puppi3data::bpm_on());
    let inside_owned: Vec<String> = if group == "folder" {
        chosen.as_deref().unwrap_or("").split('/').filter(|s| !s.is_empty()).map(str::to_string).collect()
    } else {
        Vec::new()
    };
    let inside: Vec<&str> = inside_owned.iter().map(String::as_str).collect();
    let mut rows: Vec<Row> = Vec::new();
    let (mut total, mut analysed, mut errors, mut differ, mut pending, mut hyped) = (0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    // "to go", split: never analysed / analysed before, by an older dubplate or the file changed since
    let mut stale = 0usize;
    // played in a DJ app, and of those, not in the last NOT_LATELY_DAYS days
    let (mut played, mut not_lately) = (0usize, 0usize);
    let lately = (chrono::Local::now().date_naive() - chrono::Duration::days(NOT_LATELY_DAYS)).format("%Y-%m-%d").to_string();
    let mut fmt_counts: HashMap<String, usize> = HashMap::new();
    let mut bins = [0usize; 23]; // 70-185 BPM in 5s
    let mut key_counts: HashMap<String, usize> = HashMap::new();
    let mut groups: HashMap<String, usize> = HashMap::new();
    let (mut checked, mut genre_differ, mut suspects, mut clipped) = (0usize, 0usize, 0usize, 0usize);
    // (the genres found online first, then the analysis: always in this order)
    let online_genres = crate::genres::cache();
    let mut memo = crate::genres::Memo::default();
    // browsing by genre: spellings of one genre ("Psy-Trance", "Psytrance") are one, under the
    // most common: (songs, spellings) by key
    const NO_GENRE: &str = "(no genre)";
    let mut genre_groups: HashMap<String, (usize, HashMap<String, usize>)> = HashMap::new();
    let chosen_key = chosen.as_deref().filter(|_| group == "genre").map(|c| if c == NO_GENRE { c.to_string() } else { crate::genres::key(c) });
    // dubplate's own copies are the same songs as their originals: listed only when asked for
    // (show: copies), when browsing their folder, or opened by their path, with the original's
    // analysis
    let copies = lib.own_copies();
    let n_copies = copies.len();
    // your notes on songs (a copy has its original's)
    let (notes, ledger) = (crate::notes::load(), crate::copy::Ledger::copies());
    // your BPMs for songs the analysis heard wrong, and the range songs are heard in
    let (fixes, range) = (crate::bpmfix::load(), range());
    // what the menus can offer: each choice's songs under the other filters
    let (mut menu_key, mut menu_year, mut menu_hype): (HashMap<String, usize>, HashMap<u16, usize>, HashMap<u8, usize>) = Default::default();
    let mut menu_genre: HashMap<String, (usize, HashMap<String, usize>)> = HashMap::new();
    with_store(|st| {
        // a genre asked for by its whole name (one a song has) is that genre; anything else, every
        // genre with it in the name
        if genre_want.iter().any(|w| w.whole) {
            let mut known = std::collections::HashSet::new();
            lib.each(|t| {
                let facts = st.map.get(&t.path).and_then(|e| e.facts.as_ref());
                let tk = apps.iter().find_map(|(_, c)| c.find_listed(&t.path, t.size));
                let hers = p3.of(&t.path, facts.map(|f| f.secs));
                let genre = genre_of(tk, hers, facts);
                let (online, _) = memo.song(&online_genres, &t.n_artist, &t.n_album, genre, |g| genre_parts(g).into_iter().map(|p| p.1).collect());
                known.extend(with_hers(with_online(genre_parts(genre), online), hers).into_iter().map(|p| p.0));
            });
            for w in &mut genre_want {
                w.whole = w.whole && known.contains(&w.key);
            }
        }
        lib.each(|t| {
            let orig = copies.get(&t.path);
            if show == "copies" {
                if orig.is_none() {
                    return;
                }
            } else if orig.is_some() && group != "folder" && only != t.path {
                return;
            }
            total += 1;
            let (key, size, mtime) = orig.map_or((&t.path, t.size, t.mtime), |o| (&o.path, o.size, o.mtime));
            let e = st.map.get(key).filter(|e| e.size == size && e.mtime == mtime);
            // what "Analyse" would do: songs never analysed, or analysed by an older version
            let range_again = e.is_some_and(|e| again_in(e, range));
            let todo_here = e.is_none_or(|e| e.v < VERSION && e.error.is_none()) || range_again;
            pending += usize::from(todo_here);
            let stale_here = todo_here && st.map.contains_key(key);
            stale += usize::from(stale_here);
            *fmt_counts.entry(t.ext.trim_start_matches('.').to_lowercase()).or_default() += 1;
            let found = apps.iter().find_map(|(name, c)| c.find_listed(&t.path, t.size).map(|en| (*name, en)));
            let tk = found.map(|(_, en)| en);
            let heard = e.and_then(|e| e.facts.as_ref());
            let hers = p3.of(&t.path, heard.map(|f| f.secs)).or_else(|| p3.of(key, heard.map(|f| f.secs)));
            let tempo = crate::puppi3data::tempo(crate::bpmfix::of(&fixes, &ledger, &t.path), tk.is_some_and(|e| e.bpm.is_some()), hers, heard.map(|f| f.bpm), p3_bpm);
            let (fixed, bpm_heard) = with_fix(heard, tempo.map(|t| t.0));
            let facts = fixed.as_deref();
            let error = e.and_then(|e| e.error.as_ref());
            let sus = facts.and_then(|f| crate::quality::suspect(&t.ext, f.kbps, f.cut));
            suspects += usize::from(sus.is_some());
            let clip_here = facts.is_some_and(|f| crate::quality::clipped(f.clip));
            clipped += usize::from(clip_here);
            let (plays, last_played, plays_by) = if found.is_some() { plays_of(&apps, &t.path, t.size) } else { (0, String::new(), String::new()) };
            let was_played = plays > 0 || !last_played.is_empty();
            // (a play with no date isn't known to be old)
            let not_lately_here = !last_played.is_empty() && last_played < lately;
            played += usize::from(was_played);
            not_lately += usize::from(not_lately_here);
            let dif = matches!((facts, tk), (Some(f), Some(tk)) if differs(f, tk));
            let app_hype = tk.and_then(crate::traktor::Entry::hype);
            let hype = app_hype.or(hers.and_then(|h| h.hype));
            let app_color = tk.map_or(0, |e| e.color);
            let color = if app_color > 0 { app_color } else { hers.map_or(0, |h| h.color) };
            let genre = genre_of(tk, hers, facts);
            // (whether the genres found online say something else is about the song's own genre,
            // the one a tag fix would change: not puppi3's)
            let own_genre = genre_of(tk, None, facts);
            let (online, gdif) = memo.song(&online_genres, &t.n_artist, &t.n_album, own_genre, |g| genre_parts(g).into_iter().map(|p| p.1).collect());
            checked += usize::from(online.is_some_and(|o| !o.genres.is_empty()));
            genre_differ += usize::from(gdif);
            if let Some(f) = facts {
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
            hyped += usize::from(hype.is_some());
            let keep = match show.as_str() {
                "analysed" => facts.is_some(),
                "todo" => todo_here,
                "never" => todo_here && !stale_here,
                "stale" => stale_here,
                "differs" => dif,
                "genre" => gdif,
                "suspect" => sus.is_some(),
                "clipped" => clip_here,
                "errors" => error.is_some(),
                "played" => was_played,
                "notlately" => not_lately_here,
                _ => true,
            } && (q.is_empty() || {
                let hay = crate::text::norm(&format!("{} {} {} {} {}", t.artist, t.title, t.album, t.rel, genre));
                q.iter().all(|w| hay.contains(w.as_str()))
            }) && (lo.is_none() && hi.is_none() || facts.is_some_and(|f| lo.is_none_or(|l| f64::from(f.bpm) >= l) && hi.is_none_or(|h| f64::from(f.bpm) <= h)))
                && (formats.is_empty() || formats.iter().any(|f| t.ext.eq_ignore_ascii_case(f)))
                && color_n.is_none_or(|c| c == usize::from(color))
                && (only.is_empty() || t.path == only);
            if !keep {
                return;
            }
            // the filters a menu can change, and browsing: a song that passes all but one counts for
            // that one's choices (what picking another would show); one that passes them all, for all
            let year = facts.map_or(0, |f| f.year);
            let genres = with_hers(with_online(genre_parts(genre), online), hers);
            let has_key = keys.is_empty() || facts.is_some_and(|f| keys.contains(&f.camelot));
            let has_hype = hype_min.is_none_or(|m| hype.is_some_and(|h| f64::from(h) >= m));
            let has_year = year_lo.is_none() && year_hi.is_none() || year > 0 && year_lo.is_none_or(|l| f64::from(year) >= l) && year_hi.is_none_or(|h| f64::from(year) <= h);
            let has_genre = genre_want.is_empty() || genre_want.iter().any(|w| w.finds(genre, online, &genres));
            // browsing: what this song is filed under, and whether it's in the one chosen (folders:
            // songs inside the chosen one, by the folder one level down)
            let mut parts = Vec::new();
            let (filed, in_group) = if group == "folder" {
                let Some(step) = folder_step(&t.rel, &inside) else { return };
                (if step.is_empty() { "(songs in this folder)".to_string() } else { step.to_string() }, true)
            } else if group == "genre" {
                // a song with several genres is under each of them
                parts = genre_parts(genre);
                if parts.is_empty() {
                    parts.push((NO_GENRE.into(), NO_GENRE.into()));
                }
                (String::new(), chosen_key.as_ref().is_none_or(|c| parts.iter().any(|p| p.0 == *c)))
            } else if !group.is_empty() {
                let g = group_of(&group, t, facts, color);
                let in_it = chosen.as_ref().is_none_or(|c| *c == g);
                (g, in_it)
            } else {
                (String::new(), true)
            };
            let misses = [has_key, has_hype, has_year, has_genre, in_group].iter().filter(|x| !**x).count();
            if misses > 1 {
                return;
            }
            let counts = |passes: bool| misses == 0 || !passes;
            if counts(in_group) {
                if group == "genre" {
                    for (k, name) in &parts {
                        let g = genre_groups.entry(k.clone()).or_default();
                        g.0 += 1;
                        *g.1.entry(name.clone()).or_default() += 1;
                    }
                } else if !group.is_empty() {
                    *groups.entry(filed).or_default() += 1;
                }
            }
            if counts(has_key) {
                if let Some(f) = facts.filter(|f| !f.camelot.is_empty()) {
                    *menu_key.entry(f.camelot.clone()).or_default() += 1;
                }
            }
            if counts(has_genre) {
                for (k, name) in &genres {
                    let g = menu_genre.entry(k.clone()).or_default();
                    g.0 += 1;
                    *g.1.entry(name.clone()).or_default() += 1;
                }
            }
            if counts(has_year) && year > 0 {
                *menu_year.entry(year).or_default() += 1;
            }
            if counts(has_hype) {
                if let Some(h) = hype {
                    *menu_hype.entry(h).or_default() += 1;
                }
            }
            if misses > 0 {
                return;
            }
            rows.push(Row {
                path: t.path.clone(),
                rel: t.rel.clone(),
                artist: t.artist.clone(),
                title: t.title.clone(),
                album: t.album.clone(),
                ext: t.ext.clone(),
                size: t.size,
                // (its map comes with its panel's waveform: crate::wave::view)
                facts: facts.map(|f| Facts { map: None, ..f.clone() }),
                error: error.cloned(),
                bpm_heard,
                tk_grid: tk.is_some_and(|e| e.bpm.zip(e.grid_ms).is_some_and(|(b, a)| crate::traktor::grid_ok(b, a))),
                range_again,
                genre_shown: genre.to_string(),
                app: found.map(|(name, _)| name),
                tk_bpm: tk.and_then(|e| e.bpm),
                tk_key: tk.and_then(|e| e.key.clone()),
                tk_cues: tk.map_or(0, |e| crate::traktor::cues(e).len()),
                tk_color: color,
                tk_hype: hype,
                p3_used: hers.map_or_else(Vec::new, |h| {
                    let mut used = Vec::new();
                    if !h.genre.is_empty() && genre == h.genre {
                        used.push("genre");
                    }
                    if app_color == 0 && h.color > 0 {
                        used.push("color");
                    }
                    if app_hype.is_none() && h.hype.is_some() {
                        used.push("hype");
                    }
                    if tempo.is_some_and(|t| t.1) && bpm_heard.is_some() {
                        used.push("bpm");
                    }
                    used
                }),
                p3: hers.cloned(),
                tk_rating: tk.map_or(0, |e| e.rating),
                differs: dif,
                online: online.cloned(),
                genre_differs: gdif,
                suspect: sus,
                todo: todo_here,
                plays,
                last_played,
                plays_by,
                copy_of: orig.map(|o| o.path.clone()),
                note: crate::notes::of(&notes, &ledger, &t.path).unwrap_or_default(),
            });
        });
    });
    drop(online_genres);
    for (n, names) in genre_groups_named(genre_groups) {
        groups.insert(names, n);
    }
    if b.get("pairs").and_then(Value::as_bool) == Some(true) {
        let mut seen = std::collections::HashSet::new();
        let pairs: Vec<(&str, &str)> = rows.iter().map(|r| (r.artist.as_str(), r.album.as_str())).filter(|p| seen.insert(*p)).collect();
        return json!({"pairs": pairs});
    }
    // the groups to browse, in the order a person looks for them
    let mut groups: Vec<(String, usize)> = groups.into_iter().collect();
    match group.as_str() {
        "key" => groups.sort_by_key(|(k, _)| (k.trim_end_matches(['A', 'B']).parse::<u8>().unwrap_or(99), k.ends_with('B'), k.clone())),
        "color" => groups.sort_by_key(|(k, _)| COLOR_NAMES.iter().position(|c| c == k).unwrap_or(99)),
        _ => groups.sort_by_cached_key(|(k, _)| (k.starts_with('('), k.to_lowercase())),
    }
    let desc = b.get("desc").and_then(Value::as_bool).unwrap_or(false);
    let num = |r: &Row, f: fn(&Facts) -> f32| r.facts.as_ref().map_or(f32::MAX, f);
    match s("sort").as_str() {
        "bpm" => rows.sort_by(|a, b| num(a, |f| f.bpm).total_cmp(&num(b, |f| f.bpm))),
        "key" => rows.sort_by_key(|r| r.facts.as_ref().map_or((99, 'Z'), |f| (f.camelot.trim_end_matches(['A', 'B']).parse::<u8>().unwrap_or(99), f.camelot.chars().last().unwrap_or('Z')))),
        "lufs" => rows.sort_by(|a, b| num(b, |f| f.lufs.unwrap_or(-99.0)).total_cmp(&num(a, |f| f.lufs.unwrap_or(-99.0)))),
        "secs" => rows.sort_by(|a, b| num(a, |f| f.secs).total_cmp(&num(b, |f| f.secs))),
        "hype" => rows.sort_by_key(|r| std::cmp::Reverse(r.tk_hype.unwrap_or(0))),
        // the most played first; the same count, the one played last first
        "plays" => rows.sort_by(|a, b| b.plays.cmp(&a.plays).then_with(|| b.last_played.cmp(&a.last_played))),
        // where the sound stops: suspect ones first, then the lowest cut, songs with none, not measured
        "cut" => rows.sort_by_key(|r| (r.suspect.is_none(), r.facts.as_ref().and_then(|f| f.cut).map_or(u32::MAX, |c| if c == 0 { u32::MAX - 1 } else { c }))),
        _ => rows.sort_by_cached_key(|r| (r.artist.to_lowercase(), r.title.to_lowercase())),
    }
    if desc {
        rows.reverse();
    }
    let matched = rows.len();
    // only the songs' paths (the tag editor's "the songs shown"): all of them, up to 1,000
    if b.get("paths_only").and_then(Value::as_bool) == Some(true) {
        return json!({"matched": matched, "paths": rows.iter().take(1000).map(|r| &r.path).collect::<Vec<_>>()});
    }
    let offset = b.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
    let limit = b.get("limit").and_then(Value::as_u64).unwrap_or(100).min(500) as usize;
    let page: Vec<Row> = rows.into_iter().skip(offset).take(limit).collect();
    let mut genre_menu: Vec<(usize, String)> = genre_groups_named(menu_genre);
    genre_menu.sort_by_cached_key(|(_, name)| name.to_lowercase());
    let menus = json!({
        "key": menu_key, "year": menu_year, "hype": menu_hype,
        "genre": genre_menu.into_iter().map(|(n, name)| json!([name, n])).collect::<Vec<_>>(),
    });
    let mut keys_sorted: Vec<(String, usize)> = key_counts.into_iter().collect();
    keys_sorted.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    json!({
        "total": total, "analysed": analysed, "pending": pending, "stale": stale, "never": pending - stale, "formats": fmt_counts, "errors": errors, "differs": differ, "hyped": hyped, "played": played, "not_lately": not_lately, "not_lately_days": NOT_LATELY_DAYS, "copies": n_copies,
        "genre_checked": checked, "genre_differs": genre_differ, "suspect": suspects, "clipped": clipped,
        "traktor": !apps.is_empty(), "apps": apps.iter().map(|(n, _)| *n).collect::<Vec<_>>(), "groups": groups,
        "bpm_bins": bins, "keys": keys_sorted, "menus": menus, "matched": matched, "rows": page, "job": job(), "auto": auto_on(),
    })
}

// ---------------------------------------------------------------------------- genres

/// one genre asked for in the Library: by its whole name (`key`, as `genres::key` spells it), or
/// every genre with `norm` in its name (the song's own, or one found online)
struct GenreWant {
    norm: String,
    key: String,
    whole: bool,
}

impl GenreWant {
    fn finds(&self, genre: &str, online: Option<&crate::genres::Online>, genres: &[(String, String)]) -> bool {
        if self.whole {
            return genres.iter().any(|(k, _)| *k == self.key);
        }
        crate::text::norm(genre).contains(&self.norm)
            || online.is_some_and(|o| o.genres.iter().any(|g| crate::text::norm(g).contains(&self.norm)))
            || genres.iter().any(|(_, name)| crate::text::norm(name).contains(&self.norm))
    }
}

/// browsing by genre: each genre's songs, under its most common spelling
fn genre_groups_named(groups: HashMap<String, (usize, HashMap<String, usize>)>) -> Vec<(usize, String)> {
    groups
        .into_values()
        .map(|(n, names)| (n, names.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0))).map(|(name, _)| name).unwrap_or_default()))
        .collect()
}

/// a song's genre: the DJ app's when it has one (puppi3's track analyzer writes its subgenre into
/// Traktor's), else the file's tag, else the one puppi3's track analyzer heard (crate::puppi3data:
/// its DJ genres don't take the place of a tag; writing them into tags is its own job)
fn genre_of<'a>(app: Option<&'a crate::traktor::Entry>, hers: Option<&'a crate::puppi3data::Song>, facts: Option<&'a Facts>) -> &'a str {
    // (hers only where the file is known to have none: a song not analysed yet may have one)
    app.map(|e| e.genre.as_str())
        .filter(|g| !g.trim().is_empty())
        .or(facts.map(|f| if f.genre.trim().is_empty() { hers.map_or("", |h| h.genre.as_str()) } else { f.genre.as_str() }))
        .unwrap_or("")
}

/// a song's genres with the ones puppi3's track analyzer heard added: a filter or a menu finds
/// the song by those too
fn with_hers(mut parts: Vec<(String, String)>, hers: Option<&crate::puppi3data::Song>) -> Vec<(String, String)> {
    for p in hers.map(|h| genre_parts(&h.genre)).unwrap_or_default() {
        if !parts.iter().any(|q| q.0 == p.0) {
            parts.push(p);
        }
    }
    parts
}

/// the first analysis that kept all of a song's genres: songs analysed before have none or only
/// their first one until analysed again
const GENRES_SINCE: u8 = 5;

/// a genre on this share of the library's songs or more is broad ("Electronic", "Pop"): it says
/// nothing about whether two songs go together
const BROAD: f32 = 0.05;

/// a genre is one of the set's when at least this share of the set's songs have it (so one
/// stray tag doesn't bring in its genre)
const SET_SHARE: f32 = 0.1;

/// how much the genre weighs in "songs that fit", next to the key (0 or 1), the BPM (up to about
/// 0.6) and the loudness (up to 2)
const GENRE_PULL: f32 = 2.0;

/// the genres in a genre tag, as (key, name). A tag can hold several ("Electronic;Psytrance",
/// "Goa / Psy-Trance"); the key leaves out case, accents, spaces and dashes, and names that mean
/// the same are one (`genres::key`), so "Psy-Trance", "Psychedelic Trance" and "Psytrance" are
/// the same genre.
fn genre_parts(tag: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for name in tag.split([';', '/', ',', '|', '\0']).map(str::trim) {
        let key = crate::genres::key(name);
        if !key.is_empty() && !out.iter().any(|(k, _)| *k == key) {
            out.push((key, name.to_string()));
        }
    }
    out
}

/// a song's genres with the ones found online for it added (Settings → Genres): they fill in songs
/// without a genre and say what a vague one ("Psychedelic") means
fn with_online(mut parts: Vec<(String, String)>, online: Option<&crate::genres::Online>) -> Vec<(String, String)> {
    if let Some(o) = online {
        for (g, name) in o.keyed.iter().zip(&o.genres) {
            if !g.key.is_empty() && !parts.iter().any(|p| p.0 == g.key) {
                parts.push((g.key.clone(), name.clone()));
            }
        }
    }
    parts
}

/// how many of the library's songs have each genre
#[derive(Default)]
struct GenreCounts {
    /// songs with any genre
    songs: usize,
    has: HashMap<String, usize>,
}

impl GenreCounts {
    fn add(&mut self, parts: &[(String, String)]) {
        if parts.is_empty() {
            return;
        }
        self.songs += 1;
        for (k, _) in parts {
            *self.has.entry(k.clone()).or_default() += 1;
        }
    }

    /// how much sharing this genre says about two songs: the rarer it is in the library, the
    /// more (the log of how rare, IDF), and nothing for a genre on `broad` of the songs or more
    fn weight(&self, key: &str, broad: f32) -> f32 {
        let has = self.has.get(key).copied().unwrap_or(0).max(1) as f32;
        (broad * self.songs as f32 / has).ln().max(0.0)
    }
}

/// a set's genres, each weighed by how rare it is and by how many of the set's songs have it
struct SetGenres {
    /// (key, name, weight), the most telling first
    has: Vec<(String, String, f32)>,
    /// what counted as broad when weighing them
    broad: f32,
}

impl SetGenres {
    /// the set's specific genres. When it only has broad ones ("Electronic"), those: a library
    /// with one genre per song ("Techno" on half of it, "House" on the rest) still sorts by
    /// genre. None when fewer than half its songs have a genre: too little to go by.
    fn new(counts: &GenreCounts, set: &[Vec<(String, String)>]) -> SetGenres {
        let tagged = set.iter().filter(|p| !p.is_empty()).count() as f32;
        if tagged == 0.0 || tagged * 2.0 < set.len() as f32 {
            return SetGenres { has: Vec::new(), broad: BROAD };
        }
        let mut seen: Vec<(&str, &str, usize)> = Vec::new();
        for (k, name) in set.iter().flatten() {
            match seen.iter_mut().find(|s| s.0 == k) {
                Some(s) => s.2 += 1,
                None => seen.push((k, name, 1)),
            }
        }
        seen.retain(|s| s.2 as f32 >= SET_SHARE * tagged);
        for broad in [BROAD, 1.0] {
            let mut has: Vec<(String, String, f32)> = seen
                .iter()
                .map(|&(k, name, n)| (k.to_string(), name.to_string(), counts.weight(k, broad) * n as f32 / tagged))
                .filter(|h| h.2 > 0.0)
                .collect();
            if !has.is_empty() {
                has.sort_by(|a, b| b.2.total_cmp(&a.2));
                return SetGenres { has, broad };
            }
        }
        SetGenres { has: Vec::new(), broad: BROAD }
    }

    /// how close a song's genres are to the set's, 0 to 1 (the cosine of the two, weighed): 0
    /// when it has none of the set's genres
    fn closeness(&self, counts: &GenreCounts, parts: &[(String, String)]) -> f32 {
        let (mut both, mut song) = (0.0_f32, 0.0_f32);
        for (k, _) in parts {
            let w = counts.weight(k, self.broad);
            song += w * w;
            if let Some(h) = self.has.iter().find(|h| h.0 == *k) {
                both += h.2 * w;
            }
        }
        if both <= 0.0 {
            return 0.0;
        }
        let set: f32 = self.has.iter().map(|h| h.2 * h.2).sum();
        (both / (set.sqrt() * song.sqrt())).min(1.0)
    }
}

/// a song that fits a set by BPM, key and loudness: its score (lower is better), genres, row
type Fit = (f32, Vec<(String, String)>, Value);

/// the best `limit` songs, with their genres weighed in when the set has genres: songs with none
/// of the set's genres are left out then, and songs without a genre too when `known` (most of
/// the library has genres; when it hasn't, they come after the ones in the set's genres). Also
/// how many were left out for another genre, and for having no genre.
fn pick(mut found: Vec<Fit>, set: &SetGenres, counts: &GenreCounts, known: bool, limit: usize) -> (Vec<Value>, usize, usize) {
    let (mut other, mut untagged) = (0, 0);
    if !set.has.is_empty() {
        found.retain_mut(|(score, parts, row)| {
            if parts.is_empty() {
                untagged += usize::from(known);
                *score += GENRE_PULL;
                return !known;
            }
            let c = set.closeness(counts, parts);
            if c <= 0.0 {
                other += 1;
                return false;
            }
            *score += (1.0 - c) * GENRE_PULL;
            // the set's genres it has, for the page (its own tag can name twenty)
            if let Some(o) = row.as_object_mut() {
                let shared: Vec<&str> = set.has.iter().filter(|h| parts.iter().any(|p| p.0 == h.0)).map(|h| h.1.as_str()).collect();
                o.insert("shared".into(), json!(shared));
            }
            true
        });
    }
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.truncate(limit);
    (found.into_iter().map(|f| f.2).collect(), other, untagged)
}

/// songs from the library that would fit a set: BPM close to the set's, keys next to the set's on
/// the Camelot wheel, about as loud, and in the set's genres (its telling ones: "Psytrance", not
/// "Electronic"). Best first.
pub fn fits(lib: &crate::library::Library, set: &[String], limit: usize) -> Value {
    // dubplate's own copies are their originals: a set song that's one stands for it, and none is
    // offered
    let copies = lib.own_copies();
    let set: Vec<String> = set.iter().map(|p| copies.get(p).map_or_else(|| p.clone(), |o| o.path.clone())).collect();
    let set = &set[..];
    // your BPMs for songs the analysis heard wrong (a copy isn't offered, so no copies' needed)
    let (fixes, ledger) = (crate::bpmfix::load(), HashMap::new());
    // what the DJ app knows (Traktor's, Mixxx's or Serato's genre, puppi3's hype), else what
    // puppi3's track analyzer heard (crate::puppi3data), else the file
    let (apps, _) = crate::mixxx::dj_collections();
    let app_entry = |path: &str, size: u64| apps.iter().find_map(|(_, c)| c.find_listed(path, size));
    let (p3, p3_bpm) = (crate::puppi3data::results(), crate::puppi3data::bpm_on());
    let (mut mine, mut set_hype, mut set_genres) = (Vec::new(), Vec::new(), Vec::new());
    for p in set {
        let app = app_entry(p, std::fs::metadata(crate::paths::longp(p)).map_or(0, |m| m.len()));
        let facts = facts_of(p);
        let hers = p3.of(p, facts.as_ref().map(|f| f.secs));
        set_hype.extend(app.and_then(crate::traktor::Entry::hype).or(hers.and_then(|h| h.hype)));
        set_genres.push(genre_parts(genre_of(app, hers, facts.as_ref())));
        mine.extend(facts);
    }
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
    // how hype the set is, where the DJ app has hype (puppi3's track analyzer): a gentle pull
    // toward songs as hype
    set_hype.sort_unstable();
    let mid_hype = set_hype.get(set_hype.len() / 2).copied();
    let mut loud: Vec<f32> = mine.iter().filter_map(|f| f.lufs).collect();
    loud.sort_by(f32::total_cmp);
    let mid = loud.get(loud.len() / 2).copied();
    // where each of the set's songs is in `set_genres`
    let set_at: HashMap<&String, usize> = set.iter().enumerate().map(|(i, p)| (p, i)).collect();
    let mut found: Vec<Fit> = Vec::new();
    // the analysed songs at the set's BPMs, by key (the song panel's Camelot wheel)
    let mut wheel_n: HashMap<String, usize> = HashMap::new();
    // the genres found online count too (taken before the analysis store, always in this order)
    let online_genres = crate::genres::cache();
    let mut memo = crate::genres::Memo::default();
    // how common each genre is, over the whole library; songs analysed before genres were kept
    let (mut counts, mut unread, mut analysed) = (GenreCounts::default(), 0usize, 0usize);
    with_store(|st| {
        lib.each(|t| {
            if copies.contains_key(&t.path) {
                return;
            }
            let e = st.map.get(&t.path).filter(|e| e.size == t.size && e.mtime == t.mtime);
            let app = app_entry(&t.path, t.size);
            let heard = e.and_then(|e| e.facts.as_ref());
            let hers = p3.of(&t.path, heard.map(|f| f.secs));
            let tempo = crate::puppi3data::tempo(crate::bpmfix::of(&fixes, &ledger, &t.path), app.is_some_and(|e| e.bpm.is_some()), hers, heard.map(|f| f.bpm), p3_bpm);
            let fixed = with_fix(heard, tempo.map(|t| t.0)).0;
            let facts = fixed.as_deref();
            let genre = genre_of(app, hers, facts);
            let parts = with_online(genre_parts(genre), memo.online(&online_genres, &t.n_artist, &t.n_album));
            counts.add(&parts);
            analysed += usize::from(facts.is_some());
            // (a genre from the DJ app is complete already)
            let app_genre = app.is_some_and(|a| !a.genre.trim().is_empty());
            unread += usize::from(!app_genre && e.is_some_and(|e| e.facts.is_some() && e.v < GENRES_SINCE));
            if let Some(&i) = set_at.get(&t.path) {
                set_genres[i] = parts;
                return;
            }
            let Some(f) = facts else { return };
            if f.bpm < lo || f.bpm > hi {
                return;
            }
            if !f.camelot.is_empty() {
                *wheel_n.entry(f.camelot.clone()).or_default() += 1;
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
            let hype = mid_hype.and_then(|_| app.and_then(crate::traktor::Entry::hype).or(hers.and_then(|h| h.hype)));
            let hype_gap = match (mid_hype, hype) {
                (Some(m), Some(h)) => f32::from(m.abs_diff(h)) / 3.0,
                _ => 0.0,
            };
            let score = f32::from(*rank) + near_bpm * 20.0 + loud_gap / 3.0 + hype_gap;
            found.push((score, parts, json!({
                "path": t.path, "rel": t.rel, "name": t.name, "ext": t.ext, "artist": t.artist, "album": t.album, "title": t.title, "size": t.size, "score": 1.0,
                "bpm": f.bpm, "key": f.key, "camelot": f.camelot, "lufs": f.lufs, "secs": f.secs, "hype": hype, "genre": genre,
                "energy": f.energy, "clip": f.clip,
            })));
        });
    });
    drop(online_genres);
    let genres = SetGenres::new(&counts, &set_genres);
    let (rows, other, untagged) = pick(found, &genres, &counts, counts.songs * 2 >= analysed, limit);
    json!({
        "rows": rows, "bpm": [lo, hi], "keys": wheel.keys().collect::<Vec<_>>(), "wheel": wheel_n,
        // the set's genres that counted, and the songs that fit otherwise but were left out
        "genres": genres.has.iter().take(4).map(|h| &h.1).collect::<Vec<_>>(),
        "other_genre": other, "no_genre": untagged, "unread": unread,
    })
}

/// a genre leads the songs suggested from outside the library when at least this share of the
/// set's songs has it: one song's "New Wave" in a psytrance set doesn't bring in new wave bands
const SET_MAIN: f32 = 0.3;

/// the set's genres (`SetGenres::has`) that enough of its songs have (SET_MAIN); all of them when
/// none has
fn main_genres(has: Vec<(String, String, f32)>, set: &[Vec<(String, String)>]) -> Vec<(String, String, f32)> {
    let tagged = set.iter().filter(|p| !p.is_empty()).count().max(1) as f32;
    let share = |k: &str| set.iter().filter(|p| p.iter().any(|x| x.0 == k)).count() as f32 / tagged;
    let main: Vec<_> = has.iter().filter(|h| share(&h.0) >= SET_MAIN).cloned().collect();
    if main.is_empty() { has } else { main }
}

/// a set's main genres, weighed against the whole library as "songs that fit" weighs them:
/// (key, name, weight), the most telling first (`main_genres`). None when too few of its songs
/// have a genre. Its songs don't need to be analysed for this; their genre tags do.
pub fn set_genres(lib: &crate::library::Library, set: &[String]) -> Vec<(String, String, f32)> {
    let (apps, _) = crate::mixxx::dj_collections();
    let p3 = crate::puppi3data::results();
    let copies = lib.own_copies();
    let set: Vec<String> = set.iter().map(|p| copies.get(p).map_or_else(|| p.clone(), |o| o.path.clone())).collect();
    let set_at: HashMap<&String, usize> = set.iter().enumerate().map(|(i, p)| (p, i)).collect();
    let mut of_set = vec![Vec::new(); set.len()];
    let mut counts = GenreCounts::default();
    // (taken before the analysis store, as in `fits`)
    let online = crate::genres::cache();
    let mut memo = crate::genres::Memo::default();
    with_store(|st| {
        lib.each(|t| {
            if copies.contains_key(&t.path) {
                return;
            }
            let facts = st.map.get(&t.path).filter(|e| e.size == t.size && e.mtime == t.mtime).and_then(|e| e.facts.as_ref());
            let app = apps.iter().find_map(|(_, c)| c.find_listed(&t.path, t.size));
            let parts = with_online(genre_parts(genre_of(app, p3.of(&t.path, facts.map(|f| f.secs)), facts)), memo.online(&online, &t.n_artist, &t.n_album));
            counts.add(&parts);
            if let Some(&i) = set_at.get(&t.path) {
                of_set[i] = parts;
            }
        });
    });
    drop(online);
    main_genres(SetGenres::new(&counts, &of_set).has, &of_set)
}

// ---------------------------------------------------------------------------- duplicates

/// how far apart two blocks are at their best alignment (shifted by up to 3 items, for
/// encoders' small delays): the share of bits that differ, 0 = the same audio
fn block_distance(a: &[u32], b: &[u32]) -> Option<f32> {
    let mut best: Option<f32> = None;
    for shift in -3i32..=3 {
        let (x, y) = if shift >= 0 { (&a[shift as usize..], b) } else { (a, &b[(-shift) as usize..]) };
        let n = x.len().min(y.len());
        if n < 30 {
            continue;
        }
        // most pairs are nothing alike: give up on a shift after its first 16 items
        let quick: u32 = x[..16].iter().zip(&y[..16]).map(|(p, q)| (p ^ q).count_ones()).sum();
        if quick as f32 / (16.0 * 32.0) > 0.35 {
            continue;
        }
        let bits: u32 = x[..n].iter().zip(&y[..n]).map(|(p, q)| (p ^ q).count_ones()).sum();
        let d = bits as f32 / (n as f32 * 32.0);
        best = Some(best.map_or(d, |b| b.min(d)));
    }
    best
}

/// how far apart two songs' fingerprints are, over the blocks both have: (the average, the
/// worst). None when there's nothing to compare, or a block is nothing alike.
fn distance(a: &[u32], b: &[u32]) -> Option<(f32, f32)> {
    let blocks = a.len().min(b.len()) / FP_BLOCK;
    if blocks == 0 {
        return None;
    }
    let (mut sum, mut worst) = (0.0_f32, 0.0_f32);
    for k in 0..blocks {
        let r = k * FP_BLOCK..(k + 1) * FP_BLOCK;
        let d = block_distance(&a[r.clone()], &b[r])?;
        sum += d;
        worst = worst.max(d);
    }
    Some((sum / blocks as f32, worst))
}

/// the same recording: other songs sit near 0.45. Another master of the same recording (louder,
/// another EQ) can be 0.2 apart, with a passage up to 0.3.
fn same_audio(a: &[u32], b: &[u32]) -> bool {
    distance(a, b).is_some_and(|(mean, worst)| mean < SAME && worst < SAME_WORST)
}

/// the version words of a title that always mean another recording, sorted
fn recording_marks(title: &str) -> Vec<String> {
    const MARKS: [&str; 11] = ["acoustic", "instrumental", "inst", "remix", "live", "acapella", "cappella", "acappella", "dub", "karaoke", "drumless"];
    // anywhere in the title ("TOY (Instrumental)", "KAGOSHIMA Instrumental"): copies of one
    // song share their title's words, so only a word one copy has and the other lacks counts
    let mut v: Vec<String> = crate::text::tokens(title).into_iter().filter(|w| MARKS.contains(&w.as_str())).collect();
    v.sort();
    v.dedup();
    v
}

/// numbers in a title outside brackets: a part, a movement, a numbered piece ("Part 3",
/// "Route One 046"). Years and versions in brackets ("(2011 Remaster)") don't count.
fn part_numbers(title: &str) -> Vec<u64> {
    let (mut depth, mut out, mut cur) = (0i32, Vec::new(), String::new());
    for c in title.chars().chain(std::iter::once(' ')) {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = (depth - 1).max(0),
            _ => {}
        }
        if depth == 0 && c.is_ascii_digit() {
            cur.push(c);
        } else if !cur.is_empty() {
            out.extend(cur.parse::<u64>().ok());
            cur.clear();
        }
    }
    out
}

/// the same audio: on average below this share of differing bits, and nowhere above SAME_WORST
const SAME: f32 = 0.24;
const SAME_WORST: f32 = 0.33;

fn lossless(ext: &str) -> bool {
    matches!(ext.to_ascii_lowercase().trim_start_matches('.'), "flac" | "wav" | "aiff" | "aif" | "alac" | "ape" | "wv")
}

/// songs saved more than once, found by their audio (not their names), from the analysed songs:
/// groups of copies, the best copy first. Reports only: nothing is changed.
pub fn duplicates(lib: &crate::library::Library) -> Value {
    struct Song {
        path: String,
        rel: String,
        ext: String,
        artist: String,
        title: String,
        size: u64,
        secs: f32,
        fp: Vec<u32>,
        lufs: Option<f32>,
        /// the version its title names ("instrumental", "extended mix"; "" for none)
        version: String,
        /// words in it that always mean another recording ("acoustic", "instrumental", …)
        marks: Vec<String>,
        parts: Vec<u64>,
        /// in the main music folder (not one of the "also look in" folders)
        main: bool,
    }
    let mut songs: Vec<Song> = Vec::new();
    let mut total = 0;
    let main_folder = paths::normcase(&lib.root());
    // dubplate's own copies are their originals again, never a duplicate of them
    let copies = lib.own_copies();
    with_store(|st| {
        lib.each(|t| {
            if copies.contains_key(&t.path) {
                return;
            }
            total += 1;
            let Some(e) = st.map.get(&t.path).filter(|e| e.size == t.size && e.mtime == t.mtime && !e.fp.is_empty()) else { return };
            let Some(f) = &e.facts else { return };
            songs.push(Song {
                path: t.path.clone(),
                rel: t.rel.clone(),
                ext: t.ext.clone(),
                artist: t.artist.clone(),
                title: t.title.clone(),
                size: t.size,
                secs: f.secs,
                fp: unb64(&e.fp),
                lufs: f.lufs,
                version: crate::text::split_version(&t.title).1,
                marks: recording_marks(&t.title),
                parts: part_numbers(&t.title),
                main: {
                    // inside it, not just named like it ("Music2" isn't in "Music")
                    let p = paths::normcase(&t.path);
                    p.starts_with(&main_folder) && (main_folder.ends_with(['/', '\\']) || p[main_folder.len()..].starts_with(['/', '\\']))
                },
            });
        });
    });
    songs.sort_by(|a, b| a.secs.total_cmp(&b.secs));
    // join copies: songs within 2 s of each other in length whose audio matches
    let mut parent: Vec<usize> = (0..songs.len()).collect();
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    for i in 0..songs.len() {
        for j in i + 1..songs.len() {
            if songs[j].secs - songs[i].secs > 2.0 {
                break;
            }
            // copies of the same audio are as loud as each other; another mix (drumless,
            // instrumental) of the same music usually isn't
            let loud_apart = matches!((songs[i].lufs, songs[j].lufs), (Some(x), Some(y)) if (x - y).abs() > 2.0);
            // and titles that name different versions (an instrumental, an acoustic version, a
            // remix) are different recordings, however alike their music is
            // or different numbered parts of one work
            let (pi, pj) = (&songs[i].parts, &songs[j].parts);
            let other_version = !crate::text::same_version(&songs[i].version, &songs[j].version)
                || songs[i].marks != songs[j].marks
                || (!pi.is_empty() && !pj.is_empty() && pi != pj);
            if !loud_apart && !other_version && same_audio(&songs[i].fp, &songs[j].fp) {
                let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                if a != b {
                    parent[b] = a;
                }
            }
        }
    }
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..songs.len() {
        let r = root(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let kbps = |s: &Song| if s.secs > 0.0 { (s.size as f32 * 8.0 / s.secs / 1000.0).round() as u32 } else { 0 };
    // lossless first, then the higher bitrate, then the main music folder over the others
    let quality = |s: &Song| (u8::from(lossless(&s.ext)), kbps(s), u8::from(s.main));
    let mut out: Vec<(u64, Value)> = Vec::new();
    let (mut extra, mut extra_bytes, mut lower) = (0usize, 0u64, 0usize);
    for (_, mut g) in groups.into_iter().filter(|(_, g)| g.len() > 1) {
        g.sort_by(|a, b| quality(&songs[*b]).cmp(&quality(&songs[*a])).then(songs[*a].rel.cmp(&songs[*b].rel)));
        let best = &songs[g[0]];
        let rows: Vec<Value> = g
            .iter()
            .enumerate()
            .map(|(k, &i)| {
                let s = &songs[i];
                let label = if k == 0 {
                    "best"
                } else if lossless(&s.ext) == lossless(&best.ext) && (kbps(s) as f32 >= kbps(best) as f32 * 0.9 || lossless(&s.ext)) {
                    "same"
                } else {
                    "lower"
                };
                json!({"path": s.path, "rel": s.rel, "ext": s.ext, "size": s.size, "secs": s.secs, "kbps": kbps(s), "artist": s.artist, "title": s.title, "label": label, "main": s.main})
            })
            .collect();
        extra += g.len() - 1;
        extra_bytes += g[1..].iter().map(|&i| songs[i].size).sum::<u64>();
        lower += usize::from(rows.iter().any(|r| r["label"] == "lower"));
        out.push((g[1..].iter().map(|&i| songs[i].size).sum(), json!({"rows": rows})));
    }
    // the ones taking the most room first
    out.sort_by_key(|g| std::cmp::Reverse(g.0));
    json!({
        "total": total, "fingerprinted": songs.len(), "groups": out.len(), "extra": extra, "extra_bytes": extra_bytes,
        "extra_size": paths::human(extra_bytes), "lower": lower,
        "list": out.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
pub(crate) mod tests {

    #[test]
    fn browsing_folders_one_level_at_a_time() {
        let rel = "Shiv/Nine Inch Nails/The Fragile/01 Somewhat Damaged.flac";
        assert_eq!(folder_step(rel, &[]), Some("Shiv"));
        assert_eq!(folder_step(rel, &["Shiv"]), Some("Nine Inch Nails"));
        assert_eq!(folder_step(rel, &["Shiv", "Nine Inch Nails", "The Fragile"]), Some(""), "right in it");
        assert_eq!(folder_step(rel, &["Karine"]), None);
        assert_eq!(folder_step(rel, &["Shiv", "Nine Inch Nails", "The Fragile", "More"]), None);
        assert_eq!(folder_step("loose song.mp3", &[]), Some(""), "a song right in the music folder");
        assert_eq!(folder_step("Shared\\Robyn\\Honey.mp3", &["Shared"]), Some("Robyn"), "Windows paths");
    }

    use super::*;

    #[test]
    fn library_years_whole_genres_and_menus_with_only_what_each_choice_leaves() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path().join("app"));
        let root = tmp.path().join("Music");
        std::fs::create_dir_all(&root).unwrap();
        // (file, BPM, key, genre, year)
        let songs = [("A - One.mp3", 140.0, "8A", "Techno", 2019), ("B - Two.mp3", 145.0, "9A", "Hard Techno", 2021), ("C - Three.mp3", 150.0, "3B", "Techno; Acid", 2005), ("D - Four.mp3", 128.0, "8A", "House", 0)];
        for (n, ..) in songs {
            std::fs::write(root.join(n), n).unwrap();
        }
        let lib = crate::library::Library::new(&root.to_string_lossy());
        lib.scan(|_| {});
        let mut at = HashMap::new();
        lib.each(|t| {
            at.insert(t.rel.clone(), (t.path.clone(), t.size, t.mtime));
        });
        with_store(|s| {
            for (n, bpm, key, genre, year) in songs {
                let (p, size, mtime) = at[n].clone();
                let facts = Facts { bpm, camelot: key.into(), genre: genre.into(), year, ..Default::default() };
                s.map.insert(p, Entry { size, mtime, v: VERSION, fp: String::new(), facts: Some(facts), error: None, r: None });
            }
        });
        let q = |b: Value| library(&lib, &b);
        let titles = |r: &Value| -> Vec<String> { r["rows"].as_array().unwrap().iter().map(|x| x["title"].as_str().unwrap().to_string()).collect() };
        // a genre's whole name is that genre; a part of one, or a *, every genre with it in its name
        assert_eq!(titles(&q(json!({"genre": "techno"}))), ["One", "Three"]);
        assert_eq!(titles(&q(json!({"genre": "Techno*"}))), ["One", "Two", "Three"]);
        assert_eq!(titles(&q(json!({"genre": "tech"}))), ["One", "Two", "Three"]);
        assert_eq!(titles(&q(json!({"genre": "house, acid"}))), ["Three", "Four"], "any of them");
        // years: a song without one is left out by a year filter
        assert_eq!(titles(&q(json!({"year_min": 2010}))), ["One", "Two"]);
        assert_eq!(titles(&q(json!({"year_min": 2000, "year_max": 2019}))), ["One", "Three"]);
        // the menus: what each choice would leave, the other filters as they are
        let r = q(json!({"keys": ["8A"], "year_min": 2010}));
        assert_eq!(titles(&r), ["One"]);
        assert_eq!(r["menus"]["key"], json!({"8A": 1, "9A": 1}), "the keys of the songs from 2010 on");
        assert_eq!(r["menus"]["year"], json!({"2019": 1}), "the years of the 8A songs (Four has none)");
        assert_eq!(r["menus"]["genre"], json!([["Techno", 1]]));
        // browsing by genre counts under the filters too; the menus, inside the genre chosen
        let r = q(json!({"group": "genre", "in": "Techno", "year_min": 2000}));
        assert_eq!(titles(&r), ["One", "Three"]);
        let groups: HashMap<String, u64> = r["groups"].as_array().unwrap().iter().map(|g| (g[0].as_str().unwrap().to_string(), g[1].as_u64().unwrap())).collect();
        assert_eq!(groups, HashMap::from([("Techno".into(), 2), ("Hard Techno".into(), 1), ("Acid".into(), 1)]));
        assert_eq!(r["menus"]["key"], json!({"8A": 1, "3B": 1}));
        assert_eq!(r["menus"]["year"], json!({"2019": 1, "2005": 1}), "Two is Hard Techno, Four has no year");
        with_store(|s| s.map.retain(|p, _| !at.values().any(|a| a.0 == *p)));
    }

    /// a minute of noise as a 192 kbps MP3 with a title (None when ffmpeg isn't installed)
    pub(crate) fn noise_mp3(path: &std::path::Path, kbps: &str) -> Option<String> {
        let ff = crate::copy::ffmpeg_path().0?;
        let ok = std::process::Command::new(ff)
            .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "anoisesrc=d=60:c=pink:r=44100:seed=3:a=0.3"])
            .args(["-c:a", "libmp3lame", "-b:a", kbps, "-metadata", "title=Before", "-metadata", "genre=Techno"])
            .arg(path)
            .status()
            .ok()?
            .success();
        ok.then(|| path.to_string_lossy().into_owned())
    }

    /// another app's tag change (lofty's writer, not dubplate's): new title and genre, and a cover
    /// big enough to move the audio along in the file
    pub(crate) fn retag_elsewhere(path: &str) {
        use lofty::prelude::*;
        let mut f = lofty::read_from_path(path).unwrap();
        let tag = f.primary_tag_mut().unwrap();
        tag.set_title("After".into());
        tag.set_genre("Hard Techno".into());
        let png: Vec<u8> = [&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A][..], &vec![7u8; 300_000]].concat();
        tag.push_picture(lofty::picture::Picture::unchecked(png).pic_type(lofty::picture::PictureType::CoverFront).mime_type(lofty::picture::MimeType::Png).build());
        f.save_to_path(path, lofty::config::WriteOptions::default()).unwrap();
    }

    #[test]
    fn same_sound_is_told_apart() {
        let a = Sound { fp: "AAAA".into(), kbps: 320, secs: 300.0 };
        assert!(a.same_as(&a.clone()));
        assert!(a.same_as(&Sound { secs: 300.6, ..a.clone() }), "a header's length is about the decoded one");
        assert!(a.same_as(&Sound { kbps: 0, secs: 0.0, ..a.clone() }), "not known: not counted");
        assert!(!a.same_as(&Sound { fp: "AAAB".into(), ..a.clone() }));
        assert!(!a.same_as(&Sound { kbps: 256, ..a.clone() }), "re-encoded");
        assert!(!a.same_as(&Sound { secs: 290.0, ..a.clone() }), "its end cut");
        assert!(!Sound::default().same_as(&Sound::default()), "no fingerprint: can't tell");
    }

    /// real songs, unchanged since their analysis: the cheap look at their sound must find it the
    /// same (else a retag would analyse them again). DUBPLATE_SOUNDTEST=<a library-facts.json>,
    /// read only; up to 50 songs of each kind.
    #[test]
    #[ignore]
    fn sound_matches_real_songs() {
        let Ok(file) = std::env::var("DUBPLATE_SOUNDTEST") else { return };
        let map: HashMap<String, Entry> = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let mut paths: Vec<&String> = map.keys().collect();
        paths.sort();
        let mut by_ext: HashMap<String, [usize; 5]> = HashMap::new(); // same, fp, kbps, secs, tried
        for p in paths {
            let e = &map[p];
            let ext = paths::splitext(p).1.to_ascii_lowercase();
            let n = by_ext.entry(ext.clone()).or_default();
            if n[4] >= 50 || stamp(p) != Some((e.size, e.mtime)) {
                continue;
            }
            let Some(was) = e.sound() else { continue };
            n[4] += 1;
            let now = sound_of(p, crate::rekordbox::read_tags(p).bitrate).unwrap_or_default();
            if was.same_as(&now) {
                n[0] += 1;
            } else if was.fp != now.fp {
                n[1] += 1;
                eprintln!("fp differs: {p}");
            } else if was.kbps != now.kbps {
                n[2] += 1;
                eprintln!("kbps {} vs {}: {p}", was.kbps, now.kbps);
            } else {
                n[3] += 1;
                eprintln!("secs {} vs {}: {p}", was.secs, now.secs);
            }
        }
        for (ext, n) in &by_ext {
            eprintln!("{ext}: {} of {} same (fp {}, kbps {}, length {})", n[0], n[4], n[1], n[2], n[3]);
        }
    }

    #[test]
    fn retagged_files_keep_their_analysis() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path().join("app"));
        let Some(p) = noise_mp3(&tmp.path().join("Noise.mp3"), "192k") else {
            eprintln!("ffmpeg isn't installed: skipped");
            return;
        };
        let (size, mtime) = stamp(&p).unwrap();
        let a = analyse(&p, DEFAULT_RANGE).unwrap();
        assert!(!a.fp.is_empty() && a.facts.genre == "Techno");
        // the cheap look at the sound is the analysis's own
        let first = Sound { fp: b64(&a.fp), kbps: a.facts.kbps, secs: a.facts.secs };
        assert!(first.same_as(&sound_of(&p, a.facts.kbps).unwrap()), "{first:?} vs {:?}", sound_of(&p, a.facts.kbps));
        let bpm = a.facts.bpm;
        record(&p, size, mtime, Some(DEFAULT_RANGE), Ok(a));
        // analysed as it is: asked for again, it's analysed again
        assert!(!analyse_or_keep(&p, size, mtime, DEFAULT_RANGE).2);

        retag_elsewhere(&p);
        let (size2, mtime2) = stamp(&p).unwrap();
        assert!(size2 > size + 200_000);
        assert!(todo(&[(p.clone(), size2, mtime2)], &Default::default()).contains(&p), "changed: looked at again");
        let (r, range, kept) = analyse_or_keep(&p, size2, mtime2, DEFAULT_RANGE);
        assert!(kept, "only its tags changed");
        let f = r.unwrap().facts;
        assert_eq!((f.bpm, f.genre.as_str(), range), (bpm, "Hard Techno", None));
        record(&p, size2, mtime2, range, Ok(Analysed { facts: f, fp: unb64(&first.fp), v: VERSION }));
        assert!(todo(&[(p.clone(), size2, mtime2)], &Default::default()).is_empty());
        assert_eq!(lookup(&p, size2, mtime2).unwrap().unwrap().genre, "Hard Techno");

        // the same song encoded again (another bitrate): analysed again
        let other = noise_mp3(&tmp.path().join("Noise 128.mp3"), "128k").unwrap();
        std::fs::rename(&other, &p).unwrap();
        let (size3, mtime3) = stamp(&p).unwrap();
        assert!(!analyse_or_keep(&p, size3, mtime3, DEFAULT_RANGE).2, "its sound changed");
    }

    #[test]
    fn fingerprints_keep_and_compare() {
        let fp: Vec<u32> = (0..160u32).map(|i| i.wrapping_mul(2_654_435_761)).collect(); // 4 blocks
        assert_eq!(unb64(&b64(&fp)), fp);
        assert_eq!(unb64(&b64(&fp[..1])), fp[..1]);
        assert_eq!(distance(&fp, &fp), Some((0.0, 0.0)));
        // a few bits off, and one block shifted a little (an encoder's delay)
        let mut near: Vec<u32> = fp.iter().map(|v| v ^ 1).collect();
        near[..FP_BLOCK].rotate_right(1);
        assert!(same_audio(&fp, &near));
        // the same start, then something else: not the same song
        let mut mix = fp.clone();
        for v in &mut mix[FP_BLOCK..] {
            *v = v.rotate_left(13) ^ 0xA5A5_A5A5;
        }
        assert!(!same_audio(&fp, &mix));
        // something else entirely
        let other: Vec<u32> = (0..160u32).map(|i| i.wrapping_mul(97_531).rotate_left(7) ^ 0x5555_5555).collect();
        assert!(!same_audio(&fp, &other));
        assert_eq!(distance(&fp[..20], &fp[..20]), None, "too short to tell");
        assert_eq!(distance(&fp[..FP_BLOCK], &fp), Some((0.0, 0.0)), "a short song: the blocks both have");
    }

    #[test]
    fn other_recordings_by_name() {
        assert_eq!(recording_marks("I Choose (from the film + acoustic)"), ["acoustic"]);
        assert!(recording_marks("I Choose (from the film)").is_empty());
        assert_eq!(recording_marks("TOY (Instrumental)"), ["instrumental"]);
        assert!(recording_marks("Song (Remastered 2011)").is_empty());
        assert_eq!(recording_marks("KAGOSHIMA Instrumental"), ["instrumental"], "outside brackets too");
        assert_eq!(part_numbers("Route One 046"), [46]);
        assert_eq!(part_numbers("Kingdom of Heaven, Prt. 3 – The Antediluvian Universe"), [3]);
        assert_eq!(part_numbers("Part 2 [Live 1999]"), [2]);
        assert!(part_numbers("Song (2011 Remaster)").is_empty(), "a year in brackets is the same song");
    }

    #[test]
    fn the_same_song_heard_twice() {
        // a real song and a lower-quality copy of it give nearly the same fingerprint
        let dir = tempfile::tempdir().unwrap();
        let wav = |name: &str, seed: u32| {
            let p = dir.path().join(name);
            let rate = 22050u32;
            let mut data: Vec<u8> = Vec::new();
            let mut x = seed;
            for i in 0..rate * 50 {
                // a few changing tones and a little noise
                let t = i as f32 / rate as f32;
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let noise = ((x >> 16) as f32 / 65536.0 - 0.5) * 0.02;
                let f = 220.0 * (1.0 + (t / 3.0).floor() % 4.0);
                let v = ((t * f * std::f32::consts::TAU).sin() * 0.5 + (t * f * 1.5 * std::f32::consts::TAU).sin() * 0.2 + noise) * 30000.0;
                data.extend((v as i16).to_le_bytes());
            }
            let mut h = Vec::new();
            h.extend(b"RIFF");
            h.extend((36 + data.len() as u32).to_le_bytes());
            h.extend(b"WAVEfmt ");
            h.extend(16u32.to_le_bytes());
            h.extend(1u16.to_le_bytes());
            h.extend(1u16.to_le_bytes());
            h.extend(rate.to_le_bytes());
            h.extend((rate * 2).to_le_bytes());
            h.extend(2u16.to_le_bytes());
            h.extend(16u16.to_le_bytes());
            h.extend(b"data");
            h.extend((data.len() as u32).to_le_bytes());
            h.extend(data);
            std::fs::write(&p, h).unwrap();
            p.to_string_lossy().into_owned()
        };
        let a = analyse(&wav("a.wav", 1), DEFAULT_RANGE).unwrap();
        let b = analyse(&wav("b.wav", 99), DEFAULT_RANGE).unwrap(); // the same music, other noise
        assert_eq!(a.fp.len(), 2 * FP_BLOCK, "blocks at 8 s and 40 s of a 50 s song");
        assert!(same_audio(&a.fp, &b.fp), "{:?}", distance(&a.fp, &b.fp));
        assert!((a.facts.secs - 50.0).abs() < 0.1);
    }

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

    /// a library's genre counts: (genre tag, how many songs have it)
    #[test]
    fn a_sets_main_genres() {
        let set: Vec<_> = ["Psytrance;Goa Trance", "Goa Trance", "Goa Trance;Trance", "New Wave;Synth-pop", "Psytrance", "Goa Trance"].iter().map(|t| genre_parts(t)).collect();
        let has = |names: &[&str]| names.iter().map(|n| (crate::genres::key(n), n.to_string(), 1.0)).collect::<Vec<_>>();
        let keys = |v: Vec<(String, String, f32)>| v.into_iter().map(|h| h.1).collect::<Vec<_>>();
        // one song in six isn't enough; two are
        assert_eq!(keys(main_genres(has(&["New Wave", "Goa Trance", "Psytrance", "Trance"]), &set)), ["Goa Trance", "Psytrance"]);
        // none reaches it: all of them
        assert_eq!(keys(main_genres(has(&["New Wave", "Trance"]), &set)), ["New Wave", "Trance"]);
    }

    fn genre_library(songs: &[(&str, usize)]) -> GenreCounts {
        let mut c = GenreCounts::default();
        for (tag, n) in songs {
            for _ in 0..*n {
                c.add(&genre_parts(tag));
            }
        }
        c
    }

    /// the songs `pick` keeps, best first, and how many it left out for another genre / none
    fn picked(set: &[&str], lib: &GenreCounts, known: bool, songs: &[(f32, &str, &str)]) -> (Vec<String>, usize, usize) {
        let set: Vec<Vec<(String, String)>> = set.iter().map(|t| genre_parts(t)).collect();
        let found: Vec<Fit> = songs.iter().map(|(score, name, tag)| (*score, genre_parts(tag), json!(name))).collect();
        let (rows, other, untagged) = pick(found, &SetGenres::new(lib, &set), lib, known, 10);
        (rows.iter().map(|v| v.as_str().unwrap().to_string()).collect(), other, untagged)
    }

    #[test]
    fn genre_tags_hold_several_genres() {
        let keys = |t: &str| genre_parts(t).into_iter().map(|(k, _)| k).collect::<Vec<_>>();
        assert_eq!(keys("Electronic;Psy-Trance / Goa Trance, psytrance"), ["electronic", "psytrance", "goatrance"]);
        assert_eq!(genre_parts("Goa Trance")[0].1, "Goa Trance", "the name stays as written");
        assert_eq!(keys("Drum & Bass"), keys("drum and bass"));
        assert_eq!(keys("Electronic\0Psytrance|Trance"), ["electronic", "psytrance", "trance"]);
        assert!(keys(" ; / ").is_empty() && keys("").is_empty());
    }

    // about how the genres of a big mixed library are spread (measured on a real one)
    const MIXED: &[(&str, usize)] = &[
        ("Electronic", 2500),
        ("Pop", 950),
        ("Rock", 300),
        ("Electronic;Rock", 140),
        ("Darkwave", 320),
        ("Electronic;Psytrance", 30),
        ("Psytrance", 17),
        ("Goa Trance", 7),
        ("Trance", 40),
        ("Progressive Trance", 8),
        ("Industrial", 430),
        ("Filler", 5258),
    ];

    #[test]
    fn broad_genres_say_nothing_rare_ones_a_lot() {
        let lib = genre_library(MIXED);
        assert_eq!(lib.songs, 10_000);
        assert_eq!(lib.weight("electronic", BROAD), 0.0, "on a quarter of the library");
        assert!(lib.weight("rock", BROAD) < 0.3, "on 4.4% of it: next to nothing");
        assert!(lib.weight("psytrance", BROAD) > 2.0);
        assert!(lib.weight("goatrance", BROAD) > lib.weight("psytrance", BROAD), "rarer says more");
        assert!(lib.weight("never-seen", BROAD) > lib.weight("goatrance", BROAD));
        assert_eq!(GenreCounts::default().weight("psytrance", BROAD), 0.0, "an empty library knows nothing");
    }

    #[test]
    fn a_psytrance_set_gets_no_electronic_rock_songs() {
        let lib = genre_library(MIXED);
        // tagged the way real files are: broad and specific genres mixed, some only "Electronic"
        let mut set = vec!["Electronic;Psytrance"; 6];
        set.extend(["Electronic;Breakbeat;Goa Trance;Trance;Ambient", "Goa Trance", "Goa Trance", "Progressive Trance", "Progressive Trance"]);
        set.extend(["Electronic"; 8]);
        set.extend(["Trance", "Trance", "Rock", "Industrial Metal", "Modern Classical"]);
        let g = SetGenres::new(&lib, &set.iter().map(|t| genre_parts(t)).collect::<Vec<_>>());
        let names: Vec<&str> = g.has.iter().map(|h| h.1.as_str()).collect();
        assert_eq!(names[0], "Psytrance", "the most telling first: {names:?}");
        assert!(names.contains(&"Goa Trance") && names.contains(&"Trance"), "{names:?}");
        assert!(!names.contains(&"Electronic") && !names.contains(&"Rock"), "broad: {names:?}");
        assert!(!names.contains(&"Modern Classical"), "on one song of 24: a stray tag, {names:?}");

        let (rows, other, untagged) = picked(
            &set,
            &lib,
            true,
            &[
                (0.0, "Clan of Xymox", "Electronic;Rock"), // the best by BPM and key, but not psytrance
                (0.0, "Darkwave band", "Darkwave"),
                (0.0, "Only electronic", "Electronic"),
                (0.0, "No genre", ""),
                (0.5, "Psy", "Psytrance"),
                (0.5, "Goa and psy", "Goa Trance;Psytrance"),
                (0.5, "Psy and darkwave", "Psytrance;Darkwave"),
                (2.5, "Goa, far off by BPM", "Goa Trance"),
            ],
        );
        assert_eq!((other, untagged), (3, 1));
        assert_eq!(rows.len(), 4, "{rows:?}");
        assert_eq!(rows[3], "Goa, far off by BPM", "BPM, key and loudness still count");
        let at = |n: &str| rows.iter().position(|r| r == n).unwrap();
        assert!(at("Goa and psy") < at("Psy"), "more of the set's genres is closer");
        assert!(at("Psy") < at("Psy and darkwave"), "a genre the set doesn't have is further");
    }

    #[test]
    fn sets_with_only_broad_genres_or_none() {
        // one genre per song, each on a big part of the library: they still tell songs apart
        let lib = genre_library(&[("Techno", 400), ("House", 300), ("Trance", 300)]);
        let (rows, other, untagged) = picked(&["House", "House"], &lib, true, &[(0.0, "techno", "Techno"), (0.4, "house", "House")]);
        assert_eq!((rows, other, untagged), (vec!["house".to_string()], 1, 0));
        // a set without genres: BPM, key and loudness alone, as before
        let mixed = genre_library(MIXED);
        let (rows, other, untagged) = picked(&["", ""], &mixed, true, &[(0.3, "b", "Psytrance"), (0.1, "a", "Electronic;Rock"), (0.2, "c", "")]);
        assert_eq!((rows, other, untagged), (vec!["a".to_string(), "c".into(), "b".into()], 0, 0));
        // fewer than half the set's songs have a genre: too little to go by
        let (rows, other, untagged) = picked(&["Psytrance", "", ""], &mixed, true, &[(0.2, "psy", "Psytrance"), (0.1, "xymox", "Electronic;Rock")]);
        assert_eq!((rows, other, untagged), (vec!["xymox".to_string(), "psy".into()], 0, 0));
    }

    #[test]
    fn browsing_by_genre_puts_spellings_together() {
        let mut g: HashMap<String, (usize, HashMap<String, usize>)> = HashMap::new();
        for tag in ["Psy-Trance", "Psytrance", "Psytrance;Goa", "Psychedelic Trance", "Goa Trance"] {
            for (k, name) in genre_parts(tag) {
                let e = g.entry(k).or_default();
                e.0 += 1;
                *e.1.entry(name).or_default() += 1;
            }
        }
        let mut named = genre_groups_named(g);
        named.sort();
        assert_eq!(named, [(2, "Goa".to_string()), (4, "Psytrance".to_string())]);
    }

    #[test]
    fn genres_found_online_fill_in_vague_ones() {
        let lib = genre_library(MIXED);
        let online = |g: &[&str]| crate::genres::Online {
            genres: g.iter().map(|s| s.to_string()).collect(),
            from: vec!["MusicBrainz"],
            level: "album",
            keyed: g.iter().map(|s| crate::genres::Genre::new(s)).collect(),
        };
        let keys = |p: Vec<(String, String)>| p.into_iter().map(|(k, _)| k).collect::<Vec<_>>();
        // "Psychedelic" alone could be rock; the album's genres online say it's psytrance
        assert_eq!(keys(with_online(genre_parts("Electronic;Psychedelic"), Some(&online(&["psychedelic trance", "electronic", "goa"])))), ["electronic", "psychedelic", "psytrance", "goatrance"]);
        assert_eq!(keys(with_online(genre_parts("Rock"), None)), ["rock"]);
        let set: Vec<Vec<(String, String)>> = vec![genre_parts("Psytrance"); 3];
        let found: Vec<Fit> = vec![
            (0.0, with_online(genre_parts("Psychedelic"), Some(&online(&["psytrance"]))), json!("checked")),
            (0.0, genre_parts("Psychedelic"), json!("not checked")),
            (0.1, with_online(genre_parts(""), Some(&online(&["Psy-Trance"]))), json!("no tag, found online")),
        ];
        let (rows, other, untagged) = pick(found, &SetGenres::new(&lib, &set), &lib, true, 10);
        // (the vague "Psychedelic" it keeps puts the checked one a little further off)
        assert_eq!(rows, [json!("no tag, found online"), json!("checked")]);
        assert_eq!((other, untagged), (1, 0));
    }

    #[test]
    fn songs_without_a_genre_in_a_library_mostly_without() {
        let lib = genre_library(MIXED);
        let songs = [(0.0, "none", ""), (0.5, "psy", "Psytrance"), (0.0, "xymox", "Electronic;Rock")];
        // most of the library has genres: a song without one is left out
        assert_eq!(picked(&["Psytrance"; 2], &lib, true, &songs), (vec!["psy".to_string()], 1, 1));
        // most of it hasn't (not read yet, or never tagged): kept, after the set's genres
        assert_eq!(picked(&["Psytrance"; 2], &lib, false, &songs), (vec!["psy".to_string(), "none".into()], 1, 0));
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

    /// D: a new BPM range analyses again only the songs it may hear at another tempo, once
    #[test]
    fn a_new_range_redoes_only_what_it_may_change() {
        let e = |bpm: f32, r: Option<(u16, u16)>| Entry { size: 1, mtime: 1, v: VERSION, fp: String::new(), facts: Some(Facts { bpm, ..Default::default() }), error: None, r };
        let fast = (100, 200);
        // heard in 70-180: 94 is outside 100-200, 140 and 110 are the only octave in it, 85 is
        // outside 90-180 and 175 the only octave there (87.5 isn't in it either)
        assert!(again_in(&e(94.0, None), fast));
        assert!(!again_in(&e(140.0, None), fast) && !again_in(&e(110.0, None), fast));
        assert!(again_in(&e(85.0, None), (90, 180)) && !again_in(&e(175.0, None), (90, 180)));
        // heard in the range chosen: never again
        assert!(!again_in(&e(188.0, Some(fast)), fast) && !again_in(&e(94.0, None), DEFAULT_RANGE));
        // back to the default: 188 is outside it, 150's half is inside, 130 stays
        assert!(again_in(&e(188.0, Some(fast)), DEFAULT_RANGE) && again_in(&e(150.0, Some(fast)), DEFAULT_RANGE));
        assert!(!again_in(&e(130.0, Some(fast)), DEFAULT_RANGE));
        // couldn't be analysed: nothing to redo
        assert!(!again_in(&Entry { facts: None, error: Some("x".into()), ..e(0.0, None) }, fast));
        // only ranges dubplate offers are taken from the settings
        let set = |v: Value| range_in(v.as_object().unwrap());
        assert_eq!((set(json!({"analysis_range": [100, 200]})), set(json!({"analysis_range": [10, 20]})), set(json!({}))), (fast, DEFAULT_RANGE, DEFAULT_RANGE));
        assert_eq!(options_for(fast).tempo.max_bpm, 200.0);
        assert_eq!(options_for(DEFAULT_RANGE).tempo.min_bpm, rbl_analysis::AnalysisPreset::Rekordbox.options().tempo.min_bpm);
    }

    /// what each BPM range hears in real songs. DUBPLATE_BPMTEST: a JSON list of [BPM heard in
    /// 70-180, the right BPM, …, path]. Run in release (the analysis is slow unoptimised):
    /// DUBPLATE_BPMTEST=list.json cargo test --release -- --ignored ranges_on_real_songs --nocapture
    #[test]
    #[ignore = "needs real songs: set DUBPLATE_BPMTEST"]
    fn ranges_on_real_songs() {
        let Ok(list) = std::env::var("DUBPLATE_BPMTEST") else { return };
        let songs: Vec<Value> = serde_json::from_slice(&std::fs::read(list).unwrap()).unwrap();
        let mut right = [0usize; RANGES.len()];
        for song in &songs {
            let (Some(right_bpm), Some(path)) = (song[1].as_f64(), song.as_array().and_then(|a| a.last()).and_then(Value::as_str)) else { continue };
            let mut stream = rbl_audio::MonoStream::open(std::path::Path::new(path)).unwrap();
            let rate = stream.sample_rate();
            let mut head = Vec::new();
            while let Some((chunk, _)) = stream.next_frames() {
                head.extend_from_slice(chunk);
            }
            let heard: Vec<f64> = RANGES.iter().map(|r| rbl_analysis::analyse_with(&head, rate, options_for(*r)).tempo.bpm).collect();
            for (i, b) in heard.iter().enumerate() {
                right[i] += usize::from((b - right_bpm).abs() < 1.5);
            }
            let shown: Vec<String> = heard.iter().map(|b| format!("{b:6.1}")).collect();
            println!("{right_bpm:6.1} | {} | {}", shown.join(" "), crate::paths::basename(path));
        }
        println!("right of {}: {:?} in {:?}", songs.len(), right, RANGES);
    }
}
