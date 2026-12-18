//! Your BPM for a song the analysis heard wrong: twice or half its tempo (a 190 BPM song heard at
//! 95) or one you type, in the Library's song panel. Kept in dubplate's data folder
//! (bpm-fixes.json, {song path: BPM}), never in the file. The Library, songs that fit and sets go
//! by it, and rekordbox sticks (and Engine DJ sticks, made from them) get a beat grid at that
//! tempo from the analysis's first downbeat. Where a DJ app has a beat grid for the song, sticks
//! get the DJ app's, as they always have. A copy dubplate made for a set has its original's.

use crate::paths;
use std::collections::HashMap;

/// your BPMs, by the song's path as `paths::normcase` spells it
pub type Fixes = HashMap<String, f32>;

/// the BPMs that can be given: what the decks' grids hold
pub const LOWEST: f64 = 40.0;
pub const HIGHEST: f64 = 300.0;

fn file() -> String {
    paths::data_file("bpm-fixes.json")
}

fn read() -> Result<Fixes, String> {
    match std::fs::read(paths::longp(&file())) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{} isn't readable ({e})", file())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
        Err(e) => Err(format!("Couldn't read {} ({e})", file())),
    }
}

/// every BPM you gave; none when the file can't be read
pub fn load() -> Fixes {
    read().unwrap_or_default()
}

/// a song's BPM from you: its own, else (a copy dubplate made for a set) the nearest of its
/// sources'
pub fn of(fixes: &Fixes, copies: &HashMap<String, String>, path: &str) -> Option<f32> {
    if fixes.is_empty() {
        return None;
    }
    fixes.get(&paths::normcase(path)).or_else(|| crate::copy::Ledger::sources(copies, path).iter().find_map(|src| fixes.get(&paths::normcase(src)))).copied()
}

/// the same, reading what it needs (for one song)
pub fn of_song(path: &str) -> Option<f32> {
    let fixes = load();
    if fixes.is_empty() {
        return None;
    }
    of(&fixes, &crate::copy::Ledger::copies(), path)
}

/// a BPM as kept: two decimals, as a deck's grid holds it
pub fn clean(bpm: f64) -> Result<f32, String> {
    if !bpm.is_finite() || !(LOWEST..=HIGHEST).contains(&bpm) {
        return Err(format!("Give a BPM between {LOWEST} and {HIGHEST}."));
    }
    Ok(((bpm * 100.0).round() / 100.0) as f32)
}

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// keep (or, None, forget) your BPM for a song -> the BPM as kept
pub fn set(path: &str, bpm: Option<f64>) -> Result<Option<f32>, String> {
    let bpm = bpm.map(clean).transpose()?;
    let _g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut all = read()?;
    let k = paths::normcase(path);
    let changed = match bpm {
        None => all.remove(&k).is_some(),
        Some(b) => all.insert(k, b) != Some(b),
    };
    if changed {
        let j = serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?;
        let _ = std::fs::create_dir_all(paths::longp(&paths::data_dir()));
        paths::write_atomic(&file(), &j).map_err(|e| format!("Couldn't save the BPM ({e})."))?;
    }
    Ok(bpm)
}

/// the beats a stick gets for a song at your BPM: one tempo, from the analysis's first downbeat
/// (its first beat if it has no downbeat), numbered from there
pub fn beats(bpm: f32, analysed: &[rbl_anlz::Beat], duration_ms: f64) -> Vec<rbl_anlz::Beat> {
    let anchor = analysed.iter().find(|b| b.beat_number == 1).or(analysed.first()).map_or(0.0, |b| f64::from(b.time_ms));
    crate::traktor::beats(f64::from(bpm), anchor, duration_ms)
}

/// the first downbeat of a song's grid on the stick (from its DAT analysis file), in ms
pub fn first_downbeat(dat: &[u8]) -> Option<u32> {
    let beats = rbl_anlz::parse(dat).ok()?.beat_grid()?;
    beats.iter().find(|b| b.beat_number == 1).map(|b| b.time_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beat(n: u16, ms: u32) -> rbl_anlz::Beat {
        rbl_anlz::Beat { beat_number: n, tempo_x100: 9500, time_ms: ms }
    }

    #[test]
    fn a_fixed_bpm_keeps_the_first_downbeat() {
        // heard at 95 (a beat every 632 ms), the first downbeat the third beat, at 1364 ms
        let heard: Vec<_> = (0..40u32).map(|i| beat((i as u16 + 2) % 4 + 1, 100 + i * 632)).collect();
        assert_eq!(heard.iter().find(|b| b.beat_number == 1).map(|b| b.time_ms), Some(1364));
        let twice = beats(190.0, &heard, 30_000.0);
        // beat 1 on the downbeat, a beat every 315.8 ms, the ones before it kept
        let one = twice.iter().position(|b| b.time_ms == 1364).unwrap();
        assert_eq!((twice[one].beat_number, twice[one].tempo_x100, one), (1, 19000, 4));
        assert_eq!(twice[0].time_ms, 101);
        assert!(twice.iter().enumerate().all(|(i, b)| b.beat_number == (i as u16 + 4 - one as u16 % 4) % 4 + 1));
        assert!((f64::from(twice[10].time_ms) - f64::from(twice[9].time_ms) - 315.8).abs() < 1.0);
        let half = beats(47.5, &heard, 30_000.0);
        assert!((f64::from(half[1].time_ms) - f64::from(half[0].time_ms) - 1263.2).abs() < 1.0);
        assert!(half.iter().any(|b| b.time_ms == 1364 && b.beat_number == 1));
        // no beats heard: from the start
        assert_eq!(beats(120.0, &[], 2000.0)[0].time_ms, 0);
    }

    #[test]
    fn bpms_are_checked() {
        assert_eq!(clean(190.004), Ok(190.0));
        assert_eq!(clean(174.456), Ok(174.46));
        assert!(clean(20.0).is_err() && clean(f64::NAN).is_err() && clean(301.0).is_err());
    }
}
