//! Rekordbox USB sticks: playlists in the deck's library browser, with beat grids, BPM, key and
//! waveforms - no rekordbox needed. Built on rbxport's engine (https://github.com/chrisle/rbxport,
//! GPL-2.0-or-later): rbl-analysis analyses each song, rbl-anlz writes the deck's analysis files,
//! rbl-export writes export.pdb / exportLibrary.db and converts audio older decks can't play.
//! `analyse_file` is adapted from rbxport's `src-tauri/src/analysis.rs` (v1.10.0).

use crate::paths::{self, join};
use rbl_export::{CompatibilityFormat, ExportOptions, SourcePlaylist, SourceTrack};
use serde::Serialize;
use std::path::Path;

/// bump when the analysis or how it's stored changes: old cached analysis is then redone
const CACHE_VERSION: &str = "rbl-1.10.0-a1";
/// analyse at most this much of a song (as rbxport does); longer files get the rest of their
/// waveform drawn but the tempo/key from the first half hour
pub(crate) const DECODE_CAP_SECS: f64 = 1800.0;

/// a song to put on the stick: the file, plus what dubplate already knows (used when the
/// file has no tags)
#[derive(Clone, Debug)]
pub struct Song {
    pub path: String,
    pub artist: String,
    pub title: String,
    pub album: String,
}

#[derive(Default, Clone)]
pub(crate) struct Tags {
    pub(crate) title: String,
    pub(crate) artist: String,
    pub(crate) album: String,
    /// the first genre field (what sticks get, one genre a song)
    pub(crate) genre: String,
    /// every genre field, joined with ";" (some files keep each genre in a field of its own:
    /// GENRE=Electronic, GENRE=Psytrance)
    pub(crate) genres: String,
    pub(crate) label: String,
    key: String,
    comment: String,
    pub(crate) year: u16,
    track: u32,
    pub(crate) bitrate: u32,
    sample_rate: u32,
    bit_depth: u16,
}

impl Tags {
    /// for a decoded copy: its details (rate, depth, bitrate are the copy's, which is what goes
    /// on the stick) and any tag the original's couldn't be read for
    fn fill_from(&mut self, copy: Tags) {
        let take = |mine: &mut String, theirs: String| {
            if mine.is_empty() {
                *mine = theirs;
            }
        };
        take(&mut self.title, copy.title);
        take(&mut self.artist, copy.artist);
        take(&mut self.album, copy.album);
        take(&mut self.genre, copy.genre);
        take(&mut self.label, copy.label);
        take(&mut self.key, copy.key);
        take(&mut self.comment, copy.comment);
        if self.year == 0 {
            self.year = copy.year;
        }
        if self.track == 0 {
            self.track = copy.track;
        }
        self.bitrate = copy.bitrate;
        self.sample_rate = copy.sample_rate;
        self.bit_depth = copy.bit_depth;
    }
}

/// the analyser read the file but has no decoder for what's in it (Opus in an .ogg, an unusual
/// AIFF-C or WAV codec, an AAC feature it lacks): ffmpeg's job. A damaged file (a missing header
/// or chunk, a truncated download) isn't one of these.
fn codec_gap(err: &str) -> bool {
    // the analyser says "unsupported feature" both for codecs it lacks and for some damage; these
    // are the damage
    const DAMAGED: [&str; 9] = [
        "missing riff stream marker",
        "missing data chunk",
        "missing sound chunk",
        "missing ftyp atom",
        "missing moov atom",
        "missing flac stream marker",
        "riff form is not",
        "no suitable format reader",
        "malformed",
    ];
    let unsupported = err.contains("unsupported feature") || err.contains("no audio track");
    unsupported && !DAMAGED.iter().any(|d| err.contains(d))
}

/// file types the analyser decodes itself (the rest go through ffmpeg)
fn analyser_reads(path: &str) -> bool {
    let ext = Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "mp3" | "m4a" | "mp4" | "aac" | "alac" | "flac" | "wav" | "aif" | "aiff" | "aifc" | "ogg" | "oga")
}

/// WAV, AIFF, FLAC and ALAC: decks play those at 44.1 kHz and above only (MP3 and AAC go lower)
fn lossless_file(path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "wav" | "aif" | "aiff" | "flac" => true,
        "m4a" | "mp4" => is_alac(path),
        _ => false,
    }
}

/// is this .m4a Apple Lossless (not AAC)?
fn is_alac(path: &Path) -> bool {
    use lofty::prelude::*;
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    lofty::mp4::Mp4File::read_from(&mut f, lofty::config::ParseOptions::new())
        .is_ok_and(|m| m.properties().codec() == Some(lofty::mp4::Mp4Codec::ALAC))
}

/// file types a deck plays at all (CDJ-2000NXS2 / CDJ-3000 and newer, for "leave them as they are")
fn deck_plays(path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    matches!(ext.as_str(), "mp3" | "m4a" | "mp4" | "aac" | "wav" | "aif" | "aiff" | "flac")
}

pub(crate) fn read_tags(path: &str) -> Tags {
    use lofty::prelude::*;
    let Ok(f) = lofty::read_from_path(path) else { return Tags::default() };
    let p = f.properties();
    let mut t = Tags {
        bitrate: p.audio_bitrate().unwrap_or(0),
        sample_rate: p.sample_rate().unwrap_or(0),
        bit_depth: u16::from(p.bit_depth().unwrap_or(0)),
        ..Default::default()
    };
    if let Some(tag) = f.primary_tag().or_else(|| f.first_tag()) {
        let s = |v: Option<std::borrow::Cow<'_, str>>| v.map(|x| x.trim().to_string()).unwrap_or_default();
        t.title = s(tag.title());
        t.artist = s(tag.artist());
        t.album = s(tag.album());
        t.genre = s(tag.genre());
        let mut genres: Vec<&str> = Vec::new();
        for g in tag.get_strings(ItemKey::Genre).map(str::trim) {
            if !g.is_empty() && !genres.contains(&g) {
                genres.push(g);
            }
        }
        t.genres = genres.join(";");
        t.comment = s(tag.comment());
        t.label = tag.get_string(ItemKey::Label).or_else(|| tag.get_string(ItemKey::Publisher)).unwrap_or("").trim().to_string();
        t.key = tag.get_string(ItemKey::InitialKey).unwrap_or("").trim().to_string();
        t.track = tag.track().unwrap_or(0);
        t.year = tag.date().map(|d| d.year).unwrap_or(0);
    }
    t
}

/// decode the file and analyse it the way rekordbox's Normal analysis does (one tempo fitted to
/// the whole song): beat grid, BPM, key, and every waveform the decks draw
/// (its BPM heard in `range`, crate::analysis::range)
fn analyse_file(path: &Path, range: (u16, u16)) -> Result<Analysed, String> {
    let stream = rbl_audio::MonoStream::open(path).map_err(|e| format!("can't read the audio ({e})"))?;
    analyse_stream(stream, std::fs::metadata(path).map_or(0, |m| m.len()), range)
}

/// the beat grid, waveforms and length in seconds of a song
type Analysed = (rbl_analysis::Analysis, rbl_anlz::RekordboxWaves, f64);

/// a long file takes a lot of memory to analyse, cap or not (an 84-minute FLAC: 1.4 GB, measured
/// 2026-12-22, against about 90 MB for a 5-minute song), so only one is analysed at a time,
/// however many workers there are: a folder of long mixes can't fill the computer's memory.
/// Long = past about 23 minutes at 44.1 kHz (less at higher rates), or, where the file doesn't
/// say, over 200 MB.
const LONG_FRAMES: u64 = 60_000_000;
static ONE_LONG: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn one_long_at_a_time(stream: &rbl_audio::MonoStream, bytes: u64) -> Option<std::sync::MutexGuard<'static, ()>> {
    long_file(stream.expected_frames(), bytes).then(|| ONE_LONG.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
}

fn long_file(frames: Option<u64>, bytes: u64) -> bool {
    frames.map_or(bytes > 200 << 20, |f| f > LONG_FRAMES)
}

/// `analyse_file` on a file already open (`bytes` long)
fn analyse_stream(mut stream: rbl_audio::MonoStream, bytes: u64, range: (u16, u16)) -> Result<Analysed, String> {
    let _one = one_long_at_a_time(&stream, bytes);
    let options = crate::analysis::options_for(range);
    let rate = stream.sample_rate();
    let mut creator = rbl_analysis::wave_creator::WaveCreator::new(rate);
    // (an estimate is only trusted up to what the file's size allows: a broken header can claim
    // hours)
    let plausible = bytes.saturating_mul(16);
    if let Some(frames) = stream.expected_frames() {
        creator.reserve(frames.min(plausible));
    }
    let cap = (DECODE_CAP_SECS * f64::from(rate)) as usize;
    // sized up front when the length is known, so a long file doesn't double the buffer past the cap
    let plausible = usize::try_from(plausible).unwrap_or(usize::MAX);
    let start = stream.expected_frames().map_or(1 << 22, |f| usize::try_from(f).unwrap_or(cap)).min(plausible).min(cap);
    let mut head: Vec<f32> = Vec::with_capacity(start);
    let mut builder: Option<rbl_analysis::waveform::Builder> = None; // only for songs past the cap
    let mut past_head = false;
    while let Some((chunk, frames)) = stream.next_frames() {
        creator.push(frames);
        if past_head {
            if let Some(b) = builder.as_mut() {
                b.push(chunk);
            }
            continue;
        }
        if head.len() + chunk.len() > cap {
            // past the analysed part: the rest only feeds the waveform
            let mut b = rbl_analysis::waveform::Builder::new(rate);
            b.push(&head);
            b.push(chunk);
            head.reserve_exact(cap - head.len());
            head.extend_from_slice(&chunk[..cap - head.len()]);
            builder = Some(b);
            past_head = true;
        } else {
            if head.capacity() < head.len() + chunk.len() {
                // grow at most to the cap, never past it by doubling
                let want = (head.len().max(chunk.len())).min(cap - head.len()).max(chunk.len());
                head.reserve_exact(want);
            }
            head.extend_from_slice(chunk);
        }
    }
    if head.is_empty() {
        return Err("the file has no audio in it".into());
    }
    let mut analysis = rbl_analysis::analyse_with(&head, rate, options);
    let w = creator.finish();
    let waves = rbl_anlz::RekordboxWaves {
        pwav: w.pwav,
        pwv2: w.pwv2,
        pwvc: w.pwvc,
        pwv3: w.pwv3,
        pwv4: w.pwv4,
        pwv5: w.pwv5,
        pwv6: w.pwv6,
        pwv7: w.pwv7,
    };
    let mut duration = head.len() as f64 / f64::from(rate.max(1));
    if let Some(b) = builder {
        duration = b.samples() as f64 / f64::from(rate.max(1));
        analysis.peak = analysis.peak.max(b.peak());
        analysis.tempo.extend_to(duration);
        analysis.waveform = b.finish();
    }
    Ok((analysis, waves, duration))
}

/// the name of the analysis of this exact file (path, size, date) (see `cache_base`); `made` what else it was made
/// with, if anything (`made_with`: another grid is another analysis), and `converted` rbxport's
/// name for the conversion the stick gets, if any (that analysis is of the converted file)
fn cache_key(path: &str, made: &str, converted: &str) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    let mtime = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    let grid = made;
    let converted = if converted.is_empty() { String::new() } else { format!("\nconverted {converted}") };
    Some(sha1_smol::Sha1::from(format!("{CACHE_VERSION}\n{path}\n{}\n{mtime}{grid}{converted}", m.len())).digest().to_string())
}

/// where an analysis is kept (its files are this and an extension), from its name
fn cache_base(h: &str) -> String {
    join(&join(&paths::app_dir(), "analysis"), &h[..2]).to_string() + &format!("{}{}", paths::SEP, &h[2..])
}

/// which of the song's saved analyses (made with `made`, `converted`, see `cache_key`) is its
/// latest, whatever the file's size and date, and the sound it's of: for one whose file changed
/// since but not its sound (crate::analysis::Sound)
#[derive(serde::Deserialize, Serialize)]
struct Latest {
    /// the analysis's name (`cache_key`)
    at: String,
    sound: crate::analysis::Sound,
}

fn latest_file(path: &str, made: &str, converted: &str) -> String {
    let h = sha1_smol::Sha1::from(format!("{CACHE_VERSION}\nlatest\n{path}{made}\nconverted {converted}")).digest().to_string();
    cache_base(&h) + ".latest"
}

/// note `key` as the song's latest analysis (see `Latest`), of the file as it is now
fn note_latest(path: &str, made: &str, converted: &str, key: &str, kbps: u32) {
    if let Some(sound) = crate::analysis::sound_now(path, kbps) {
        write_latest(path, made, converted, key, sound);
    }
}

fn write_latest(path: &str, made: &str, converted: &str, key: &str, sound: crate::analysis::Sound) {
    if let Ok(j) = serde_json::to_vec(&Latest { at: key.to_string(), sound }) {
        let _ = paths::write_atomic(&latest_file(path, made, converted), &j);
    }
}

/// the song's analysis from before its file changed (new tags or date: Lidarr, Picard, dubplate's
/// own tag editor) if it still sounds the same, with the file's tags and size as they are now,
/// kept as `key` (the old one is cleared away: the new one has all of it)
fn same_sound_before(song: &Song, made: &str, converted: &str, key: &str, tags: &Tags) -> Option<(SourceTrack, f64)> {
    let latest: Latest = serde_json::from_slice(&std::fs::read(latest_file(&song.path, made, converted)).ok()?).ok()?;
    if latest.at.len() != 40 || !latest.at.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (mut t, shift) = load_cached(&cache_base(&latest.at))?;
    // (one of ffmpeg's copies is of the file as it was, its tags too: made again)
    if t.source_path != Path::new(&song.path) {
        return None;
    }
    let now = crate::analysis::sound_now(&song.path, tags.bitrate).filter(|now| now.same_as(&latest.sound))?;
    with_tags(&mut t, song, tags.clone());
    save_cached(&cache_base(key), &t, shift);
    write_latest(&song.path, made, converted, key, now);
    if latest.at != key {
        let old = cache_base(&latest.at);
        for ext in ["json", "DAT", "EXT", "2EX", "shift"] {
            let _ = std::fs::remove_file(format!("{old}.{ext}"));
        }
    }
    Some((t, shift))
}

/// a stick track's details from the song's tags (where they say nothing, the library's), and
/// its file's size
fn with_tags(t: &mut SourceTrack, song: &Song, tags: Tags) {
    let pick = |tag: &str, fallback: &str| if tag.is_empty() { fallback.to_string() } else { tag.to_string() };
    t.title = pick(&tags.title, &song.title);
    t.artist = pick(&tags.artist, &song.artist);
    t.album = pick(&tags.album, &song.album);
    t.genre = tags.genre;
    t.label = tags.label;
    t.comment = tags.comment;
    t.bitrate = tags.bitrate;
    t.sample_rate = tags.sample_rate;
    t.file_size = std::fs::metadata(&t.source_path).map(|m| m.len()).unwrap_or(0);
    t.year = tags.year;
    t.metadata.track_number = tags.track;
    t.metadata.bit_depth = tags.bit_depth;
}

/// a saved analysis, and how far the song's times move on the stick (see `analyse_for_stick`)
fn load_cached(base: &str) -> Option<(SourceTrack, f64)> {
    let mut t: SourceTrack = serde_json::from_slice(&std::fs::read(format!("{base}.json")).ok()?).ok()?;
    if !t.source_path.is_file() {
        return None; // a decoded copy (see `decoded_copy`) that has been cleared away
    }
    for ext in ["DAT", "EXT", "2EX"] {
        if let Ok(b) = std::fs::read(format!("{base}.{ext}")) {
            t.analysis.push((ext.to_string(), b));
        }
    }
    let shift = std::fs::read_to_string(format!("{base}.shift")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0.0);
    (t.analysis.len() == 3).then_some((t, shift))
}

fn save_cached(base: &str, t: &SourceTrack, shift: f64) {
    let mut meta = t.clone();
    meta.analysis.clear(); // the analysis files are stored as they are, next to it
    for (ext, bytes) in &t.analysis {
        let _ = paths::write_atomic(&format!("{base}.{ext}"), bytes);
    }
    if shift != 0.0 {
        let _ = paths::write_atomic(&format!("{base}.shift"), shift.to_string().as_bytes());
    }
    if let Ok(j) = serde_json::to_vec(&meta) {
        let _ = paths::write_atomic(&format!("{base}.json"), &j);
    }
}

// ---- decoded copies: FLAC copies, made with ffmpeg, of songs the analyser can't decode.
// decoded/<song>/<version>/<name>.flac, one version per state of the song's file (its size and
// date). A changed song's new copy replaces the old one. Copies of songs since deleted or renamed
// stay until the user deletes the `decoded` folder, which is always safe (they're made again).

fn decoded_base() -> std::path::PathBuf {
    Path::new(&paths::app_dir()).join("decoded")
}

/// a song file's version as it is now (its size and date)
fn version_of(src: &str) -> std::io::Result<String> {
    let m = std::fs::metadata(src)?;
    let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    Ok(sha1_smol::Sha1::from(format!("{}\n{mtime}", m.len())).digest().to_string()[..12].to_string())
}

fn age_secs(p: &Path) -> u64 {
    std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).map_or(0, |d| d.as_secs())
}

/// take back a copy that turned out unusable (its audio can't be read)
fn discard_decoded(copy: &Path) {
    let _ = std::fs::remove_file(copy);
    if let Some(dir) = copy.parent() {
        let _ = std::fs::remove_dir(dir); // only if nothing else is in it
    }
}

/// A FLAC copy of a song the analyser can't decode (Opus, WMA, …), made once with ffmpeg and
/// kept with dubplate's saved analysis. It carries the song's own file name, so the stick shows
/// that name; the library's file is only read.
fn decoded_copy(src: &str) -> Result<String, String> {
    let version = version_of(src).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { "the file has gone".to_string() } else { e.to_string() })?;
    let ff = crate::copy::ffmpeg_path().0.ok_or(
        "dubplate can't decode this file itself; with ffmpeg installed it can go on a rekordbox stick, unless the file is damaged (on Windows, the Install ffmpeg now button under 💾 Make a USB for the decks)",
    )?;
    let song_dir = decoded_base().join(&sha1_smol::Sha1::from(format!("decoded-3\n{src}")).digest().to_string()[..16]);
    let dir = song_dir.join(&version);
    let stem = Path::new(src).file_stem().map_or_else(|| "song".into(), |s| s.to_string_lossy().into_owned());
    let out = dir.join(format!("{stem}.flac"));
    if out.is_file() {
        return Ok(out.to_string_lossy().into_owned());
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // a partial file from a decode cut off over an hour ago goes
    for f in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if f.file_name().to_string_lossy().starts_with(".decoding-") && age_secs(&f.path()) > 3600 {
            let _ = std::fs::remove_file(f.path());
        }
    }
    // its own temp file: two dubplates (the page and a terminal) may decode the same song at once
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let mut tries = 0;
    let part = loop {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
        let p = dir.join(format!(".decoding-{}-{}-{nanos}.flac", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(_) => break p,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && tries < 100 => tries += 1,
            Err(e) => return Err(e.to_string()),
        }
    };
    let run = crate::copy::quiet(std::process::Command::new(ff).args(["-v", "error", "-nostdin", "-y", "-i"]))
        .arg(format!("file:{}", paths::longp(src)))
        .args(["-map", "0:a:0", "-map_metadata", "0", "-c:a", "flac", "-sample_fmt", "s16", "-f", "flac"])
        .arg(format!("file:{}", paths::longp(&part.to_string_lossy())))
        .output();
    let result = match run {
        Ok(o) if o.status.success() => match std::fs::rename(&part, &out) {
            Ok(()) => Ok(()),
            Err(_) if out.is_file() => Ok(()), // another dubplate finished the same copy first
            Err(e) => Err(e.to_string()),
        },
        Ok(o) => Err(format!("ffmpeg couldn't read it either ({})", crate::copy::ffmpeg_reason(&String::from_utf8_lossy(&o.stderr)))),
        Err(e) => Err(format!("couldn't run ffmpeg ({e})")),
    };
    let _ = std::fs::remove_file(&part);
    if result.is_ok() {
        // the song changed since its older copies were made: they're replaced by this one
        for v in std::fs::read_dir(&song_dir).into_iter().flatten().flatten() {
            if v.file_name().to_string_lossy() != version.as_str() {
                let _ = std::fs::remove_dir_all(v.path());
            }
        }
    } else {
        let _ = std::fs::remove_dir(&dir); // only if empty
        let _ = std::fs::remove_dir(&song_dir);
    }
    result.map(|()| out.to_string_lossy().into_owned())
}

/// memory cues from a song's map (crate::songmap) for a song no DJ app has cued: the beat coming
/// in, its breaks and drops, the beat ending, each on the nearest beat of the grid the song goes on
/// the stick with. They go after the downbeat cue if it got one (one within 50 ms of it is left
/// out); crate::deckcues::before puts them on, unless a deck cued the song first. None: none
fn map_cues_for(t: &SourceTrack, map: Option<crate::songmap::Map>) -> Option<Vec<rbl_anlz::cues::ExportCue>> {
    let map = map?;
    let grid: Vec<u32> = t
        .analysis
        .iter()
        .find(|(ext, _)| ext == "DAT")
        .and_then(|(_, dat)| rbl_anlz::parse(dat).ok()?.beat_grid())
        .map(|beats| beats.iter().map(|b| b.time_ms).collect())
        .unwrap_or_default();
    let end = (u32::from(t.duration_sec) + 1) * 1000;
    let had = t.cues.as_deref().unwrap_or_default();
    let mut cues: Vec<rbl_anlz::cues::ExportCue> = Vec::new();
    for (ms, color_id, name) in map.cues(&grid) {
        if ms < end && had.iter().chain(&cues).all(|c| c.time_ms.abs_diff(ms) > 50) {
            cues.push(rbl_anlz::cues::ExportCue { kind: 0, time_ms: ms, color_id, comment: name.into(), ..Default::default() });
        }
    }
    (!cues.is_empty()).then_some(cues)
}

/// what puppi3's Track Analyzer heard in a song (crate::puppi3data), where no DJ app has it: its
/// colour, its top genre (where the file has none either), "Hype NN" after the comment. Whether
/// any was taken.
fn with_puppi3(t: &mut SourceTrack, app: Option<&crate::traktor::Entry>, hers: Option<&crate::puppi3data::Song>) -> bool {
    let Some(h) = hers else { return false };
    let mut took = false;
    if h.color > 0 && app.is_none_or(|e| e.color == 0) {
        t.color_id = crate::traktor::rekordbox_color(h.color);
        took = true;
    }
    if !h.top_genre().is_empty() && t.genre.trim().is_empty() && app.is_none_or(|e| e.genre.trim().is_empty()) {
        t.genre = h.top_genre().to_string();
        took = true;
    }
    if let Some(n) = h.hype.filter(|_| app.is_none_or(|e| e.hype().is_none()) && crate::traktor::hype_in(&t.comment).is_none()) {
        t.comment = if t.comment.trim().is_empty() { format!("Hype {n}") } else { format!("{} · Hype {n}", t.comment) };
        took = true;
    }
    took
}

/// a song's BPM on a stick instead of the one heard (yours, else puppi3's: crate::puppi3data::tempo),
/// and puppi3's results for it
fn stick_tempo<'a>(
    p3: &'a crate::puppi3data::Results,
    on: bool,
    (fixes, copies): (&crate::bpmfix::Fixes, &std::collections::HashMap<String, String>),
    path: &str,
    app: Option<&crate::traktor::Entry>,
) -> (Option<(f32, bool)>, Option<&'a crate::puppi3data::Song>) {
    let yours = crate::bpmfix::of(fixes, copies, path);
    if p3.len() == 0 {
        return (yours.map(|b| (b, false)), None);
    }
    let heard = crate::analysis::heard_facts(path);
    let hers = p3.of_song(copies, path, heard.as_ref().map(|f| f.secs));
    (crate::puppi3data::tempo(yours, app.is_some_and(|e| e.bpm.is_some()), hers, heard.map(|f| f.bpm), on), hers)
}

/// what goes on the stick for one song: its details and its analysis files. Analysed once,
/// then taken from dubplate's saved analysis until the file changes.
/// Traktor's BPM, key and cue points for a song (its beat grid goes into the analysis itself)
fn with_traktor(mut t: SourceTrack, tk: Option<&crate::traktor::Entry>) -> SourceTrack {
    if let Some(e) = tk {
        // (a damaged grid isn't used: the BPM stays the analysis's, like its beats)
        if let (Some(bpm), Some(anchor)) = (e.bpm, e.grid_ms) {
            if crate::traktor::grid_ok(bpm, anchor) {
                t.bpm_x100 = (bpm * 100.0).round() as u32;
            }
        }
        if let Some(k) = &e.key {
            t.key = k.clone();
        }
        // what the DJ app knows beyond the tags: its colour, rating, genre and comment (where
        // puppi3's track analyzer puts "Hype NN")
        if e.color > 0 {
            t.color_id = crate::traktor::rekordbox_color(e.color);
        }
        if e.rating > 0 {
            t.rating = e.rating;
        }
        if !e.genre.is_empty() {
            t.genre = e.genre.clone();
        }
        if !e.comment.is_empty() {
            t.comment = e.comment.clone();
        }
        // a cue past the end (a different edit of the song, a damaged collection) is left out,
        // and a loop that runs past the end stops there
        let end = (u32::from(t.duration_sec) + 1) * 1000;
        let cues: Vec<_> = crate::traktor::cues(e)
            .into_iter()
            .filter(|c| c.time_ms < end)
            .map(|mut c| {
                c.loop_time_ms = c.loop_time_ms.map(|l| l.min(end)).filter(|l| *l > c.time_ms);
                c
            })
            .collect();
        if !cues.is_empty() {
            t.cues = Some(cues);
        }
    }
    t
}

/// how much converted audio is kept for the next stick (the newest songs stay)
const CONVERTED_KEEP: u64 = 2 << 30;

/// how many songs are analysed at once: 4 (each takes about 100 MB while it's analysed), up to
/// half the processor's threads on a big machine, never more than 8
pub(crate) fn analysis_workers() -> usize {
    let n = std::thread::available_parallelism().map_or(2, |n| n.get());
    n.min((n / 2).clamp(4, 8))
}

/// rbxport's conversions for the stick, when it converts songs: the format, and where it keeps
/// the converted files
pub type Convert<'a> = Option<(rbl_audio::compatibility::Format, &'a rbl_export::cache::PreparationCache)>;

/// rbxport's name for a stick's conversion
fn audio_format(c: CompatibilityFormat) -> rbl_audio::compatibility::Format {
    use rbl_audio::compatibility::Format;
    match c {
        CompatibilityFormat::Wav => Format::Wav,
        CompatibilityFormat::Aiff => Format::Aiff,
        CompatibilityFormat::Mp3 => Format::Mp3,
    }
}

/// Analyses what goes on the stick for a file: the file itself, or the file rbxport converts it
/// to. That is made here, where rbxport takes it from when it writes the stick (converted once).
/// A converted file has its own timeline: a FLAC's MP3 plays 51 ms later, an MP3's AIFF earlier.
/// With the analysis comes how far a time in the file moves on the stick, in ms: the DJ apps'
/// grids and cues for it move that much.
fn analyse_for_stick(path: &str, convert: Convert, range: (u16, u16)) -> Result<(Analysed, f64), String> {
    let p = Path::new(path);
    let Some((format, cache)) = convert.filter(|(_, c)| c.needs_conversion(p).unwrap_or(false)) else {
        return analyse_file(p, range).map(|a| (a, 0.0));
    };
    // opened while the cache holds the file and read after: another song's conversion may clear
    // it out meanwhile, and an open file stays readable
    let open = |out: &Path| -> Result<(rbl_audio::MonoStream, u64, f64), String> {
        let stream = rbl_audio::MonoStream::open(out).map_err(|e| format!("can't read the converted audio ({e})"))?;
        Ok((stream, std::fs::metadata(out).map_or(0, |m| m.len()), crate::mp3::deck_lead_ms(out)))
    };
    let (stream, bytes, lead) = match cache.with_converted(p, format, &mut |_, _| {}, &|| false, |out, _, _| Ok(open(out))) {
        Ok(opened) => opened?,
        // nowhere to keep converted songs (a full or read-only disk): converted for the analysis
        // here, and again on the stick
        Err(rbl_export::ExportError::Io(e))
            if matches!(e.kind(), std::io::ErrorKind::StorageFull | std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem) =>
        {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let out = std::env::temp_dir().join(format!("dubplate-{}-{n}.{}", std::process::id(), format.extension()));
            let made = rbl_audio::compatibility::convert(p, &out, format).map_err(|e| format!("can't convert it ({e})"));
            let a = made.and_then(|_| analyse_file(&out, range)).map(|a| (a, crate::mp3::deck_lead_ms(&out) - crate::mp3::deck_lead_ms(p)));
            let _ = std::fs::remove_file(&out);
            return a;
        }
        Err(e) => return Err(format!("can't convert it ({e})")),
    };
    Ok((analyse_stream(stream, bytes, range)?, lead - crate::mp3::deck_lead_ms(p)))
}

/// how dubplate's own beat grid for a song is made: the BPM range it's heard in (Settings →
/// Analysis) and your BPM for it, if you gave one (crate::bpmfix)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tempo {
    pub range: (u16, u16),
    pub fix: Option<f32>,
}

impl Default for Tempo {
    fn default() -> Self {
        Self { range: crate::analysis::DEFAULT_RANGE, fix: None }
    }
}

/// what a song's saved analysis was made with besides the file: the DJ app's beat grid, else the
/// BPM range and your BPM where they aren't the default (with the DJ app's grid they change
/// nothing on the stick). Nothing for the default, so analyses saved before stay good.
fn made_with(grid: Option<(f64, f64)>, tempo: Tempo) -> String {
    if let Some((b, a)) = grid {
        return format!("\ntraktor {b} {a}");
    }
    let mut made = String::new();
    if tempo.range != crate::analysis::DEFAULT_RANGE {
        made += &format!("\nrange {}-{}", tempo.range.0, tempo.range.1);
    }
    if let Some(b) = tempo.fix {
        made += &format!("\nbpm {b}");
    }
    made
}

pub fn prepare(song: &Song, tk: Option<&crate::traktor::Entry>, convert: Convert, tempo: Tempo) -> Result<SourceTrack, String> {
    // Traktor's beat grid, when the collection has one for this song
    let grid = tk.and_then(|e| Some((e.bpm?, e.grid_ms?))).filter(|&(b, a)| crate::traktor::grid_ok(b, a));
    // a song the stick gets converted has the converted file's analysis (one it can't tell
    // about is taken to be converted: it goes on the stick from ffmpeg's FLAC copy)
    let converted = convert.filter(|(_, c)| c.needs_conversion(Path::new(&song.path)).unwrap_or(true));
    let (made, conv) = (made_with(grid, tempo), converted.map_or("", |(f, _)| f.profile()));
    let name = cache_key(&song.path, &made, conv);
    let key = name.as_deref().map(cache_base);
    // the DJ app's grid and cues, moved as the song's times move on the stick
    let moved = |shift: f64| tk.map(|e| crate::mp3::moved(e, shift));
    if let Some((t, shift)) = key.as_deref().and_then(load_cached) {
        // (one analysed before its latest was noted: noted now, for its next tag change)
        if let Some(n) = name.as_deref().filter(|_| t.source_path == Path::new(&song.path) && !Path::new(&latest_file(&song.path, &made, conv)).exists()) {
            note_latest(&song.path, &made, conv, n, read_tags(&song.path).bitrate);
        }
        return Ok(with_traktor(t, moved(shift).as_ref()));
    }
    let mut tags = read_tags(&song.path);
    if let Some((t, shift)) = name.as_deref().and_then(|n| same_sound_before(song, &made, conv, n, &tags)) {
        return Ok(with_traktor(t, moved(shift).as_ref()));
    }
    let kbps = tags.bitrate;
    // a format the analyser can't decode (Opus, WMA, DSD, …) goes on the stick from a FLAC copy
    // ffmpeg makes; a damaged file of a kind it does read is reported as it is
    let (source, ((analysis, waves, duration), shift)) = match analyse_for_stick(&song.path, convert, tempo.range) {
        Ok(a) => (song.path.clone(), a),
        Err(first) => {
            // a format it doesn't decode goes through ffmpeg (which is named if it's missing);
            // anything else may be damage: ffmpeg gets a go only if it's there, and if it can't
            // read the file either, both say so
            // (an .m4a or .ogg that opens but gives nothing is most likely a codec it lacks; an
            // empty WAV, AIFF, FLAC or MP3 is a damaged file)
            let silent_container = matches!(
                Path::new(&song.path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).as_deref(),
                Some("m4a" | "mp4" | "ogg" | "oga")
            );
            let gap = !analyser_reads(&song.path) || codec_gap(&first) || (silent_container && first.contains("the file has no audio in it"));
            if !gap && crate::copy::ffmpeg_path().0.is_none() {
                return Err(first);
            }
            let copy = decoded_copy(&song.path).map_err(|e| format!("{first}; {e}"))?;
            match analyse_for_stick(&copy, convert, tempo.range) {
                Ok(a) => {
                    tags.fill_from(read_tags(&copy)); // what the copy says, where the original said nothing
                    (copy, a)
                }
                Err(e) => {
                    discard_decoded(Path::new(&copy));
                    return Err(format!("{first}; ffmpeg's copy can't be read either ({e})"));
                }
            }
        }
    };
    let path = Path::new(&source);
    let heard = || -> Vec<rbl_anlz::Beat> {
        analysis.tempo.beats.iter().map(|b| rbl_anlz::Beat { beat_number: b.beat_number, tempo_x100: b.tempo_x100, time_ms: b.time_ms }).collect()
    };
    // the DJ app's grid, else dubplate's: at your BPM from its first downbeat, or as it was heard
    let beats: Vec<rbl_anlz::Beat> = match (grid, tempo.fix) {
        (Some((bpm, anchor)), _) => crate::traktor::beats(bpm, anchor + shift, duration * 1000.0),
        (None, Some(bpm)) => crate::bpmfix::beats(bpm, &heard(), duration * 1000.0),
        (None, None) => heard(),
    };
    let files = rbl_anlz::author_with_rekordbox_waves(
        "/pending", // rbl-export fills in the real path on the stick
        &beats,
        &waves,
        rbl_anlz::Existing { dat: None, ext: None, two_ex: None },
    );
    let mut t = SourceTrack {
        id: 0,
        source_path: path.to_path_buf(),
        key: analysis.key.as_ref().map_or_else(|| tags.key.clone(), |k| k.name.clone()),
        duration_sec: duration.round().clamp(0.0, f64::from(u16::MAX)) as u16,
        bpm_x100: (tempo.fix.map_or(analysis.tempo.bpm, f64::from) * 100.0).round().clamp(0.0, f64::from(u32::MAX)) as u32,
        cues: Some(Vec::new()),
        analysis: vec![("DAT".into(), files.dat), ("EXT".into(), files.ext), ("2EX".into(), files.two_ex)],
        ..SourceTrack::default()
    };
    with_tags(&mut t, song, tags);
    if let (Some(k), Some(n)) = (key, name) {
        save_cached(&k, &t, shift);
        // (for when only its tags change, see `same_sound_before`; not one of ffmpeg's copies)
        if source == song.path {
            note_latest(&song.path, &made, conv, &n, kbps);
        }
    }
    Ok(with_traktor(t, moved(shift).as_ref()))
}

/// The converted songs kept for the next stick (up to CONVERTED_KEEP), one cache for every stick
/// and guest at once: two caches on one folder would clear each other's songs while they're
/// made. Tidied when the last one using it is done.
struct Conversions(&'static rbl_export::cache::PreparationCache);

static CONVERTING: std::sync::Mutex<usize> = std::sync::Mutex::new(0);

impl Conversions {
    fn open() -> Conversions {
        // (one per folder: the tests each have their own)
        static CACHES: std::sync::Mutex<Vec<(String, &'static rbl_export::cache::PreparationCache)>> = std::sync::Mutex::new(Vec::new());
        let dir = join(&paths::app_dir(), "converted");
        let mut n = CONVERTING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *n += 1;
        let mut caches = CACHES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let c = match caches.iter().find(|(d, _)| *d == dir) {
            Some((_, c)) => *c,
            None => {
                let c: &'static _ = Box::leak(Box::new(rbl_export::cache::PreparationCache::new(std::path::PathBuf::from(&dir))));
                caches.push((dir, c));
                c
            }
        };
        Conversions(c)
    }

    fn cache(&self) -> &'static rbl_export::cache::PreparationCache {
        self.0
    }
}

impl Drop for Conversions {
    fn drop(&mut self) {
        let mut n = CONVERTING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        *n -= 1;
        if *n == 0 {
            let _ = self.0.prune(CONVERTED_KEEP);
        }
    }
}

/// where a song's analysis came from, in `export_set_for`
#[derive(Clone)]
struct Via {
    app: Option<String>,
    moved: bool,
    /// 0: this computer isn't a guest (or the song is outside the music folder); 1: the home's
    /// analysis; 2: analysed here although this is a guest
    home: u8,
    fetched: u64,
}

/// one song as a stick gets it, made as `export_set_for` makes it (for a guest's stick, at the
/// home: crate::homesongs)
pub struct Prepared {
    pub track: SourceTrack,
    /// the DJ app whose beat grid and cue points it has
    pub app: Option<&'static str>,
    /// an MP3 whose DJ-app times were moved a frame (crate::mp3)
    pub moved: bool,
    /// it's analysed as the stick's conversion makes it
    pub converted: bool,
}

pub fn prepare_one(path: &str, convert: Option<CompatibilityFormat>) -> Result<Prepared, String> {
    let (apps, _) = crate::mixxx::dj_collections();
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let found = apps.iter().find_map(|(name, c)| c.find(path, size).map(|e| (*name, e)));
    let moved = found.map(|(name, e)| crate::mp3::on_deck_timeline(path, name, e));
    let settings = crate::discover::load_settings();
    let p3 = crate::puppi3data::results();
    let (fix, hers) = stick_tempo(&p3, crate::puppi3data::bpm_on_in(&settings), (&crate::bpmfix::load(), &crate::copy::Ledger::copies()), path, found.map(|f| f.1));
    let tempo = Tempo { range: crate::analysis::range_in(&settings), fix: fix.map(|f| f.0) };
    let conversions = Conversions::open();
    let conv = convert.map(|c| (audio_format(c), conversions.cache()));
    let converted = conv.is_some_and(|(_, c)| c.needs_conversion(Path::new(path)).unwrap_or(true));
    let t = crate::library::parse_track(path.to_string(), paths::basename(path).to_string(), 0);
    let song = Song { path: path.to_string(), artist: t.artist, title: t.title, album: t.album };
    let mut track = prepare(&song, moved.as_deref(), conv, tempo)?;
    with_puppi3(&mut track, found.map(|f| f.1), hers);
    Ok(Prepared { track, app: found.map(|f| f.0), moved: matches!(moved, Some(std::borrow::Cow::Owned(_))), converted })
}

/// a song as a stick's conversion makes it (kept with the converted songs), opened
pub fn converted_file(path: &str, to: CompatibilityFormat) -> Result<std::fs::File, String> {
    Conversions::open()
        .cache()
        .with_converted(Path::new(path), audio_format(to), &mut |_, _| {}, &|| false, |out, _, _| Ok(std::fs::File::open(out)?))
        .map_err(|e| format!("can't convert it ({e})"))
}

/// the FLAC copy a stick gets of a song the analyser can't decode, opened
pub fn decoded_file(path: &str) -> Result<std::fs::File, String> {
    std::fs::File::open(decoded_copy(path)?).map_err(|e| e.to_string())
}

/// a song's analysis, made elsewhere (at the home), for the file at `path`; `details`: the file
/// isn't the one it was made of (an MP3 made of it, a decoded copy), so its own size, rate,
/// depth and bitrate go with it
pub fn as_file(t: &mut SourceTrack, path: &str, details: bool) {
    t.source_path = path.into();
    t.file_size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(t.file_size);
    if details {
        let tags = read_tags(path);
        t.bitrate = tags.bitrate;
        t.sample_rate = tags.sample_rate;
        t.metadata.bit_depth = tags.bit_depth;
    }
}

/// rbxport's progress as songs done of the songs in the stage. An event about one file counts
/// that file (converting counts milliseconds, copying bytes), with the song counts beside it.
fn songs_done(p: &rbl_export::ExportProgress) -> (usize, usize) {
    if p.tracks_total > 0 {
        (p.tracks_done, p.tracks_total)
    } else {
        (p.done, p.total)
    }
}

/// how far an export has got, for the page / terminal: `done` of `total` songs (0 of 0 in the
/// stages for the whole stick), and the song being worked on
#[derive(Serialize, Clone, Default, Debug)]
pub struct Progress {
    /// analysing | checking | copying | database | verifying | publishing | done
    pub stage: String,
    pub done: usize,
    pub total: usize,
    pub current: String,
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Report {
    pub playlist: String,
    pub tracks: usize,
    pub copied: usize,
    pub converted: usize,
    pub reused: usize,
    pub verified: bool,
    pub backup: Option<String>,
    pub errors: Vec<(String, String)>,
    pub warnings: Vec<String>,
    /// songs that got Traktor's beat grid / cue points
    pub traktor: usize,
    /// songs that got Mixxx's
    pub mixxx: usize,
    /// songs that got Serato's
    pub serato: usize,
    /// songs that got rekordbox's
    pub rekordbox: usize,
    /// songs that got VirtualDJ's
    pub virtualdj: usize,
    /// songs that got Engine DJ's
    pub engine: usize,
    /// MP3s whose DJ-app beat grid and cue points were moved a frame (about 26 ms) to land on the
    /// same audio on the decks (crate::mp3)
    pub mp3_moved: usize,
    /// the stick's Engine DJ library, when one was written
    pub engine_library: Option<crate::enginestick::Written>,
    /// songs on it only as spares, in the folder "<playlist> spares" (spare_playlists)
    pub spares: usize,
    /// songs that kept the cue points and loops a deck saved on the stick (crate::deckcues)
    pub deck_cues: usize,
    /// songs whose note went on as their comment
    pub noted: usize,
    /// songs that got puppi3's Track Analyzer's colour, genre or hype (no DJ app had it), and
    /// of all the songs, the ones at its BPM (crate::puppi3data)
    pub puppi3: usize,
    pub puppi3_bpm: usize,
    /// songs no DJ app had cued that got a memory cue on their first downbeat (Settings → Sticks)
    pub downbeat_cues: usize,
    /// songs no DJ app had cued that got memory cues from their song map (crate::songmap)
    pub map_cues: usize,
    /// the deck settings files written (DEVSETTING.DAT, MY SETTINGS: crate::decksettings)
    pub deck_settings: Vec<String>,
    /// the MY SETTINGS files dubplate took from this stick, for the next ones
    pub my_settings_taken: Vec<String>,
    /// on a guest: songs with the home's analysis (crate::homesongs)
    pub from_home: usize,
    /// songs that came from the home (this computer doesn't have them), and their bytes
    pub fetched: usize,
    pub fetched_bytes: u64,
    /// on a guest: songs analysed here (the home couldn't be reached, or has another file)
    pub here: usize,
}

/// a stick as the user knows it: its name (the folder it's mounted at), else its path
fn stick_label(stick: &str) -> String {
    let name = paths::basename(stick.trim_end_matches(['/', '\\']));
    if name.is_empty() || name.ends_with(':') {
        stick.to_string()
    } else {
        name.to_string()
    }
}

/// the playlist's id in the stick's record of where it came from: the same name each time, so
/// sending "Friday" again replaces Friday and sending "Saturday" adds a playlist next to it
/// a set's spares on the stick: a folder "<name> spares" holding a playlist for each set song
/// that has some, "06 instead of <its title>", in the set's order. Each is known by its place
/// in the set, so sending the set again replaces it; one the stick still has (`had`, the stick's
/// playlists as "Folder / Name") for a place with no spares now is emptied ("11 no spares now"),
/// not left as it was. Adds them to `out`; returns how many songs are only spares
fn spare_playlists(
    name: &str,
    spares: &[SpareList],
    track_at: &std::collections::HashMap<String, usize>,
    in_set: &[usize],
    had: &[String],
    out: &mut Vec<SourcePlaylist>,
) -> usize {
    let folder = format!("{name} spares");
    let folder_id = playlist_id(&folder);
    let slot_id = |slot: usize| playlist_id(&format!("{folder}/{slot}"));
    // the slots the stick had, from the names dubplate gives them under the folder ("06 instead
    // of …", "06 no spares now", "06"): a playlist of your own in it isn't one
    let under = format!("{} / ", folder.to_lowercase());
    let old: Vec<usize> = had
        .iter()
        .filter_map(|p| p.to_lowercase().strip_prefix(&under).map(str::to_string))
        .filter_map(|rest| {
            let (digits, tail) = rest.split_once(' ').unwrap_or((rest.as_str(), ""));
            let ours = tail.is_empty() || tail.starts_with("instead of ") || tail == "no spares now";
            digits.parse::<usize>().ok().filter(|n| ours && (1..=crate::sets::MAX_SONGS).contains(n))
        })
        .collect();
    let width = spares.iter().map(|l| l.slot).chain(old.iter().copied()).max().unwrap_or(0).to_string().len().max(2);
    let mut kids = Vec::new();
    let mut only = std::collections::BTreeSet::new();
    let mut slots = std::collections::BTreeSet::new();
    let mut lists: Vec<&SpareList> = spares.iter().filter(|l| l.slot > 0).collect();
    lists.sort_by_key(|l| l.slot);
    for l in lists {
        let mut idx: Vec<usize> = Vec::new();
        for s in &l.songs {
            if let Some(&k) = track_at.get(&paths::normcase(&s.path)).filter(|k| !idx.contains(k)) {
                idx.push(k);
            }
        }
        if idx.is_empty() || !slots.insert(l.slot) {
            continue;
        }
        only.extend(idx.iter().copied().filter(|k| !in_set.contains(k)));
        let title = l.title.trim();
        let name = if title.is_empty() { format!("{:0width$}", l.slot) } else { format!("{:0width$} instead of {title}", l.slot) };
        kids.push(SourcePlaylist { id: slot_id(l.slot), name, parent_id: folder_id, track_indices: idx, ..Default::default() });
    }
    for k in old.into_iter().collect::<std::collections::BTreeSet<_>>() {
        if !slots.contains(&k) {
            kids.push(SourcePlaylist { id: slot_id(k), name: format!("{k:0width$} no spares now"), parent_id: folder_id, ..Default::default() });
        }
    }
    if kids.is_empty() {
        return 0;
    }
    kids.sort_by_key(|p| p.name.clone());
    out.push(SourcePlaylist { id: folder_id, name: folder, folder: true, ..Default::default() });
    out.extend(kids);
    only.len()
}

fn playlist_id(name: &str) -> u64 {
    let d = sha1_smol::Sha1::from(name.to_lowercase()).digest().bytes();
    (u64::from_le_bytes(d[..8].try_into().unwrap()) & 0x7fff_ffff) | 1 // small and never 0
}

pub fn parse_convert(s: &str) -> Option<CompatibilityFormat> {
    match s {
        "aiff" => Some(CompatibilityFormat::Aiff),
        "mp3" => Some(CompatibilityFormat::Mp3),
        "wav" => Some(CompatibilityFormat::Wav),
        _ => None, // "none": the decks play FLAC (CDJ-2000NXS2, CDJ-3000 and newer)
    }
}

/// The stick as typed: `~` expanded, made absolute, and on Windows a bare drive (`E:`) means
/// its top folder (`E:\`), not wherever that drive's current folder happens to be.
pub fn stick_path(raw: &str) -> String {
    let raw = raw.trim();
    let b = raw.as_bytes();
    if paths::WINDOWS && (b.len() == 2 || (b.len() == 3 && (b[2] == b'\\' || b[2] == b'/'))) && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return format!("{}:\\", raw[..1].to_ascii_uppercase());
    }
    paths::abspath(&paths::expanduser(raw))
}

/// A rekordbox stick manages its own files (it removes songs no playlist has any more), so it
/// must never be, hold, or sit inside one of the library's folders.
pub fn not_the_library(stick: &str, library: &[String]) -> Result<(), String> {
    let real = |p: &str| std::fs::canonicalize(p).unwrap_or_else(|_| Path::new(&paths::abspath(p)).to_path_buf());
    let s = real(stick);
    for root in library.iter().filter(|r| !r.trim().is_empty()) {
        let r = real(root);
        let why = if s.starts_with(&r) {
            format!("{stick} is part of your music library ({root})")
        } else if r.starts_with(&s) {
            format!("{stick} holds your music library ({root})")
        } else {
            continue;
        };
        return Err(format!("{why}. Pick the USB stick itself; dubplate never writes a rekordbox library into your music folders."));
    }
    Ok(())
}

/// dubplate's own folder on a stick, at its top level (never inside the library, so it stays
/// put whatever happens to the library): the stick's id, the lock, an unfinished restore
fn own_dir(stick: &str) -> std::path::PathBuf {
    Path::new(stick).join(".dubplate")
}

/// The library id dubplate's exports give rbxport ("dubp" in ASCII), the same on every computer. With
/// it, the songs' ids (`song_ids`) tie a stick's rows to their songs, and a song already on the
/// stick is kept as it is rather than copied again. rekordbox's own ids are random, so a stick
/// never reads as one of its libraries.
const STICK_DB_ID: u64 = 0x6475_6270;

/// Gives each song its id on this stick, kept in `.dubplate/rekordbox-ids.json` ({source path:
/// id}). rbxport writes it into the stick's library as the song's library id, and that is how a
/// later export knows the song is already there, whichever export put it on: with id 0 it knew
/// only the songs of the last export and copied any other again ("name-2.wav", a second entry
/// without the cues). A new song's id comes from its path, so it's mostly the same even if the
/// file is lost; one already taken steps on to the next free one. Called with the stick locked.
fn song_ids(stick: &str, tracks: &mut [SourceTrack], keys: &[String]) -> Result<(), String> {
    let file = own_dir(stick).join("rekordbox-ids.json");
    let mut ids: std::collections::BTreeMap<String, u32> = match std::fs::read(&file) {
        // a damaged file starts again from the paths, which give most songs the same ids
        Ok(b) => serde_json::from_slice(&b).unwrap_or_default(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(e) => return Err(format!("couldn't read the stick ({e})")),
    };
    let mut taken: std::collections::HashSet<u32> = ids.values().copied().collect();
    let before = ids.len();
    let mine: std::collections::HashSet<&str> = keys.iter().map(String::as_str).collect();
    for (t, key) in tracks.iter_mut().zip(keys) {
        // a song is known by its place in the music folder (the same on the home and its guests:
        // crate::home::song_key); a stick made before knew it by its path where it was made.
        // Either may be spelt in another case on another computer (never one of this export's
        // own songs: on Linux two songs may differ only in case)
        let find = |k: &str| {
            ids.get(k).copied().or_else(|| {
                let lower = k.to_lowercase();
                let hits: Vec<u32> = ids.iter().filter(|(x, _)| x.to_lowercase() == lower && !mine.contains(x.as_str())).map(|(_, id)| *id).collect();
                (hits.len() == 1).then(|| hits[0])
            })
        };
        let path = t.source_path.to_string_lossy().into_owned();
        let id = match find(key).or_else(|| std::iter::once(path.clone()).chain(crate::home::older_keys(key)).find_map(|k| find(&k))) {
            Some(id) => {
                ids.entry(key.clone()).or_insert(id);
                id
            }
            None => {
                let mut id = path_id(key);
                while !taken.insert(id) {
                    id = id % 0x7fff_ffff + 1;
                }
                ids.insert(key.clone(), id);
                id
            }
        };
        t.id = u64::from(id);
    }
    if ids.len() != before {
        let json = serde_json::to_vec(&ids).map_err(|e| e.to_string())?;
        // written before the export, so no song's id is ever on the stick without it
        rbl_core::durable::write(&file, &json).map_err(|e| format!("couldn't write to the stick ({e})"))?;
    }
    Ok(())
}

/// A song's first-choice id: FNV-1a of its path, in 1..=2^31-1 (rekordbox's ids are positive
/// 32-bit numbers)
fn path_id(path: &str) -> u32 {
    let h = path.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    (h & 0x7fff_ffff).max(1)
}

/// Only one dubplate writes a stick at a time (the page and a terminal, say). Held until dropped.
struct StickLock(#[allow(dead_code)] std::fs::File);

fn lock_stick(stick: &str) -> Result<StickLock, String> {
    let dir = own_dir(stick);
    std::fs::create_dir_all(&dir).map_err(|e| format!("couldn't write to the stick ({e})"))?;
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("lock"))
        .map_err(|e| format!("couldn't write to the stick ({e})"))?;
    match f.try_lock() {
        Ok(()) => Ok(StickLock(f)),
        Err(std::fs::TryLockError::WouldBlock) => Err("Another dubplate is writing this stick right now; wait for it to finish.".into()),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("couldn't lock the stick ({e})")),
    }
}

/// rbxport's own lock on the stick (`.rbxport-write.lock`), so dubplate's moves and copies of
/// the library never cross an rbxport export (from dubplate or the rbxport app). Waits a while
/// for one that's running. Never held while calling into rbxport, which takes it itself.
fn rbx_lock(stick: &str, exclusive: bool) -> Result<std::fs::File, String> {
    let f = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(Path::new(stick).join(".rbxport-write.lock"))
        .map_err(|e| format!("couldn't lock the stick's library ({e})"))?;
    let until = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let r = if exclusive { f.try_lock() } else { f.try_lock_shared() };
        match r {
            Ok(()) => return Ok(f),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < until => {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err("Another program is writing this stick's library; try again when it's done.".into())
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(format!("couldn't lock the stick's library ({e})")),
        }
    }
}

/// Write `songs` to the stick at `stick` as the playlist `name` (replacing a playlist of that
/// name; other playlists on the stick stay). Songs that can't be read are left out and listed.
/// An Engine DJ library dubplate made on the stick before is kept in step.
#[cfg(test)]
pub fn export_set(
    stick: &str,
    name: &str,
    songs: &[Song],
    convert: Option<CompatibilityFormat>,
    library: &[String],
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Report, String> {
    export_set_for(stick, name, songs, convert, "", library, progress)
}

/// export_set, and the stick's Engine DJ library (for Denon, Numark and RANE decks) written for
/// the version `engine` names (its schema, as in enginestick::VERSIONS; "" = only keep one
/// dubplate made before in step)
pub fn export_set_for(
    stick: &str,
    name: &str,
    songs: &[Song],
    convert: Option<CompatibilityFormat>,
    engine: &str,
    library: &[String],
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Report, String> {
    export_set_with(stick, name, songs, None, convert, engine, library, progress)
}

/// the songs that can stand in for one of a set's songs (Set's spares), for the stick
#[derive(Clone, Debug, Default)]
pub struct SpareList {
    /// the set song's place in the set, from 1
    pub slot: usize,
    /// its title, for the playlist's name
    pub title: String,
    pub songs: Vec<Song>,
}

/// export_set_for, with the set's spares in a folder beside its playlist (spare_playlists;
/// none: the folder the stick has stays as it is)
#[allow(clippy::too_many_arguments, reason = "export_set_for's, and the spares")]
pub fn export_set_with(
    stick: &str,
    name: &str,
    songs: &[Song],
    spares: Option<&[SpareList]>,
    convert: Option<CompatibilityFormat>,
    engine: &str,
    library: &[String],
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Report, String> {
    if !engine.is_empty() && engine != "off" && crate::enginestick::version_name(engine).is_none() {
        return Err(format!("dubplate doesn't know the Engine DJ version {engine}"));
    }
    if !paths::isdir(stick) {
        return Err(format!("{stick} isn't there (is the stick plugged in?)"));
    }
    not_the_library(stick, library)?;
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the playlist a name.".into());
    }
    // a song listed twice goes in once (the stick's library holds each file once)
    let mut seen = std::collections::HashSet::new();
    let mut songs: Vec<&Song> = songs.iter().filter(|s| seen.insert(paths::normcase(&s.path))).collect();
    // the set's songs in its order, then its spares (a spare that's in the set too is the set's)
    let set_paths: Vec<String> = songs.iter().map(|s| paths::normcase(&s.path)).collect();
    songs.extend(spares.unwrap_or_default().iter().flat_map(|l| &l.songs).filter(|s| seen.insert(paths::normcase(&s.path))));
    // analyse (or take the saved analysis), a few songs at a time
    let total = songs.len();
    // the DJ apps' collections (Settings → DJ apps): their beat grids, keys and cue points go on
    // the stick, from the preferred app where both know a song
    let (apps, warnings_before) = crate::mixxx::dj_collections();
    let found: Vec<Option<(&str, &crate::traktor::Entry)>> = songs
        .iter()
        .map(|s| {
            let size = std::fs::metadata(&s.path).map(|m| m.len()).unwrap_or(0);
            apps.iter().find_map(|(name, c)| c.find(&s.path, size).map(|e| (*name, e)))
        })
        .collect();
    // each app's times on the decks' timeline (an MP3 the app counts from another frame)
    let moved: Vec<Option<std::borrow::Cow<crate::traktor::Entry>>> =
        songs.iter().zip(&found).map(|(s, f)| f.map(|(name, e)| crate::mp3::on_deck_timeline(&s.path, name, e))).collect();
    let tk: Vec<Option<&crate::traktor::Entry>> = moved.iter().map(Option::as_deref).collect();
    // dubplate's own grids: heard in the BPM range chosen in Settings, at your BPM where you gave
    // one (a set copy has its original's)
    let settings = crate::discover::load_settings();
    let range = crate::analysis::range_in(&settings);
    let fixes = crate::bpmfix::load();
    let ledger = crate::copy::Ledger::copies();
    // and what puppi3's Track Analyzer heard, for what no DJ app has (its BPM too, if that's on)
    let p3 = crate::puppi3data::results();
    let p3_bpm = crate::puppi3data::bpm_on_in(&settings);
    let (tempos, hers): (Vec<Tempo>, Vec<Option<&crate::puppi3data::Song>>) = songs
        .iter()
        .zip(&found)
        .map(|(s, f)| {
            let (fix, hers) = stick_tempo(&p3, p3_bpm, (&fixes, &ledger), &s.path, f.map(|f| f.1));
            (Tempo { range, fix: fix.map(|f| f.0) }, hers)
        })
        .unzip();
    let p3_bpms = tempos.iter().zip(&hers).filter(|(t, h)| t.fix.is_some() && h.and_then(|h| h.bpm) == t.fix).count();
    // converted songs are kept (up to CONVERTED_KEEP) for the next stick: a backup stick with the
    // same set is copied, not converted again. They're converted while the songs are analysed
    // (the analysis is of the converted file). A full disk here only means converting on the stick.
    let conversions = Conversions::open();
    let conv = convert.map(|c| (audio_format(c), conversions.cache()));
    let next = std::sync::atomic::AtomicUsize::new(0);
    // the results, and how many are in (counted under the same lock so progress never steps back)
    type Results = (Vec<Option<Result<(SourceTrack, Via), String>>>, usize);
    let results: std::sync::Mutex<Results> = std::sync::Mutex::new((vec![None; total], 0));
    let workers = analysis_workers();
    progress(Progress { stage: "analysing".into(), done: 0, total, current: String::new() });
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if i >= total {
                    break;
                }
                let current = paths::basename(&songs[i].path.replace('\\', "/")).to_string();
                // the song being worked on now, with the count so far
                {
                    let g = results.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    progress(Progress { stage: "analysing".into(), done: g.1, total, current: current.clone() });
                }
                // a file that trips up the decoder leaves out that song, not the whole set
                let here = |home: u8| {
                    std::panic::catch_unwind(|| prepare(songs[i], tk[i], conv, tempos[i]))
                        .unwrap_or_else(|_| Err("dubplate couldn't analyse this file (it may be damaged)".into()))
                        .map(|t| (t, Via { app: found[i].map(|f| f.0.to_string()), moved: matches!(moved[i], Some(std::borrow::Cow::Owned(_))), home, fetched: 0 }))
                };
                // on a guest: the home's analysis (and the song from there, if it isn't here)
                let r = match crate::homesongs::track(&songs[i].path, convert) {
                    None => here(0),
                    Some(Ok(h)) => Ok((h.track, Via { app: h.app, moved: h.moved, home: 1, fetched: h.fetched })),
                    Some(Err(_)) if paths::isfile(&songs[i].path) => here(2),
                    Some(Err(f)) => Err(format!("not on this computer, and not from the home: {}", f.msg)),
                };
                let mut g = results.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                g.0[i] = Some(r);
                g.1 += 1;
                progress(Progress { stage: "analysing".into(), done: g.1, total, current });
            });
        }
    });
    let mut tracks = Vec::new();
    let mut errors = Vec::new();
    let (mut with_traktor, mut with_mixxx, mut with_serato, mut with_rekordbox, mut with_virtualdj, mut with_engine) = (0, 0, 0, 0, 0, 0);
    let mut mp3_moved = 0;
    // your notes on the songs: the deck shows them as the song's comment, before the one it had
    let (notes, copies) = (crate::notes::load(), crate::copy::Ledger::copies());
    let mut noted = 0;
    let mut puppi3 = 0;
    // a memory cue on the first downbeat of songs no DJ app has cued, if that's on (Settings →
    // Sticks). It counts as the DJ app's (crate::deckcues): one a deck moved or took off stays so
    let downbeat = settings.get("downbeat_cue").and_then(serde_json::Value::as_bool) == Some(true);
    let mut downbeat_cues = 0;
    // and memory cues from its song map: the beat coming in, its breaks and drops, the beat
    // ending (crate::songmap). On unless you turned it off (Settings → Sticks)
    let map_on = settings.get("map_cues").and_then(serde_json::Value::as_bool) != Some(false);
    let mut made = Vec::new();
    let (mut from_home, mut fetched, mut fetched_bytes, mut analysed_here) = (0, 0, 0u64, 0);
    let mut keys = Vec::new();
    // each song's place in `tracks` (a song that can't be read has none)
    let mut track_at: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (i, (song, r)) in songs.iter().zip(results.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner).0).enumerate() {
        match r {
            Some(Ok((mut t, via))) => {
                // (one with the home's analysis has the home's already)
                if via.home != 1 && with_puppi3(&mut t, found[i].map(|f| f.1), hers[i]) {
                    puppi3 += 1;
                }
                from_home += usize::from(via.home == 1);
                analysed_here += usize::from(via.home == 2);
                fetched += usize::from(via.fetched > 0);
                fetched_bytes += via.fetched;
                if let Some(n) = crate::notes::of(&notes, &copies, &song.path) {
                    t.comment = crate::notes::comment(Some(&n), &t.comment);
                    noted += 1;
                }
                let uncued = t.cues.as_ref().is_none_or(Vec::is_empty);
                if downbeat && uncued {
                    if let Some(ms) = t.analysis.iter().find(|(ext, _)| ext == "DAT").and_then(|(_, dat)| crate::bpmfix::first_downbeat(dat)) {
                        t.cues = Some(vec![rbl_anlz::cues::ExportCue { kind: 0, time_ms: ms, ..Default::default() }]);
                        downbeat_cues += 1;
                    }
                }
                let mine = if map_on && uncued { map_cues_for(&t, crate::analysis::heard_facts(&song.path).and_then(|f| f.map)) } else { None };
                mp3_moved += usize::from(via.moved);
                match via.app.as_deref() {
                    Some("Traktor") => with_traktor += 1,
                    Some("Mixxx") => with_mixxx += 1,
                    Some("Serato") => with_serato += 1,
                    Some("rekordbox") => with_rekordbox += 1,
                    Some("VirtualDJ") => with_virtualdj += 1,
                    Some("Engine DJ") => with_engine += 1,
                    _ => {}
                }
                keys.push(crate::home::song_key(&song.path));
                made.push(mine);
                track_at.insert(paths::normcase(&song.path), tracks.len());
                tracks.push(t);
            }
            Some(Err(e)) => errors.push((song.path.clone(), e)),
            None => errors.push((song.path.clone(), "not analysed".into())),
        }
    }
    if tracks.is_empty() {
        return Err("None of the songs could be read, so the stick wasn't changed.".into());
    }
    // "leave them as they are" (FLAC decks) still can't play beyond 96 kHz or 24 bits
    let mut too_fine: Vec<String> = Vec::new();
    if convert.is_none() {
        for t in &tracks {
            if !deck_plays(&t.source_path) {
                let ext = t.source_path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                too_fine.push(format!("{}: decks don't play .{ext} files; choose AIFF to have it converted", t.title));
            } else if t.sample_rate != 0 && t.sample_rate < 44_100 && lossless_file(&t.source_path) {
                too_fine.push(format!(
                    "{}: decks play WAV, AIFF, FLAC and ALAC at 44.1 kHz and up, this one is {} kHz; choose AIFF to have it converted",
                    t.title,
                    f64::from(t.sample_rate) / 1000.0
                ));
            } else if t.sample_rate != 0 && t.sample_rate < 16_000 {
                too_fine.push(format!(
                    "{}: {} kHz is below what decks play (16 kHz); choose AIFF to have it converted",
                    t.title,
                    f64::from(t.sample_rate) / 1000.0
                ));
            } else if t.sample_rate > 96_000 || t.metadata.bit_depth > 24 {
                too_fine.push(format!(
                    "{}: {} kHz / {}-bit is more than any deck plays; choose AIFF to have it converted",
                    t.title,
                    f64::from(t.sample_rate) / 1000.0,
                    t.metadata.bit_depth
                ));
            }
        }
    }
    let n = tracks.len();
    let in_set: Vec<usize> = set_paths.iter().filter_map(|p| track_at.get(p).copied()).collect();
    if in_set.is_empty() {
        return Err("None of the set's songs could be read, so the stick wasn't changed.".into());
    }
    let mut playlists = vec![SourcePlaylist { id: playlist_id(name), name: name.to_string(), track_indices: in_set.clone(), ..Default::default() }];
    let spare_songs = match spares {
        None => 0,
        Some(spares) => {
            let had = crate::sticks::playlists(stick).map(|(p, _)| p.into_iter().map(|p| p.name).collect::<Vec<_>>()).unwrap_or_default();
            spare_playlists(name, spares, &track_at, &in_set, &had, &mut playlists)
        }
    };
    let _lock = lock_stick(stick)?;
    settle(stick)?;
    song_ids(stick, &mut tracks, &keys)?;
    // cue points and loops saved on the decks stay (crate::deckcues)
    let deck_cues = crate::deckcues::before(stick, &mut tracks, &made);
    // the MY SETTINGS a deck saved on this stick, kept for the next sticks; the deck settings
    // from Settings → Sticks → My decks, written with the library (crate::decksettings)
    let my_settings_taken = crate::decksettings::learn(stick, &stick_label(stick));
    let settings_files = crate::decksettings::for_stick(stick);
    // add to what the stick holds (other playlists stay), as rekordbox's "Export Playlist" does
    let options = ExportOptions {
        compatibility: convert,
        keep_unlisted: true,
        cache: Some(conversions.cache()),
        db_id_override: Some(STICK_DB_ID),
        settings_files: &settings_files,
        ..Default::default()
    };
    // the stick's library as it is now, kept if the export changes it
    let backup = backup(stick)?;
    let before = files_state(&Path::new(stick).join("Contents"));
    // rbxport waits for its lock without end: make sure no other writer has it (with a limit)
    if let Err(e) = rbx_lock(stick, true).map(drop) {
        if let Some(b) = &backup {
            discard_backup(stick, b);
        }
        return Err(e);
    }
    let result = rbl_export::export_with_options(Path::new(stick), &tracks, &playlists, &[], &options, &mut |p| {
        let (done, total) = songs_done(p);
        progress(Progress { stage: p.stage.to_string(), done, total, current: p.title.clone() })
    });
    drop(conversions);
    let report = match result {
        Ok(r) => r,
        Err(e) => {
            // what rbxport left (its recovery files) on the device, so the next export can settle it
            let _ = paths::sync_drive(Path::new(stick));
            // rbxport can fail after it has written something: the backup goes only if the
            // stick's library is still exactly what it holds
            let kept = match &backup {
                Some(b) if !rbl_export::recovery_pending(Path::new(stick)) && library_matches(stick, b) => {
                    discard_backup(stick, b);
                    None
                }
                b => b.clone(),
            };
            if kept.is_some() {
                drop_partials(stick);
            }
            let note = kept.map(|b| format!(" The stick's library from before is backed up ({b})."));
            let why = match plain_error(&e.to_string()) {
                Some(p) => p,
                None => format!("couldn't write the stick: {}", sentence(&plain_or_cleaned(&e.to_string()))),
            };
            return Err(format!("{why}{}", note.unwrap_or_default()));
        }
    };
    let backup = match backup {
        Some(b) if report.up_to_date => {
            discard_backup(stick, &b);
            None
        }
        Some(b) => {
            drop_partials(stick);
            Some(b)
        }
        None => None,
    };
    // the Engine DJ library beside it, from the rekordbox library as it now is
    let mut engine_notes = Vec::new();
    let engine_library = if (!engine.is_empty() && engine != "off") || crate::enginestick::ours(stick).is_some() {
        progress(Progress { stage: "engine".into(), done: 0, total: 0, current: String::new() });
        match crate::enginestick::keep_in_step(stick, engine) {
            Ok(w) => w,
            Err(e) => {
                engine_notes.push(format!("Not written for Engine DJ decks: {e}."));
                None
            }
        }
    } else {
        None
    };
    if let Some(w) = &engine_library {
        if let Some(k) = &w.kept {
            engine_notes.push(format!("The stick's Engine DJ library had changed since dubplate made it (the decks save cue points, loops and what was played in it). It was made again from the rekordbox library{}; the one from before is kept in {k}.", if w.carried > 0 { format!(", keeping the cue points and loops set on the decks ({} {}), but not what was played", w.carried, if w.carried == 1 { "song" } else { "songs" }) } else { ", so those changes aren't in it now".to_string() }));
        }
        engine_notes.extend(w.left_out.iter().map(|s| format!("Engine DJ library: {s}")));
    }
    // what each song's cue lists now are, so the next export can tell what a deck changed
    if let Err(e) = crate::deckcues::after(stick, &deck_cues) {
        engine_notes.push(format!("dubplate couldn't note the songs' cue points on the stick ({e}); the next update still keeps cue points set on the decks."));
    }
    // all of it on the stick before it says done: rbxport syncs folders after its renames, and on
    // FAT32 (Linux) that leaves the renamed databases and songs empty on the device for ~30 s
    if let Err(e) = paths::sync_drive(Path::new(stick)) {
        let note = backup.as_ref().map(|b| format!(" The stick's library from before is backed up ({b})."));
        return Err(format!(
            "couldn't finish writing to the stick - was it pulled out? ({e}) Plug it back in and export again.{}",
            note.unwrap_or_default()
        ));
    }
    progress(Progress { stage: "done".into(), done: n, total: n, current: String::new() });
    let left_out: Vec<(String, String)> =
        report.skipped.iter().chain(&report.failed).map(|f| (String::new(), f.clone())).collect();
    // rbxport counts the whole stick; for this playlist: the songs whose copy on the stick is
    // new or rewritten, and the rest that were there already
    let tracks = n.saturating_sub(left_out.len());
    let after = files_state(&Path::new(stick).join("Contents"));
    let copied = after.iter().filter(|(k, v)| before.get(*k) != Some(*v)).count().min(tracks);
    Ok(Report {
        playlist: name.to_string(),
        tracks,
        copied,
        converted: report.converted.min(copied),
        reused: tracks - copied,
        verified: report.verified,
        backup,
        errors: errors.into_iter().chain(left_out).collect(),
        traktor: with_traktor,
        mixxx: with_mixxx,
        serato: with_serato,
        rekordbox: with_rekordbox,
        virtualdj: with_virtualdj,
        engine: with_engine,
        mp3_moved,
        engine_library,
        spares: spare_songs,
        deck_cues: deck_cues.kept,
        noted,
        puppi3,
        puppi3_bpm: p3_bpms,
        downbeat_cues,
        map_cues: deck_cues.made,
        deck_settings: settings_files.into_iter().map(|(n, _)| n).collect(),
        my_settings_taken,
        from_home,
        fetched,
        fetched_bytes,
        here: analysed_here,
        warnings: warnings_before
            .into_iter()
            .chain((analysed_here > 0).then(|| format!("{} analysed on this computer, not with the home's analysis (the home couldn't be reached, or has another file of {}): {} beat grids and cue points may differ from a stick made at the home.", if analysed_here == 1 { "1 song was".to_string() } else { format!("{analysed_here} songs were") }, if analysed_here == 1 { "it" } else { "them" }, if analysed_here == 1 { "its" } else { "their" })))
            .chain(too_fine)
            .chain(engine_notes)
            .chain(report.warnings.iter()
            .map(|w| {
                let why = match w.reason.as_str() {
                    "analysis-stale" => "its analysis on the stick is from an older version of the file",
                    r => r,
                };
                format!("{}: {why}{}", w.title, w.detail.as_deref().map(|d| format!(" ({d})")).unwrap_or_default())
            }))
            .collect(),
    })
}

/// every file under `dir`, with its size and date
fn files_state(dir: &Path) -> std::collections::HashMap<std::path::PathBuf, (u64, Option<std::time::SystemTime>)> {
    let mut m = std::collections::HashMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => todo.push(e.path()),
                Ok(_) => {
                    let md = e.metadata().ok();
                    m.insert(e.path(), (md.as_ref().map_or(0, |m| m.len()), md.and_then(|m| m.modified().ok())));
                }
                Err(_) => {}
            }
        }
    }
    m
}

/// Before touching a stick: finish what an earlier run left half done - dubplate's own restore,
/// then an rbxport export (it journals its writes) - so a backup never copies a half-written
/// library.
fn settle(stick: &str) -> Result<(), String> {
    recover(stick)?;
    if rbl_export::recovery_pending(Path::new(stick)) {
        // rbxport waits for its lock without end; wait here instead, with a limit
        drop(rbx_lock(stick, true)?);
    }
    match rbl_export::recover(Path::new(stick)) {
        Ok(()) => {}
        // the interrupted export was rolled back: the stick holds the library from before it
        Err(e) if e.to_string().contains("previous generation restored") => {}
        Err(e) => return Err(plain_or_cleaned(&format!("the stick has an unfinished export that couldn't be settled ({e})"))),
    }
    // finished restores' leftovers last, once rbxport's own recovery is done, under its lock
    let _rbx = rbx_lock(stick, true)?;
    clear_done(stick, &own_dir(stick));
    // what recovery moved back, on the device (FAT32 on Linux: see sync_drive)
    paths::sync_drive(Path::new(stick)).map_err(|e| format!("couldn't finish writing to the stick - was it pulled out? ({e})"))
}

// ---------------------------------------------------------------------------- backups

/// the serial number the stick got when it was formatted, when the system tells it: a stick
/// made by copying another stick's files has the same files but its own serial. The same on
/// Windows and Linux: the last 8 hex digits (Windows gives FAT/exFAT/NTFS sticks' 32-bit serial,
/// Linux shows it as `1A2B-3C4D`, or 16 digits for NTFS).
fn volume_serial(stick: &str) -> Option<String> {
    normal_serial(&volume_serial_raw(stick)?)
}

fn normal_serial(raw: &str) -> Option<String> {
    let s: String = raw.chars().filter(char::is_ascii_hexdigit).collect::<String>().to_ascii_uppercase();
    (s.len() >= 8).then(|| s[s.len() - 8..].to_string())
}

fn volume_serial_raw(stick: &str) -> Option<String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<u16> = std::ffi::OsStr::new(stick).encode_wide().chain([0]).collect();
        let mut root = [0u16; 300];
        let mut serial = 0u32;
        unsafe {
            if GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), root.len() as u32) == 0 {
                return None;
            }
            let ok = GetVolumeInformationW(root.as_ptr(), std::ptr::null_mut(), 0, &mut serial, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0);
            (ok != 0 && serial != 0).then(|| format!("{serial:08X}"))
        }
    }
    #[cfg(target_os = "linux")]
    {
        // the device mounted at the stick, then its UUID
        let real = std::fs::canonicalize(stick).ok()?;
        let src = mount_source(&std::fs::read_to_string("/proc/self/mountinfo").ok()?, &real)?;
        uuid_of(Path::new(&src), Path::new("/dev/disk/by-uuid"))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = stick;
        None
    }
}

/// the device mounted where `path` is (the longest mount point it's under), from mountinfo
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn mount_source(mountinfo: &str, path: &Path) -> Option<String> {
    let unescape = |s: &str| s.replace("\\040", " ").replace("\\011", "\t").replace("\\012", "\n").replace("\\134", "\\");
    let mut best: Option<(usize, String)> = None;
    for line in mountinfo.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let Some(sep) = f.iter().position(|x| *x == "-") else { continue };
        let (Some(mp), Some(src)) = (f.get(4), f.get(sep + 2)) else { continue };
        let mp = unescape(mp);
        if path.starts_with(&mp) && best.as_ref().is_none_or(|(n, _)| mp.len() >= *n) {
            best = Some((mp.len(), unescape(src)));
        }
    }
    best.map(|(_, s)| s)
}

/// the name of the link in `by_uuid` that points at device `dev`
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn uuid_of(dev: &Path, by_uuid: &Path) -> Option<String> {
    let dev = std::fs::canonicalize(dev).ok()?;
    std::fs::read_dir(by_uuid)
        .ok()?
        .flatten()
        .find(|e| std::fs::canonicalize(e.path()).is_ok_and(|p| p == dev))
        .map(|e| e.file_name().to_string_lossy().into_owned())
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetVolumePathNameW(file: *const u16, root: *mut u16, len: u32) -> i32;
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

/// The stick's own name for dubplate, kept on it (`.dubplate/stick-id`, with a second copy in
/// `stick-id.bak`), so its backups follow the stick, not the drive letter or mount point it has
/// today. It carries the stick's serial too: a copy of a stick (same files, different stick)
/// gets a name of its own. Made on first need when `make`.
fn stick_id(stick: &str, make: bool) -> Result<Option<String>, String> {
    let dir = own_dir(stick);
    let serial = volume_serial(stick);
    // (id, serial written with it), from the file or else its second copy
    let read = |name: &str| -> Result<Option<(String, Option<String>)>, String> {
        let text = match std::fs::read(dir.join(name)) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("couldn't read the stick ({e})")),
        };
        let mut lines = text.lines().map(str::trim);
        let id = lines.next().unwrap_or("").to_ascii_lowercase();
        let stored = lines.next().filter(|s| !s.is_empty()).map(str::to_string);
        Ok((id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())).then_some((id, stored)))
    };
    let found = match read("stick-id")? {
        Some(x) => Some(x),
        None => read("stick-id.bak")?,
    };
    let write = |id: &str| -> Result<(), String> {
        let fail = |e: std::io::Error| format!("couldn't write to the stick ({e}) - nothing was changed");
        rbl_core::durable::create_dir_all(&dir).map_err(fail)?;
        let text = format!("{id}\n{}\n", serial.as_deref().unwrap_or(""));
        // the second copy first: one of the two is always whole
        rbl_core::durable::write(&dir.join("stick-id.bak"), text.as_bytes()).map_err(fail)?;
        rbl_core::durable::write(&dir.join("stick-id"), text.as_bytes()).map_err(fail)
    };
    if let Some((id, stored)) = found {
        let same_stick = match (stored.as_deref(), serial.as_deref()) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => true, // nothing to tell them apart by
        };
        if same_stick {
            if make && (stored.is_none() && serial.is_some() || read("stick-id")?.is_none()) {
                write(&id)?; // learn the serial / mend the first copy
            }
            return Ok(Some(id));
        }
    }
    if !make {
        return Ok(None);
    }
    let seed = format!("{stick}\n{}\n{:?}\n{serial:?}", std::process::id(), std::time::SystemTime::now());
    let id = sha1_smol::Sha1::from(seed).digest().to_string()[..16].to_string();
    write(&id)?;
    Ok(Some(id))
}

fn backups_base(id: &str) -> String {
    join(&paths::data_file("stick-backups"), id)
}

/// rbxport's own safekeeping inside its folder (`rbxport/recovered-*`: files it set aside while
/// settling an interrupted export): not part of the library, so never backed up, compared or
/// restored over - it stays on the stick as it is
fn rbxport_keep(dir: &str, name: &std::ffi::OsStr) -> bool {
    dir == "rbxport" && name.to_string_lossy().starts_with("recovered-")
}

/// copy a folder of the stick's library (`d` in LIBRARY_DIRS); `durable`: every file and folder
/// is on the device before this returns (for copies onto the stick)
fn copy_library_dir(d: &str, from: &Path, to: &Path, durable: bool) -> std::io::Result<()> {
    fn tree(from: &Path, to: &Path, durable: bool, skip: &dyn Fn(&std::ffi::OsStr) -> bool) -> std::io::Result<()> {
        if durable { rbl_core::durable::create_dir_all(to)? } else { std::fs::create_dir_all(to)? }
        for e in std::fs::read_dir(from)? {
            let e = e?;
            if skip(&e.file_name()) {
                continue;
            }
            let (src, dst) = (e.path(), to.join(e.file_name()));
            if e.file_type()?.is_dir() {
                tree(&src, &dst, durable, &|_| false)?;
            } else {
                std::fs::copy(&src, &dst)?;
                if durable {
                    rbl_core::durable::flush(&std::fs::OpenOptions::new().write(true).open(&dst)?)?;
                }
            }
        }
        if durable {
            rbl_core::durable::sync_dir(to)?;
        }
        Ok(())
    }
    tree(from, to, durable, &|n| rbxport_keep(d, n))
}

/// do two copies of a folder of the stick's library hold the same files, byte for byte?
fn same_library_dir(d: &str, a: &Path, b: &Path) -> bool {
    fn same_file(a: &Path, b: &Path) -> bool {
        use std::io::Read;
        let (Ok(mut x), Ok(mut y)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
        if x.metadata().map(|m| m.len()).ok() != y.metadata().map(|m| m.len()).ok() {
            return false;
        }
        let (mut p, mut q) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
        loop {
            let (Ok(n), Ok(m)) = (x.read(&mut p), y.read(&mut q[..])) else { return false };
            if n != m {
                // short reads can differ; fall back to reading the rest whole
                let (mut rest_a, mut rest_b) = (p[..n].to_vec(), q[..m].to_vec());
                return x.read_to_end(&mut rest_a).is_ok() && y.read_to_end(&mut rest_b).is_ok() && rest_a == rest_b;
            }
            if n == 0 {
                return true;
            }
            if p[..n] != q[..n] {
                return false;
            }
        }
    }
    fn tree(a: &Path, b: &Path, skip: &dyn Fn(&std::ffi::OsStr) -> bool) -> bool {
        let list = |d: &Path| -> Option<Vec<(std::ffi::OsString, bool)>> {
            let mut v: Vec<_> = std::fs::read_dir(d)
                .ok()?
                .flatten()
                .filter(|e| !skip(&e.file_name()))
                .map(|e| (e.file_name(), e.file_type().is_ok_and(|t| t.is_dir())))
                .collect();
            v.sort();
            Some(v)
        };
        match (list(a), list(b)) {
            (Some(x), Some(y)) if x == y => x.iter().all(|(name, dir)| {
                if *dir { tree(&a.join(name), &b.join(name), &|_| false) } else { same_file(&a.join(name), &b.join(name)) }
            }),
            _ => false,
        }
    }
    tree(a, b, &|n| rbxport_keep(d, n))
}

/// the folders on a stick that hold its library (not the music): rekordbox's databases, and
/// rbxport's record of what it put there
const LIBRARY_DIRS: [&str; 2] = ["rekordbox", "rbxport"];
/// past this many backups of a stick, Sticks offers to tidy them up (nothing is deleted unasked)
pub const KEEP_BACKUPS: usize = 10;

/// does the library under `root` match backup folder `from` exactly?
fn library_is(root: &Path, from: &Path) -> bool {
    LIBRARY_DIRS.iter().all(|d| match (from.join(d).is_dir(), root.join(d).is_dir()) {
        (true, true) => same_library_dir(d, &from.join(d), &root.join(d)),
        (false, false) => true,
        (false, true) => std::fs::read_dir(root.join(d)).is_ok_and(|rd| rd.flatten().all(|e| rbxport_keep(d, &e.file_name()))),
        (true, false) => false,
    })
}

/// does the stick's library still match backup `which` exactly?
fn library_matches(stick: &str, which: &str) -> bool {
    let Ok(Some(id)) = stick_id(stick, false) else { return false };
    library_is(&rbl_export::export_root(Path::new(stick)), &Path::new(&backups_base(&id)).join(which))
}

/// Copy the stick's library (its databases, not the music) into a new backup, under rbxport's
/// lock. Nothing to keep on a stick without one. Older backups stay until you tidy them up
/// (`tidy_backups`).
fn backup(stick: &str) -> Result<Option<String>, String> {
    let _rbx = rbx_lock(stick, false)?; // no rbxport export writes it while it's copied
    if rbl_export::recovery_pending(Path::new(stick)) {
        return Err("An export to this stick started meanwhile; try again when it's done.".into());
    }
    backup_locked(stick)
}

/// `backup`, for a caller already holding rbxport's lock
fn backup_locked(stick: &str) -> Result<Option<String>, String> {
    let root = rbl_export::export_root(Path::new(stick));
    if !LIBRARY_DIRS.iter().any(|d| root.join(d).is_dir()) {
        return Ok(None);
    }
    let Some(id) = stick_id(stick, true)? else { return Ok(None) };
    let base = backups_base(&id);
    let stamp = chrono::Local::now().format("%Y-%m-%d %H.%M.%S").to_string();
    let mut when = stamp.clone();
    let mut n = 2;
    while paths::exists(&join(&base, &when)) || paths::exists(&join(&base, &format!(".partial-{when}"))) {
        when = format!("{stamp} ({n})");
        n += 1;
    }
    // copied in under a temporary name and renamed when complete, so a half-made backup (dubplate
    // stopped, the computer off) is never offered for restoring
    let part = join(&base, &format!(".partial-{when}"));
    let made = (|| -> std::io::Result<()> {
        for d in LIBRARY_DIRS {
            if root.join(d).is_dir() {
                copy_library_dir(d, &root.join(d), &Path::new(&part).join(d), false)?;
            }
        }
        // a backup whose library had no rekordbox folder still counts as one
        std::fs::create_dir_all(Path::new(&part).join("rekordbox"))?;
        std::fs::write(Path::new(&part).join("stick.txt"), format!("{stick}\n"))?;
        for e in walk(Path::new(&part)) {
            std::fs::OpenOptions::new().write(true).open(e)?.sync_all()?;
        }
        std::fs::rename(&part, join(&base, &when))
    })();
    if let Err(e) = made {
        let _ = std::fs::remove_dir_all(&part);
        return Err(format!("couldn't back up the stick's library first ({e}) - nothing was changed"));
    }
    Ok(Some(when))
}

/// every file under `dir`
fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut v = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) { todo.push(e.path()) } else { v.push(e.path()) }
        }
    }
    v
}

/// remove half-made backups left over from a day ago (finished ones stay until you tidy them up)
fn drop_partials(stick: &str) {
    let Ok(Some(id)) = stick_id(stick, false) else { return };
    for e in std::fs::read_dir(backups_base(&id)).into_iter().flatten().flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() > 86400);
        if e.file_name().to_string_lossy().starts_with(".partial-") && old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// which backups (newest first) a tidy keeping `keep` would delete: all but the first one (the
/// stick's library from before dubplate ever touched it), the newest `keep - 1` and `protect`
pub fn tidy_plan(all: &[String], keep: usize, protect: &[&str]) -> Vec<String> {
    let first = all.last();
    let mut room = keep.saturating_sub(1);
    let mut gone = Vec::new();
    for b in all {
        if Some(b) == first || protect.contains(&b.as_str()) {
            continue;
        }
        if room > 0 {
            room -= 1;
        } else {
            gone.push(b.clone());
        }
    }
    gone
}

/// the stick's backups, newest first, with their size on this computer
pub fn backup_sizes(stick: &str) -> Vec<(String, u64)> {
    let Ok(Some(id)) = stick_id(stick, false) else { return Vec::new() };
    let base = backups_base(&id);
    backups_in(&base)
        .into_iter()
        .map(|b| {
            let size = walk(&Path::new(&base).join(&b)).iter().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum();
            (b, size)
        })
        .collect()
}

/// delete the backups `tidy_plan` names (keeping at least the first and the newest); how many
/// went, and their size
pub fn tidy_backups(stick: &str, keep: usize, protect: &[&str]) -> Result<(usize, u64), String> {
    if keep < 2 {
        return Err("Keep at least two: the first backup and the newest.".into());
    }
    let Ok(Some(id)) = stick_id(stick, false) else { return Err("This stick has no backups.".into()) };
    let base = backups_base(&id);
    let sizes: std::collections::HashMap<String, u64> = backup_sizes(stick).into_iter().collect();
    let (mut n, mut bytes) = (0, 0);
    for b in tidy_plan(&backups_in(&base), keep, protect) {
        if valid_name(&b) && std::fs::remove_dir_all(join(&base, &b)).is_ok() {
            n += 1;
            bytes += sizes.get(&b).copied().unwrap_or(0);
        }
    }
    Ok((n, bytes))
}

fn discard_backup(stick: &str, which: &str) {
    if let Ok(Some(id)) = stick_id(stick, false) {
        if valid_name(which) {
            let _ = std::fs::remove_dir_all(join(&backups_base(&id), which));
        }
    }
}

fn backups_in(base: &str) -> Vec<String> {
    let mut v: Vec<(std::time::SystemTime, String)> = std::fs::read_dir(base)
        .map(|rd| {
            rd.flatten()
                .filter(|e| !e.file_name().to_string_lossy().starts_with('.') && e.path().join("rekordbox").is_dir())
                .map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), e.file_name().to_string_lossy().into_owned()))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v.into_iter().rev().map(|(_, n)| n).collect()
}

/// where copies of the stick's Engine DJ library are kept (see `enginestick`): beside its
/// rekordbox backups, never listed with them (no rekordbox folder in it)
pub(crate) fn engine_backups(stick: &str) -> Result<std::path::PathBuf, String> {
    match stick_id(stick, true)? {
        Some(id) => Ok(Path::new(&backups_base(&id)).join("engine")),
        None => Err("dubplate couldn't give the stick a name to keep it under".into()),
    }
}

/// the stick's backups, newest first
pub fn list_backups(stick: &str) -> Vec<String> {
    match stick_id(stick, false) {
        Ok(Some(id)) => backups_in(&backups_base(&id)),
        _ => Vec::new(),
    }
}

/// does the stick have a rekordbox library?
pub fn has_library(stick: &str) -> bool {
    let db = rbl_export::export_root(Path::new(stick)).join("rekordbox");
    db.join("export.pdb").is_file() || db.join("exportLibrary.db").is_file()
}

fn valid_name(which: &str) -> bool {
    !which.is_empty() && !which.starts_with('.') && !which.contains(['/', '\\', ':']) && !which.contains("..")
}

#[derive(Serialize, Clone, Default, Debug)]
pub struct Restored {
    /// the backup of what the stick held just before
    pub backup: Option<String>,
    /// songs the restored playlists list that a later export took off the stick
    pub missing: Vec<String>,
    /// something didn't go as it should
    pub problem: Option<String>,
    /// songs left on the stick that no playlist lists now (what the undone export copied)
    pub unlisted: Vec<String>,
    pub unlisted_bytes: u64,
    /// where "Restore anyway" put the cut-off export (on the stick)
    pub set_aside: Option<String>,
}

/// a rename on the stick, on the device before this returns
pub(crate) fn durable_rename(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)?;
    // the moved file or folder itself too: on FAT32 (Linux) its new entry reads as empty until then
    paths::sync_path(to)?;
    for d in [to.parent(), from.parent()].into_iter().flatten() {
        rbl_core::durable::sync_dir(d)?;
    }
    Ok(())
}

/// an empty marker file on the stick, on the device before this returns
fn durable_mark(path: &Path) -> std::io::Result<()> {
    rbl_core::durable::write(path, b"")
}

/// remove finished restores' leftovers (`restore-done-*`); one that can't go yet is left for
/// next time (a fresh name is used each time, so it never blocks a restore)
fn clear_done(stick: &str, own: &Path) {
    for e in std::fs::read_dir(own).into_iter().flatten().flatten() {
        if !e.file_name().to_string_lossy().starts_with("restore-done") {
            continue;
        }
        // rbxport's safekeeping that couldn't be moved back last time goes back first
        let root_name = std::fs::read_to_string(e.path().join("root")).unwrap_or_default();
        let root_name = if root_name.trim() == ".PIONEER" { ".PIONEER" } else { "PIONEER" };
        let rbx = Path::new(stick).join(root_name).join("rbxport");
        let mut kept = true;
        for k in std::fs::read_dir(e.path().join("old-rbxport")).into_iter().flatten().flatten() {
            if rbxport_keep("rbxport", &k.file_name()) {
                let name = k.file_name().to_string_lossy().into_owned();
                let mut to = rbx.join(&name);
                let mut n = 2;
                while to.exists() {
                    to = rbx.join(format!("{name}-{n}")); // never over one that's there
                    n += 1;
                }
                let moved = rbl_core::durable::create_dir_all(&rbx).and_then(|()| durable_rename(&k.path(), &to)).is_ok();
                kept &= moved;
            }
        }
        if kept {
            let _ = rbl_core::durable::remove_tree(&e.path());
        }
    }
}

/// A restore cut off (dubplate stopped, the stick pulled) in the middle of swapping the library
/// puts back the library it was replacing. A restore whose swap had finished stands (its work
/// folder was renamed to `restore-done-*` in one step), and only the leftovers are cleared away.
/// Whatever is in the library's place and isn't exactly the backup's copy (say rekordbox wrote
/// the stick since) is backed up before it's set aside. Fails - and nothing else may then touch
/// the stick - if the library can't be put back.
fn recover(stick: &str) -> Result<(), String> {
    let own = own_dir(stick);
    let work = own.join("restore");
    if !work.is_dir() {
        return Ok(());
    }
    let root_name = std::fs::read_to_string(work.join("root")).unwrap_or_default();
    let root_name = match root_name.trim() {
        n @ (".PIONEER" | "PIONEER") => n.to_string(),
        _ => "PIONEER".to_string(),
    };
    let root = Path::new(stick).join(&root_name);
    let was_restoring = std::fs::read_to_string(work.join("backup")).ok().map(|s| s.trim().to_string());
    let backup_copy = was_restoring
        .filter(|b| valid_name(b))
        .and_then(|b| stick_id(stick, false).ok().flatten().map(|id| Path::new(&backups_base(&id)).join(b)));
    let fail = |e: String| format!("a restore of this stick was cut off, and its library couldn't be put back ({e}). It's kept in {} on the stick.", work.display());
    let _rbx = rbx_lock(stick, true)?;
    let set_aside: Vec<&str> = LIBRARY_DIRS
        .iter()
        .copied()
        .filter(|d| (work.join(format!("old-{d}")).is_dir() || work.join(format!("added-{d}")).exists()) && root.join(d).exists())
        .collect();
    // keep a copy of anything that's about to be set aside unless it's just the backup's copy
    let all_backup = set_aside
        .iter()
        .all(|d| backup_copy.as_ref().is_some_and(|b| b.join(d).is_dir() && same_library_dir(d, &b.join(d), &root.join(d))));
    if !set_aside.is_empty() && !all_backup && backup_locked(stick).map_err(fail)?.is_some() {
        drop_partials(stick);
    }
    for d in LIBRARY_DIRS {
        let old = work.join(format!("old-{d}"));
        if !old.is_dir() && !work.join(format!("added-{d}")).exists() {
            continue;
        }
        let back = || -> std::io::Result<()> {
            if root.join(d).exists() {
                let half = work.join(format!("half-{d}"));
                if half.exists() {
                    rbl_core::durable::remove_tree(&half)?;
                }
                durable_rename(&root.join(d), &half)?;
            }
            if old.is_dir() {
                durable_rename(&old, &root.join(d))?;
            }
            Ok(())
        };
        back().map_err(|e| fail(e.to_string()))?;
    }
    let _ = rbl_core::durable::remove_tree(&work);
    Ok(())
}

/// "message." - one full stop, whatever the message ended with
pub fn sentence(s: &str) -> String {
    format!("{}.", s.trim_end().trim_end_matches('.'))
}

/// how to repair a stick the computer stopped writing to
const REPAIR: &str =
    "Windows: the drive's Properties → Tools → Check; Mac: Disk Utility → First Aid; Linux: Disks → Repair Filesystem";

/// How a message for a stick with a cut-off export that rbxport can't settle starts; the page
/// offers "Restore anyway" on it
pub const STUCK: &str = "This stick has an export that was cut off and can't be finished or undone by itself";

/// what the stick panel says about a read-only stick
pub fn read_only_text() -> String {
    format!(
        "The stick is read-only. If it has a write-protect switch, slide it off; if not, your computer found \
         damage on it and stopped writing to it: repair it ({REPAIR}), then plug it back in."
    )
}

/// A stick or drive error in plain words, when it's one of the common ones: pulled out,
/// read-only, full, not allowed, a library that can't be read, a cut-off export. Raw text in
/// (os errors, rbxport's words); already plain text gives None.
pub fn plain_error(raw: &str) -> Option<String> {
    static OS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"\(os error (\d+)\)").unwrap());
    let codes: Vec<i32> = OS.captures_iter(raw).filter_map(|c| c[1].parse().ok()).collect();
    // the same number means different things on Windows (5 = access denied there, I/O error elsewhere)
    let code = |unix: &[i32], win: &[i32]| codes.iter().any(|c| if cfg!(windows) { win.contains(c) } else { unix.contains(c) });
    let has = |s: &str| raw.contains(s);
    if code(&[30], &[19]) || has("Read-only file system") {
        return Some(read_only_text());
    }
    if code(&[28], &[39, 112]) || has("No space left") {
        return Some("The stick is full.".into());
    }
    if code(&[5, 6, 19], &[21, 55, 483, 1117, 1167]) || has("device went away") || has("Input/output error") {
        return Some("The stick stopped answering - was it pulled out? Plug it back in and try again.".into());
    }
    if has("couldn't be settled") || has("Publication target appeared") || has("recovery data was retained") {
        return Some(format!(
            "{STUCK}. Repair the stick first ({REPAIR}), then try again; if it still says this, put back a backup of \
             its library (Backups of this stick's library → Restore → Restore anyway)."
        ));
    }
    if has("DeviceSQL") || has("Cannot read Device Library") {
        return Some(
            "The stick's library can't be read - it was probably pulled out during an export. Put back a backup of \
             its library (Backups of this stick's library → Restore), or format the stick and export again."
                .into(),
        );
    }
    if code(&[1, 13], &[5]) {
        return Some("dubplate isn't allowed to write there.".into());
    }
    None
}

/// [`plain_error`], or else rbxport's words without its jargon (byte counts made sizes)
pub fn plain_or_cleaned(raw: &str) -> String {
    if let Some(p) = plain_error(raw) {
        return p;
    }
    static BYTES: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(\d{6,}) bytes").unwrap());
    let s = raw.replace("USB sync conflict: ", "").replace("Publication failed: ", "");
    let s = s.split("; recovery required").next().unwrap_or_default();
    BYTES.replace_all(s, |c: &regex::Captures| paths::human(c[1].parse().unwrap_or(0))).into_owned()
}

/// The least room `songs` can take on the stick, to say early when they clearly won't fit:
/// songs already in its Contents folder (a file of the same size) count nothing, one made into
/// MP3 a fifth of its size (less than any MP3 made from it), any other its size (made into
/// AIFF or WAV it only grows).
pub fn least_space(stick: &str, songs: &[Song], to_mp3: bool) -> u64 {
    let have: std::collections::HashSet<u64> =
        walk(&Path::new(stick).join("Contents")).iter().filter_map(|f| f.metadata().ok()).map(|m| m.len()).collect();
    songs
        .iter()
        .map(|s| std::fs::metadata(&s.path).map(|m| m.len()).unwrap_or(0))
        .map(|n| if have.contains(&n) { 0 } else if to_mp3 { n / 5 } else { n })
        .sum()
}

/// Songs in the stick's Contents folder that no song of its rekordbox library is: (path from
/// the stick's top, bytes). What an undone export copied stays on the stick, listed nowhere.
pub fn unlisted_songs(stick: &str) -> Result<Vec<(String, u64)>, String> {
    let listed = crate::sticks::track_files(stick)?;
    let root = Path::new(stick);
    let (mut v, mut matched) = (Vec::new(), 0);
    for f in walk(&root.join("Contents")).into_iter().filter(|f| paths::is_audio(&f.to_string_lossy())) {
        let Ok(rel) = f.strip_prefix(root) else { continue };
        if listed.contains(&crate::sticks::track_key(&rel.to_string_lossy())) {
            matched += 1;
        } else {
            v.push((rel.to_string_lossy().replace('\\', "/"), f.metadata().map(|m| m.len()).unwrap_or(0)));
        }
    }
    // the library lists songs but none of them matches a file: names read some other way than
    // expected, so nothing can be told apart (and nothing may be removed)
    if matched == 0 && !listed.is_empty() && !v.is_empty() {
        return Err("couldn't match the songs on the stick to its library".into());
    }
    v.sort();
    Ok(v)
}

/// Take the songs no playlist lists off the stick (after a restore), with their analysis files.
/// Only when its library is settled and its Engine DJ library, if any, is dubplate's (made from
/// the rekordbox one). -> (songs removed, bytes of songs)
pub fn remove_unlisted(stick: &str, library: &[String]) -> Result<(usize, u64), String> {
    not_the_library(stick, library)?;
    if !paths::isdir(stick) {
        return Err(format!("{stick} isn't there (is the stick plugged in?)"));
    }
    if matches!(crate::enginestick::on_stick(stick), crate::enginestick::OnStick::Other) {
        return Err("The stick has an Engine DJ library another program made, which may list these songs: they're left.".into());
    }
    let _lock = lock_stick(stick)?;
    settle(stick)?;
    let _rbx = rbx_lock(stick, true)?;
    let (mut n, mut bytes) = (0, 0);
    let songs = unlisted_songs(stick)?;
    for (rel, size) in &songs {
        std::fs::remove_file(Path::new(stick).join(rel)).map_err(|e| plain_or_cleaned(&format!("couldn't remove {rel} ({e})")))?;
        (n, bytes) = (n + 1, bytes + size);
    }
    let root = rbl_export::export_root(Path::new(stick));
    let root = root.file_name().map_or_else(|| "PIONEER".into(), |r| r.to_string_lossy().into_owned());
    let removed: Vec<String> = songs.into_iter().map(|s| s.0).collect();
    remove_analysis_of(stick, &root, &removed, &crate::sticks::analysis_files(stick)?)?;
    paths::sync_drive(Path::new(stick)).map_err(|e| plain_or_cleaned(&format!("couldn't finish ({e})")))?;
    Ok((n, bytes))
}

/// Where a song's analysis goes on a stick: a folder named from a hash of the song's path there
/// ("/Contents/…"), as the CDJ-3000 firmware works it out (rbl-export's `analysis_directory`).
/// `root`: "PIONEER" or ".PIONEER".
fn analysis_dir(audio: &str, root: &str) -> String {
    let hash = audio
        .encode_utf16()
        .take_while(|c| *c != 0)
        .fold(0_u32, |h, c| h.wrapping_mul(0x34f5_501d).wrapping_add(u32::from(c) * 0x93b6))
        % 0x0003_0d43;
    let shard = [0, 2, 6, 7, 9, 13, 16].iter().enumerate().fold(0_u32, |shard, (i, bit)| shard | ((hash >> bit) & 1) << i);
    format!("/{root}/USBANLZ/P{shard:03X}/{hash:08X}")
}

/// The analysis files of songs taken off the stick (`removed`: "Contents/…") that no song in
/// its library uses (`used`: [`crate::sticks::analysis_files`]). Two songs can share a folder,
/// each with its own ANLZnnnn files, so a file a listed song points to stays. A folder left
/// empty goes too. -> bytes freed
fn remove_analysis_of(stick: &str, root: &str, removed: &[String], used: &std::collections::HashSet<String>) -> Result<u64, String> {
    let mut bytes = 0;
    for rel in removed {
        let at = analysis_dir(&format!("/{rel}"), root);
        let at = at.trim_start_matches('/');
        let dir = Path::new(stick).join(at);
        let Ok(files) = std::fs::read_dir(&dir) else { continue };
        for f in files.flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            let stem = name.split('.').next().unwrap_or_default();
            let b = stem.as_bytes();
            let slot = b.len() == 8 && b[..4].eq_ignore_ascii_case(b"ANLZ") && b[4..].iter().all(u8::is_ascii_digit);
            if !slot || used.contains(&format!("{at}/{stem}").to_lowercase()) || !f.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let size = f.metadata().map_or(0, |m| m.len());
            std::fs::remove_file(f.path()).map_err(|e| plain_or_cleaned(&format!("couldn't remove {at}/{name} ({e})")))?;
            bytes += size;
        }
        // only an empty folder can be removed: the song's, then the one it's in
        if std::fs::remove_dir(&dir).is_ok() {
            if let Some(up) = dir.parent() {
                let _ = std::fs::remove_dir(up);
            }
        }
    }
    Ok(bytes)
}

/// "Restore anyway": the cut-off export rbxport can't settle goes into dubplate's folder on the
/// stick, so a backup can go back. Moved, not deleted: on a stick pulled out midway its files
/// may share space with the library's until the stick is repaired.
fn set_aside_unfinished(stick: &str) -> Result<String, String> {
    let _rbx = rbx_lock(stick, true)?;
    let own = own_dir(stick);
    let to = own.join(format!("set-aside-{}", chrono::Local::now().format("%Y-%m-%d %H.%M.%S")));
    rbl_core::durable::create_dir_all(&own)
        .and_then(|()| durable_rename(&Path::new(stick).join(".rbxport-publication"), &to))
        .map_err(|e| plain_or_cleaned(&format!("couldn't set the cut-off export aside ({e})")))?;
    Ok(to.strip_prefix(stick).unwrap_or(&to).to_string_lossy().into_owned())
}

/// Put a backup of the stick's library back (what it holds now is backed up first). The music
/// on the stick is left alone. The backup is copied onto the stick first and swapped in with
/// renames, so a stick pulled out midway keeps a whole library.
pub fn restore(stick: &str, which: &str, library: &[String]) -> Result<Restored, String> {
    restore_with(stick, which, library, false)
}

/// [`restore`]; `anyway`: a cut-off export that can't be settled is set aside first (the
/// page's "Restore anyway")
pub fn restore_with(stick: &str, which: &str, library: &[String], anyway: bool) -> Result<Restored, String> {
    not_the_library(stick, library)?;
    if !valid_name(which) {
        return Err("no such backup".into());
    }
    if !paths::isdir(stick) {
        return Err(format!("{stick} isn't there (is the stick plugged in?)"));
    }
    let Some(id) = stick_id(stick, false)? else {
        return Err("dubplate has no backups of this stick (is it the right stick?)".into());
    };
    let from = Path::new(&backups_base(&id)).join(which);
    if !from.join("rekordbox").is_dir() {
        return Err(format!("this stick has no backup called {which}"));
    }
    let _lock = lock_stick(stick)?;
    let mut set_aside = None;
    if let Err(e) = settle(stick) {
        if !(anyway && e.starts_with(STUCK)) {
            return Err(e);
        }
        set_aside = Some(set_aside_unfinished(stick)?);
    }
    // rbxport's lock from the backup of what's there now until the backup is swapped in, so no
    // rbxport export can slip in between
    let rbx = rbx_lock(stick, true)?;
    if rbl_export::recovery_pending(Path::new(stick)) {
        return Err("An export to this stick started meanwhile; try again when it's done.".into());
    }
    let before = backup_locked(stick)?;
    let unused = |b: &Option<String>| {
        if let Some(b) = b {
            discard_backup(stick, b);
        }
    };
    let root_name = rbl_export::export_root_name(Path::new(stick)).unwrap_or("PIONEER");
    let root = Path::new(stick).join(root_name);
    let own = own_dir(stick);
    let work = own.join("restore");
    let staged = |d: &str| work.join(format!("new-{d}"));
    let old = |d: &str| work.join(format!("old-{d}"));
    // 1. copy the backup onto the stick, beside the library
    let staging = (|| -> std::io::Result<()> {
        let _ = rbl_core::durable::remove_tree(&work);
        rbl_core::durable::create_dir_all(&work)?;
        rbl_core::durable::write(&work.join("root"), root_name.as_bytes())?;
        rbl_core::durable::write(&work.join("backup"), which.as_bytes())?;
        for d in LIBRARY_DIRS {
            if from.join(d).is_dir() {
                copy_library_dir(d, &from.join(d), &staged(d), true)?;
            }
        }
        Ok(())
    })();
    if let Err(e) = staging {
        let _ = rbl_core::durable::remove_tree(&work);
        unused(&before);
        return Err(format!("couldn't put the backup back ({e}); the stick wasn't changed"));
    }
    // 2. swap: the library out of the way, the backup in
    let mut done: Vec<(std::path::PathBuf, std::path::PathBuf)> = Vec::new();
    let finished = own.join(format!("restore-done-{}", std::process::id() as u128 * 1_000_000 + std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros() % 1_000_000)));
    let mut swap = || -> std::io::Result<()> {
        rbl_core::durable::create_dir_all(&root)?;
        for d in LIBRARY_DIRS {
            if root.join(d).exists() {
                durable_rename(&root.join(d), &old(d))?;
                done.push((old(d), root.join(d)));
            }
            if staged(d).is_dir() {
                if !old(d).exists() {
                    durable_mark(&work.join(format!("added-{d}")))?; // so `recover` can undo it
                }
                durable_rename(&staged(d), &root.join(d))?;
                done.push((root.join(d), staged(d)));
            }
        }
        // the restore stands from here on: one rename marks it finished
        durable_rename(&work, &finished)
    };
    if let Err(e) = swap() {
        let undone = done.iter().rev().all(|(now, was)| durable_rename(now, was).is_ok());
        drop(rbx);
        if undone {
            let _ = rbl_core::durable::remove_tree(&work);
            unused(&before);
            return Err(format!("couldn't put the backup back ({e}); the stick wasn't changed"));
        }
        // leave the work folder: the next run puts the parked library back (`recover`)
        return Err(format!("couldn't put the backup back ({e}). Run the restore (or an export) again with the stick plugged in to finish putting the stick right."));
    }
    // 3. rbxport's own safekeeping from the library just replaced stays on the stick
    let mut problem = None;
    let mut carried = true;
    if let Ok(rd) = std::fs::read_dir(finished.join("old-rbxport")) {
        for e in rd.flatten() {
            if rbxport_keep("rbxport", &e.file_name()) {
                let to = root.join("rbxport").join(e.file_name());
                let ok = rbl_core::durable::create_dir_all(root.join("rbxport")).and_then(|()| durable_rename(&e.path(), &to));
                if ok.is_err() {
                    carried = false;
                }
            }
        }
    }
    if carried {
        let _ = rbl_core::durable::remove_tree(&finished);
    } else {
        problem = Some(format!("rbxport's recovery files from the old library couldn't be moved back; they're in {}", finished.display()));
    }
    drop(rbx);
    if before.is_some() {
        drop_partials(stick);
    }
    // 4. check: the stick's databases are now byte for byte the backup's
    if problem.is_none() && !library_is(&root, &from) {
        problem = Some("what's on the stick now doesn't match the backup".into());
    }
    // songs a later export removed can't come back from a backup of the library
    let missing = rbl_export::verify(Path::new(stick)).map(|v| v.missing_audio).unwrap_or_default();
    // an Engine DJ library dubplate made on the stick lists the restored playlists too
    if let Err(e) = crate::enginestick::keep_in_step(stick, "") {
        problem.get_or_insert(format!("the stick's Engine DJ library couldn't be made to match ({e})"));
    }
    // all of it on the stick before it says done (FAT32 on Linux: see sync_drive)
    if let Err(e) = paths::sync_drive(Path::new(stick)) {
        problem = Some(format!("couldn't finish writing to the stick - was it pulled out? ({e}) Plug it back in and restore again."));
    }
    let unlisted = unlisted_songs(stick).unwrap_or_default();
    Ok(Restored {
        backup: before,
        missing,
        problem: problem.map(|p| plain_or_cleaned(&p)),
        unlisted_bytes: unlisted.iter().map(|u| u.1).sum(),
        unlisted: unlisted.into_iter().map(|u| u.0).collect(),
        set_aside,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_files_are_analysed_one_at_a_time() {
        assert!(!long_file(Some(44_100 * 60 * 6), 40 << 20), "a 6-minute song runs beside others");
        assert!(long_file(Some(44_100 * 60 * 84), 570 << 20), "an 84-minute mix waits its turn");
        assert!(long_file(Some(96_000 * 60 * 12), 200 << 20), "so does 12 minutes at 96 kHz");
        assert!(!long_file(None, 30 << 20) && long_file(None, 300 << 20), "no length given: by size");
    }

    /// The proof for the MP3 lead (`DUBPLATE_PROOF_MIXXX=path/to/mixxxdb.sqlite cargo test
    /// --release mp3_lead_proof -- --ignored --nocapture`): for MP3s Mixxx has a grid for, the gap
    /// between Mixxx's grid and the stick analyser's beats (rekordbox's timeline), with the
    /// file's lead. One line per song: lead_frames rate gap_ms bpm path.
    #[test]
    #[ignore]
    fn mp3_lead_proof() {
        let Ok(db) = std::env::var("DUBPLATE_PROOF_MIXXX") else { return };
        let per_class: usize = std::env::var("DUBPLATE_PROOF_N").ok().and_then(|n| n.parse().ok()).unwrap_or(80);
        let nml = crate::mixxx::load(&db).unwrap();
        let mut by_lead: std::collections::BTreeMap<i64, Vec<(String, f64, f64)>> = Default::default();
        for e in nml.entries.values() {
            let (Some(bpm), Some(anchor)) = (e.bpm, e.grid_ms) else { continue };
            if !e.path.to_ascii_lowercase().ends_with(".mp3") {
                continue;
            }
            let Ok(mut f) = std::fs::File::open(&e.path) else { continue };
            let lead = rbl_core::mpeg::rekordbox_lead_frames(&mut f);
            let class = by_lead.entry(lead).or_default();
            if class.len() < per_class {
                class.push((e.path.clone(), bpm, anchor));
            }
        }
        let jobs: Vec<(i64, String, f64, f64)> =
            by_lead.into_iter().flat_map(|(l, v)| v.into_iter().map(move |(p, b, a)| (l, p, b, a))).collect();
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..analysis_workers() {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let Some((lead, path, bpm, anchor)) = jobs.get(i) else { break };
                    let Ok(rate) = rbl_audio::MonoStream::open(Path::new(path)).map(|s| s.sample_rate()) else { continue };
                    let Ok((a, _, _)) = analyse_file(Path::new(path), crate::analysis::DEFAULT_RANGE) else { continue };
                    if (a.tempo.bpm - bpm).abs() / bpm > 0.01 {
                        continue; // a different tempo: the phase means nothing
                    }
                    let period = 60_000.0 / bpm;
                    let mut gaps: Vec<f64> = a
                        .tempo
                        .beats
                        .iter()
                        .take(64)
                        .map(|b| {
                            let d = (f64::from(b.time_ms) - anchor).rem_euclid(period);
                            if d > period / 2.0 { d - period } else { d }
                        })
                        .collect();
                    if gaps.is_empty() {
                        continue;
                    }
                    gaps.sort_by(f64::total_cmp);
                    println!("PROOF {lead} {rate} {:.1} {bpm:.2} {path}", gaps[gaps.len() / 2]);
                });
            }
        });
    }

    /// a click track: a short burst every beat at `bpm`, as a WAV file
    pub fn click_wav(path: &str, bpm: f64, seconds: u32) {
        let rate = 44100u32;
        let n = rate * seconds;
        let beat = (60.0 / bpm * f64::from(rate)) as u32;
        let mut data = Vec::with_capacity(n as usize * 2);
        for i in 0..n {
            let s: i16 = if i % beat < 400 { if (i / 20) % 2 == 0 { 20000 } else { -20000 } } else { 0 };
            data.extend_from_slice(&s.to_le_bytes());
        }
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes()); // PCM
        w.extend_from_slice(&1u16.to_le_bytes()); // mono
        w.extend_from_slice(&rate.to_le_bytes());
        w.extend_from_slice(&(rate * 2).to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(data.len() as u32).to_le_bytes());
        w.extend_from_slice(&data);
        std::fs::write(path, w).unwrap();
    }

    fn walk_files(d: &Path) -> Vec<std::path::PathBuf> {
        let mut v = Vec::new();
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.path().is_dir() { v.extend(walk_files(&e.path())) } else { v.push(e.path()) }
        }
        v
    }

    fn setup(tmp: &Path) -> Vec<Song> {
        std::env::set_var("LOCALAPPDATA", tmp.join("app"));
        let src = tmp.join("src");
        std::fs::create_dir_all(&src).unwrap();
        [(120.0, "First"), (128.0, "Second"), (100.0, "Third")]
            .iter()
            .map(|(bpm, t)| {
                let p = src.join(format!("Artist - {t}.wav")).to_string_lossy().into_owned();
                click_wav(&p, *bpm, 20);
                Song { path: p, artist: "Artist".into(), title: t.to_string(), album: String::new() }
            })
            .collect()
    }

    #[test]
    fn the_song_map_gives_memory_cues_after_the_downbeat_one() {
        // beat from bar 1, a break at bar 17, the drop at 25, the beat ending at bar 41 (2 s a bar)
        let map = crate::songmap::Map::from_parts(0.0, 2.0, vec![[16, 1, 9], [8, 0, 4], [16, 1, 9], [4, 0, 2]]);
        let t = SourceTrack { duration_sec: 88, cues: Some(vec![rbl_anlz::cues::ExportCue { kind: 0, time_ms: 20, ..Default::default() }]), ..Default::default() };
        let cues = map_cues_for(&t, Some(map.clone())).unwrap();
        let got: Vec<(u32, u8, &str)> = cues.iter().map(|c| (c.time_ms, c.color_id, c.comment.as_str())).collect();
        // (the beat coming in is the downbeat cue already there)
        assert_eq!(got, [(32_000, 7, "Break"), (48_000, 2, "Main drop"), (80_000, 3, "Beat ends")]);
        assert!(cues.iter().all(|c| c.kind == 0 && c.loop_time_ms.is_none()));
        // a song shorter than its map (another edit): none past its end
        let short = SourceTrack { duration_sec: 40, ..Default::default() };
        assert_eq!(map_cues_for(&short, Some(map)).unwrap().iter().map(|c| c.time_ms).collect::<Vec<_>>(), [0, 32_000]);
        // no map: none
        assert!(map_cues_for(&SourceTrack::default(), None).is_none());
    }

    #[test]
    fn puppi3s_results_fill_in_what_no_dj_app_has() {
        let hers = crate::puppi3data::Song { genre: "Psytrance; Techno".into(), color: 1, hype: Some(8), ..Default::default() };
        let mut t = SourceTrack { comment: "from the label".into(), ..Default::default() };
        assert!(with_puppi3(&mut t, None, Some(&hers)));
        assert_eq!((t.color_id, t.genre.as_str(), t.comment.as_str()), (crate::traktor::rekordbox_color(1), "Psytrance", "from the label · Hype 8"), "one genre a song");
        // the file's genre stays; the DJ app's colour and hype win
        let app = crate::traktor::Entry { color: 5, comment: "Hype 3".into(), ..Default::default() };
        let mut t = SourceTrack { genre: "Goa".into(), comment: "Hype 3".into(), color_id: crate::traktor::rekordbox_color(5), ..Default::default() };
        assert!(!with_puppi3(&mut t, Some(&app), Some(&hers)));
        assert_eq!((t.color_id, t.genre.as_str(), t.comment.as_str()), (crate::traktor::rekordbox_color(5), "Goa", "Hype 3"));
        assert!(!with_puppi3(&mut SourceTrack::default(), None, None));
    }

    #[test]
    fn traktor_cues_stay_inside_the_song() {
        use crate::traktor::{Cue, Entry};
        let cue = |start: f64, len: f64, kind: u8, hot: Option<u8>| Cue { name: String::new(), kind, start_ms: start, len_ms: len, hotcue: hot, color: None };
        let e = Entry {
            key: Some("Am".into()),
            cues: vec![cue(5000.0, 0.0, 0, Some(0)), cue(99_000.0, 0.0, 0, Some(1)), cue(8000.0, 5000.0, 5, None), cue(1e300, 0.0, 0, None)],
            ..Default::default()
        };
        let t = with_traktor(SourceTrack { duration_sec: 10, ..Default::default() }, Some(&e));
        let cues = t.cues.unwrap();
        assert_eq!(cues.iter().map(|c| (c.kind, c.time_ms, c.loop_time_ms)).collect::<Vec<_>>(), [(1, 5000, None), (0, 8000, Some(11_000))]);
        assert_eq!(t.key, "Am");
    }

    /// a click every beat at `bpm` from `first_ms` in, as a 32-bit float WAV at 44.1 kHz (one the
    /// decks don't play, so the stick gets it converted)
    fn float_clicks(path: &Path, bpm: f64, first_ms: f64, seconds: u32) {
        let rate = 44_100u32;
        let (first, beat) = ((first_ms * 44.1) as u32, (60.0 / bpm * f64::from(rate)) as u32);
        let data: Vec<u8> = (0..rate * seconds)
            .map(|i| if i >= first && (i - first) % beat < 400 { if (i / 20) % 2 == 0 { 0.6f32 } else { -0.6 } } else { 0.0 })
            .flat_map(f32::to_le_bytes)
            .collect();
        let mut w = b"RIFF".to_vec();
        w.extend((36 + data.len() as u32).to_le_bytes());
        w.extend(b"WAVEfmt ");
        for (v, n) in [(16u32, 4), (3, 2), (1, 2), (rate, 4), (rate * 4, 4), (4, 2), (32, 2)] {
            w.extend(&v.to_le_bytes()[..n]);
        }
        w.extend(b"data");
        w.extend((data.len() as u32).to_le_bytes());
        w.extend(data);
        std::fs::write(path, w).unwrap();
    }

    /// where each click starts in a file, in ms on the decks' timeline (rbxport decodes as they play)
    fn clicks_ms(path: &Path) -> Vec<f64> {
        let mut s = rbl_audio::MonoStream::open(path).unwrap();
        let rate = f64::from(s.sample_rate());
        let mut all = Vec::new();
        while let Some((chunk, _)) = s.next_frames() {
            all.extend_from_slice(chunk);
        }
        let mut out = Vec::new();
        let mut quiet_from = 0;
        for (i, x) in all.iter().enumerate() {
            if i >= quiet_from && x.abs() > 0.25 {
                out.push(i as f64 * 1000.0 / rate);
                quiet_from = i + (rate / 10.0) as usize;
            }
        }
        out
    }

    /// how far each click is from the nearest beat of the song's analysis, in ms
    fn grid_errors(t: &SourceTrack, clicks: &[f64]) -> Vec<f64> {
        let dat = &t.analysis.iter().find(|(e, _)| e == "DAT").unwrap().1;
        let beats: Vec<f64> = rbl_anlz::parse(dat).unwrap().beat_grid().unwrap().iter().map(|b| f64::from(b.time_ms)).collect();
        assert!(beats.len() > 10 && clicks.len() > 10, "{} beats, {} clicks", beats.len(), clicks.len());
        clicks.iter().map(|c| beats.iter().map(|b| b - c).min_by(|a, b| a.abs().total_cmp(&b.abs())).unwrap()).collect()
    }

    fn median(mut v: Vec<f64>) -> f64 {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    }

    #[test]
    fn a_converted_song_keeps_its_grid_and_cues_on_its_audio() {
        use crate::traktor::{Cue, Entry};
        use rbl_audio::compatibility::Format;
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path().join("app"));
        let src = tmp.path().join("Artist - Clicks.wav");
        float_clicks(&src, 120.0, 300.0, 20);
        let song = |p: &Path| Song { path: p.to_string_lossy().into_owned(), artist: "Artist".into(), title: "Clicks".into(), album: String::new() };
        let cache = rbl_export::cache::PreparationCache::new(tmp.path().join("converted"));
        let stick_file = |src: &Path, f: Format| cache.with_converted(src, f, &mut |_, _| {}, &|| false, |p, _, reused| Ok((p.to_path_buf(), reused))).unwrap();
        // Traktor's grid and a hot cue on the song's own clicks (beat 1 at 300 ms, a click every 500)
        let hot = |ms: f64| Cue { name: String::new(), kind: 0, start_ms: ms, len_ms: 0.0, hotcue: Some(0), color: None };
        let traktor = |grid: f64, cue: f64| Entry { bpm: Some(120.0), grid_ms: Some(grid), cues: vec![hot(cue)], ..Default::default() };

        // FLAC-like (PCM) -> MP3: the MP3 plays 51 ms later on the decks, its grid and cue with it
        let t = prepare(&song(&src), Some(&traktor(300.0, 2300.0)), Some((Format::Mp3, &cache)), Tempo::default()).unwrap();
        let (mp3, reused) = stick_file(&src, Format::Mp3);
        assert!(reused, "converted once, for the analysis, and the stick takes that file");
        assert!((crate::mp3::deck_lead_ms(&mp3) - 2257.0 / 44.1).abs() < 0.01, "{}", crate::mp3::deck_lead_ms(&mp3));
        let clicks = clicks_ms(&mp3);
        assert!((clicks[0] - 300.0 - 51.2).abs() < 2.0, "the MP3's first click at {}", clicks[0]);
        let errors = grid_errors(&t, &clicks);
        assert!(errors.iter().all(|e| e.abs() <= 2.0), "Traktor's grid against the stick's clicks: {errors:?}");
        let cue = t.cues.as_ref().unwrap()[0].time_ms;
        assert!((f64::from(cue) - clicks[4]).abs() <= 2.0, "cue {cue}, click {}", clicks[4]);
        // the analyser's own grid sits on the stick's clicks as it does on the song's
        let own = median(grid_errors(&prepare(&song(&src), None, None, Tempo::default()).unwrap(), &clicks_ms(&src)));
        let stick = median(grid_errors(&prepare(&song(&src), None, Some((Format::Mp3, &cache)), Tempo::default()).unwrap(), &clicks));
        assert!((stick - own).abs() <= 2.0, "analysed grid: {own} ms from the song's clicks, {stick} from the stick's");
        // saved: the same again without converting or analysing
        let again = prepare(&song(&src), Some(&traktor(300.0, 2300.0)), Some((Format::Mp3, &cache)), Tempo::default()).unwrap();
        assert_eq!((again.analysis, again.cues), (t.analysis, t.cues));

        // an MP3 the decks don't play (22.05 kHz) -> AIFF: the AIFF starts earlier than the MP3
        let Some(low) = ffmpeg_song(&tmp.path().join("low.mp3"), &["-i", &src.to_string_lossy(), "-map", "1:a", "-ar", "22050", "-c:a", "libmp3lame", "-b:a", "128k"]) else {
            eprintln!("no ffmpeg: the MP3 -> AIFF half is skipped");
            return;
        };
        let low = Path::new(&low);
        let first = clicks_ms(low)[0]; // Traktor's times, on the MP3's deck timeline
        let t = prepare(&song(low), Some(&traktor(first, first + 2000.0)), Some((Format::Aiff, &cache)), Tempo::default()).unwrap();
        let clicks = clicks_ms(&stick_file(low, Format::Aiff).0);
        assert!(clicks[0] < first - 40.0, "the AIFF's first click at {}, the MP3's at {first}", clicks[0]);
        let errors = grid_errors(&t, &clicks);
        assert!(errors.iter().all(|e| e.abs() <= 2.0), "Traktor's grid against the AIFF's clicks: {errors:?}");
        let cue = t.cues.as_ref().unwrap()[0].time_ms;
        assert!((f64::from(cue) - clicks[4]).abs() <= 2.0, "cue {cue}, click {}", clicks[4]);
    }

    #[test]
    fn every_genre_field_is_read() {
        use lofty::prelude::*;
        use lofty::tag::{ItemValue, Tag, TagItem, TagType};
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("two genres.wav");
        click_wav(p.to_str().unwrap(), 120.0, 1);
        let mut tag = Tag::new(TagType::Id3v2);
        tag.set_title("Spitfire".into());
        for g in ["Electronic", "Psytrance", "Electronic"] {
            tag.push_unchecked(TagItem::new(ItemKey::Genre, ItemValue::Text(g.into())));
        }
        tag.save_to_path(&p, lofty::config::WriteOptions::default()).unwrap();
        let t = read_tags(p.to_str().unwrap());
        assert_eq!(t.title, "Spitfire");
        assert_eq!(t.genre, "Electronic", "sticks keep one genre a song");
        let keys: Vec<String> = t.genres.split([';', '\0']).map(str::to_string).collect();
        assert_eq!(keys, ["Electronic", "Psytrance"], "all of them, once each: {:?}", t.genres);
    }

    #[test]
    fn the_dj_apps_colour_stars_genre_and_comment_go_on_the_stick() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let songs = setup(tmp.path());
        let song = &songs[0];
        // a Traktor collection that knows the song: red, 4 stars, a genre, puppi3's hype in the comment
        let tk = tmp.path().join("tk");
        std::fs::create_dir_all(&tk).unwrap();
        let (dir, file) = song.path.rsplit_once(['/', '\\']).unwrap();
        let kb = std::fs::metadata(&song.path).unwrap().len().div_ceil(1024);
        let loc: String = dir.trim_start_matches('/').split(['/', '\\']).map(|d| format!("/:{d}")).collect();
        std::fs::write(tk.join("collection.nml"), format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="no" ?><NML VERSION="19"><COLLECTION ENTRIES="1"><ENTRY TITLE="{}" ARTIST="Artist"><LOCATION DIR="{loc}/:" FILE="{file}" VOLUME=""></LOCATION><INFO FILESIZE="{kb}" GENRE="Techno" COMMENT="peak time · Hype 8" RANKING="204" COLOR="1"></INFO></ENTRY></COLLECTION></NML>"#,
            song.title
        )).unwrap();
        crate::discover::save_setting("traktor_folder", serde_json::Value::from(tk.to_string_lossy().into_owned()));
        crate::discover::save_setting("mixxx_folder", serde_json::Value::from("off"));
        crate::discover::save_setting("serato_folder", serde_json::Value::from("off"));
        crate::discover::save_setting("rekordbox_folder", serde_json::Value::from("off"));
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(&stick).unwrap();
        let r = export_set(&stick.to_string_lossy(), "Colours", std::slice::from_ref(song), None, &[], &|_| {}).unwrap();
        assert!(r.errors.is_empty() && r.tracks == 1, "{r:?}");
        let bytes = std::fs::read(stick.join("PIONEER/rekordbox/export.pdb")).unwrap();
        let pdb = rbl_pdb::Pdb::parse(&bytes).unwrap();
        let rows = pdb.track_rows(pdb.table(rbl_pdb::PageType::Tracks).unwrap());
        let t = &rows[0];
        assert_eq!((t.color_id, t.rating, t.comment.as_str()), (2, 4, "peak time · Hype 8"), "Traktor's red is rekordbox's red (2)");
        let genres = pdb.named_rows(pdb.table(rbl_pdb::PageType::Genres).unwrap());
        assert_eq!(genres.iter().find(|g| g.id == t.genre_id).map(|g| g.name.as_str()), Some("Techno"));
    }

    #[test]
    fn progress_counts_songs_in_every_stage() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let songs = setup(tmp.path());
        // one song older decks can't play (32 kHz): converted while the songs are analysed (the
        // analysis is of the converted file), and rbxport copies that file, not converting again
        let mut wav = std::fs::read(&songs[0].path).unwrap();
        wav[24..28].copy_from_slice(&32_000u32.to_le_bytes());
        wav[28..32].copy_from_slice(&64_000u32.to_le_bytes());
        std::fs::write(&songs[0].path, wav).unwrap();
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(&stick).unwrap();
        let seen = std::sync::Mutex::new(Vec::new());
        let r = export_set(&stick.to_string_lossy(), "Friday", &songs, Some(CompatibilityFormat::Aiff), &[], &|p| seen.lock().unwrap().push(p)).unwrap();
        let seen = seen.into_inner().unwrap();
        let n = songs.len();
        assert!(r.converted == 1 && !seen.iter().any(|p| p.stage == "converting"), "{r:?}");
        // (when it does convert, as when the converted file was cleared away meanwhile, it counts
        // milliseconds of the song: that's shown as songs)
        let ms = rbl_export::ExportProgress { stage: "converting", done: 51_234, total: 180_000, tracks_done: 1, tracks_total: 3, ..Default::default() };
        assert_eq!(songs_done(&ms), (1, 3));
        // a count is always songs of the set: never a song's milliseconds or bytes
        for p in &seen {
            assert!(p.total == 0 || (p.total == n && p.done <= n), "{p:?}");
        }
        // analysing names the song being worked on, never steps back and ends with every song
        let ana: Vec<&Progress> = seen.iter().filter(|p| p.stage == "analysing").collect();
        assert!(ana.windows(2).all(|w| w[0].done <= w[1].done), "{ana:?}");
        assert!(ana.iter().skip(1).all(|p| !p.current.is_empty()), "{ana:?}");
        assert_eq!(ana.last().map(|p| p.done), Some(n));
        // copying counts each song in turn
        let copying: Vec<usize> = seen.iter().filter(|p| p.stage == "copying").map(|p| p.done).collect();
        assert!(copying.windows(2).all(|w| w[0] <= w[1]) && copying.first() == Some(&0), "{copying:?}");
        let last = seen.last().unwrap();
        assert_eq!((last.stage.as_str(), last.done, last.total), ("done", n, n));
    }

    /// Set's spares go in a folder beside the set's playlist, one playlist for each song they
    /// stand in for; sent again with fewer, a place with none now is emptied, not left as it was
    #[test]
    fn spares_in_a_folder_by_place() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let songs = setup(tmp.path());
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(&stick).unwrap();
        let st = stick.to_string_lossy().into_owned();
        let list = |slot: usize, title: &str, with: &[&Song]| SpareList { slot, title: title.into(), songs: with.iter().map(|s| (*s).clone()).collect() };
        let lists = || {
            let (p, _) = crate::sticks::playlists(&st).unwrap();
            p.into_iter().map(|p| (p.name, p.songs)).collect::<Vec<_>>()
        };
        // the third song stands in for the second; the second (in the set too) for the first
        let spares = [list(2, "Second", &[&songs[2]]), list(1, "First", &[&songs[1], &songs[2]])];
        let r = export_set_with(&st, "Friday", &songs[..2], Some(&spares), None, "", &[], &|_| {}).unwrap();
        assert_eq!((r.tracks, r.spares), (3, 1), "{r:?}");
        assert_eq!(
            lists(),
            vec![("Friday".into(), 2), ("Friday spares / 01 instead of First".into(), 2), ("Friday spares / 02 instead of Second".into(), 1)]
        );
        // again with spares for the first song only: the second's place is emptied
        let r = export_set_with(&st, "Friday", &songs[..2], Some(&spares[1..]), None, "", &[], &|_| {}).unwrap();
        assert_eq!(r.spares, 1, "{r:?}");
        assert_eq!(
            lists(),
            vec![("Friday".into(), 2), ("Friday spares / 01 instead of First".into(), 2), ("Friday spares / 02 no spares now".into(), 0)]
        );
        // spares not sent: the folder stays as the stick has it; sent with none: every place emptied
        let before = lists();
        export_set_for(&st, "Friday", &songs[..2], None, "", &[], &|_| {}).unwrap();
        assert_eq!(lists(), before);
        export_set_with(&st, "Friday", &songs[..2], Some(&[]), None, "", &[], &|_| {}).unwrap();
        assert_eq!(
            lists(),
            vec![("Friday".into(), 2), ("Friday spares / 01 no spares now".into(), 0), ("Friday spares / 02 no spares now".into(), 0)]
        );
    }

    /// the places a stick's spares folder had are read from the names dubplate gives them only
    #[test]
    fn spare_places_from_the_names_dubplate_gives() {
        let song = Song { path: "/m/x.wav".into(), artist: String::new(), title: "X".into(), album: String::new() };
        let at: std::collections::HashMap<String, usize> = [(paths::normcase("/m/x.wav"), 0)].into();
        let had = ["Friday spares / 01 instead of A", "Friday spares / 2024 bangers", "Friday spares / 07 no spares now", "Friday spares / 12", "Other / 03 instead of B", "Friday"]
            .map(String::from);
        let mut out = Vec::new();
        let only = spare_playlists("Friday", &[SpareList { slot: 1, title: "A".into(), songs: vec![song] }], &at, &[], &had, &mut out);
        assert_eq!(only, 1);
        let names: Vec<(&str, bool, usize)> = out.iter().map(|p| (p.name.as_str(), p.folder, p.track_indices.len())).collect();
        assert_eq!(names, vec![("Friday spares", true, 0), ("01 instead of A", false, 1), ("07 no spares now", false, 0), ("12 no spares now", false, 0)]);
        assert!(out[1..].iter().all(|p| p.parent_id == out[0].id));
    }

    /// D: your BPM for a song gives the stick a grid at that tempo from the first downbeat heard
    /// (and the deck's BPM); taken back, the grid heard again. With the setting on, songs no DJ
    /// app cued get a memory cue on that downbeat, which a deck can take off for good.
    #[test]
    fn your_bpm_and_the_first_downbeat_on_the_stick() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let songs = setup(tmp.path());
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(&stick).unwrap();
        let st = stick.to_string_lossy().into_owned();
        crate::discover::save_setting("downbeat_cue", serde_json::json!(true));
        let heard = export_set_for(&st, "Friday", &songs[..2], None, "", &[], &|_| {}).unwrap();
        assert_eq!(heard.downbeat_cues, 2, "{heard:?}");
        let dir = || {
            let m = rbl_export::Manifest::load(&stick).unwrap();
            let t = m.tracks.iter().find(|t| t.source == songs[0].path).unwrap();
            stick.join(t.anlz_dir.trim_start_matches('/'))
        };
        let grid = || rbl_anlz::Anlz::read(&dir().join("ANLZ0000.DAT")).unwrap().beat_grid().unwrap();
        let cues = || rbl_anlz::Anlz::read(&dir().join("ANLZ0000.EXT")).unwrap().cue_entries().iter().map(|c| c.time_ms).collect::<Vec<u32>>();
        let deck_bpm = || {
            let lib = rbl_export::device_library::read(&stick, rbl_export::device_library::Format::DeviceLibrary).unwrap();
            lib.tracks.iter().find(|t| t.title == "First").unwrap().bpm_x100
        };
        // heard at 120: a beat every 500 ms, the memory cue on its first downbeat
        let was = grid();
        let one = was.iter().find(|b| b.beat_number == 1).unwrap().time_ms;
        assert!((f64::from(was[9].time_ms) - f64::from(was[8].time_ms) - 500.0).abs() < 2.0, "{:?}", &was[..10]);
        assert_eq!((deck_bpm(), cues()), (12000, vec![one]));
        // ×2: 240 BPM, beat 1 still on that downbeat, the cue too; from the saved analysis the next time
        crate::bpmfix::set(&songs[0].path, Some(240.0)).unwrap();
        for _ in 0..2 {
            export_set_for(&st, "Friday", &songs[..2], None, "", &[], &|_| {}).unwrap();
            let g = grid();
            assert!((f64::from(g[9].time_ms) - f64::from(g[8].time_ms) - 250.0).abs() < 2.0, "{:?}", &g[..10]);
            assert!(g.iter().any(|b| b.time_ms == one && b.beat_number == 1) && g.iter().all(|b| b.tempo_x100 == 24000));
            assert_eq!((deck_bpm(), cues()), (24000, vec![one]));
        }
        // a deck takes the cue off: it stays off
        for ext in ["DAT", "EXT"] {
            let f = dir().join(format!("ANLZ0000.{ext}"));
            let mut a = rbl_anlz::Anlz::read(&f).unwrap();
            a.sections.retain(|s| !s.is_cue_list());
            a.sections.extend(rbl_anlz::cues::sections(&[], ext == "EXT"));
            std::fs::write(f, a.to_bytes()).unwrap();
        }
        export_set_for(&st, "Friday", &songs[..2], None, "", &[], &|_| {}).unwrap();
        assert_eq!(cues(), Vec::<u32>::new());
        // taken back: the grid heard, the BPM heard
        crate::bpmfix::set(&songs[0].path, None).unwrap();
        export_set_for(&st, "Friday", &songs[..2], None, "", &[], &|_| {}).unwrap();
        assert_eq!((grid(), deck_bpm()), (was, 12000));
        crate::discover::remove_setting("downbeat_cue");
        let off = export_set_for(&st, "Friday", &songs[1..2], None, "", &[], &|_| {}).unwrap();
        assert_eq!(off.downbeat_cues, 0);
    }

    /// K: cue points and loops saved on a deck stay through the next exports; a song's note is
    /// its comment on the stick; the deck settings chosen go on; MY SETTINGS saved on a deck are
    /// kept and go on the next stick
    #[test]
    fn what_the_decks_keep() {
        use rbl_anlz::cues::ExportCue;
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let songs = setup(tmp.path());
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(&stick).unwrap();
        let st = stick.to_string_lossy().into_owned();
        crate::notes::set(&songs[0].path, "out at the second break").unwrap();
        crate::discover::save_setting("deck_settings", serde_json::json!({"color": "rgb", "keys": "camelot"}));
        let r = export_set_for(&st, "Friday", &songs[..2], None, "", &[], &|_| {}).unwrap();
        assert_eq!((r.noted, r.deck_cues, r.deck_settings.clone()), (1, 0, vec!["DEVSETTING.DAT".to_string()]), "{r:?}");
        let lib = rbl_export::device_library::read(&stick, rbl_export::device_library::Format::DeviceLibrary).unwrap();
        assert!(lib.tracks.iter().any(|t| t.comment == "out at the second break"), "{:?}", lib.tracks);
        let dev = std::fs::read(stick.join("PIONEER/DEVSETTING.DAT")).unwrap();
        assert_eq!((dev.len(), dev[0x68 + 10], dev[0x68 + 12]), (140, 3, 2));
        // the first song's analysis files on the stick
        let dir = {
            let m = rbl_export::Manifest::load(&stick).unwrap();
            let t = m.tracks.iter().find(|t| t.source == songs[0].path).unwrap();
            stick.join(t.anlz_dir.trim_start_matches('/'))
        };
        let anlz = |ext: &str| dir.join(format!("ANLZ0000.{ext}"));
        let cue_times = || {
            let mut v: Vec<u32> = rbl_anlz::Anlz::read(&anlz("EXT")).unwrap().cue_entries().iter().map(|c| c.time_ms).collect();
            v.sort_unstable();
            v
        };
        assert_eq!(cue_times(), Vec::<u32>::new());
        // on the deck: a hot cue and a loop saved on the first song, and MY SETTINGS saved
        let deck = [
            ExportCue { kind: 1, time_ms: 2000, ..Default::default() },
            ExportCue { kind: 0, time_ms: 8000, loop_time_ms: Some(10_000), comment: "build".into(), ..Default::default() },
        ];
        for ext in ["DAT", "EXT"] {
            let mut a = rbl_anlz::Anlz::read(&anlz(ext)).unwrap();
            a.sections.retain(|s| !s.is_cue_list());
            a.sections.extend(rbl_anlz::cues::sections(&deck, ext == "EXT"));
            std::fs::write(anlz(ext), a.to_bytes()).unwrap();
        }
        let mine = crate::decksettings::sample_my_setting("MYSETTING.DAT", &[7; 40]);
        std::fs::write(stick.join("PIONEER/MYSETTING.DAT"), &mine).unwrap();
        // the next export keeps them, and the one after that too
        for _ in 0..2 {
            let r = export_set_for(&st, "Friday", &songs[..2], None, "", &[], &|_| {}).unwrap();
            assert_eq!(r.deck_cues, 1, "{r:?}");
            assert_eq!(cue_times(), [2000, 8000]);
        }
        // another playlist without it leaves them be, and they stay when it's sent again
        let r = export_set_for(&st, "Saturday", &songs[1..], None, "", &[], &|_| {}).unwrap();
        assert_eq!(r.deck_cues, 0, "{r:?}");
        assert_eq!(cue_times(), [2000, 8000]);
        let r = export_set_for(&st, "Friday", &songs[..2], None, "", &[], &|_| {}).unwrap();
        assert_eq!(r.deck_cues, 1, "{r:?}");
        assert_eq!(cue_times(), [2000, 8000]);
        // the MY SETTINGS saved on the deck go on a new stick, with the deck settings
        let stick2 = tmp.path().join("stick2");
        std::fs::create_dir_all(&stick2).unwrap();
        let r = export_set_for(&stick2.to_string_lossy(), "Friday", &songs[..1], None, "", &[], &|_| {}).unwrap();
        assert_eq!(r.deck_settings, ["DEVSETTING.DAT", "MYSETTING.DAT"], "{r:?}");
        assert_eq!(std::fs::read(stick2.join("PIONEER/MYSETTING.DAT")).unwrap(), mine);
        crate::discover::remove_setting("deck_settings");
    }

    #[test]
    fn a_stick_for_engine_dj_decks_too() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let songs = setup(tmp.path());
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(&stick).unwrap();
        let st = stick.to_string_lossy().into_owned();
        let engine = stick.join("Engine Library");
        let db = engine.join("Database2/m.db");
        // what the Engine library holds: its songs' files and grids, and its playlists in order
        let read = || {
            let c = rusqlite::Connection::open(&db).unwrap();
            let paths: Vec<(String, Vec<u8>, f64)> = c
                .prepare("SELECT t.path, p.beatData, t.bpmAnalyzed FROM Track t JOIN PerformanceData p ON p.trackId = t.id ORDER BY t.id")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            for (p, beats, tempo) in &paths {
                assert!(p.starts_with("../Contents/") && engine.join(p).is_file(), "{p}");
                let (_, grid) = crate::enginedj::beat_data(beats).unwrap();
                assert!(*tempo > 60.0 && grid.is_some_and(|(bpm, _)| (bpm - tempo).abs() < 0.1), "{p}: {tempo} {grid:?}");
            }
            let lists: Vec<String> = c.prepare("SELECT title FROM Playlist ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
            (paths.len(), lists)
        };
        // dubplate's note goes on first: when it can't be written, the Engine library isn't either
        // (one without it would read as someone else's, never to be kept in step again)
        std::fs::create_dir_all(stick.join(".dubplate/engine")).unwrap();
        let r = export_set_for(&st, "Friday", &songs[..2], None, "3.0.0", &[], &|_| {}).unwrap();
        assert!(r.engine_library.is_none() && r.warnings.iter().any(|w| w.contains("Not written for Engine")), "{r:?}");
        assert_eq!(crate::enginestick::on_stick(&st), crate::enginestick::OnStick::Nothing);
        std::fs::remove_dir(stick.join(".dubplate/engine")).unwrap();
        let r = export_set_for(&st, "Friday", &songs[..2], None, "3.0.0", &[], &|_| {}).unwrap();
        let w = r.engine_library.clone().expect("an Engine library");
        assert_eq!((w.tracks, w.playlists, w.version.as_str()), (2, 1, "Engine DJ 4.1 or newer"), "{r:?}");
        assert_eq!(crate::enginestick::ours(&st).as_deref(), Some("3.0.0"));
        assert_eq!(read(), (2, vec!["Friday".to_string()]));
        // the next playlist goes in both, without asking again
        let r = export_set(&st, "Saturday", &songs[..1], None, &[], &|_| {}).unwrap();
        assert!(!r.warnings.iter().any(|w| w.contains("had changed since")), "{r:?}");
        assert_eq!(r.engine_library.map(|w| w.playlists), Some(2));
        assert_eq!(read(), (2, vec!["Friday".to_string(), "Saturday".to_string()]));
        // the decks saved something in it (a song played, a while later): the next write keeps
        // the library they changed on the computer first, and says so
        rusqlite::Connection::open(&db).unwrap().execute("UPDATE Track SET isPlayed = 1", []).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(600);
        std::fs::File::options().write(true).open(&db).unwrap().set_modified(later).unwrap();
        let r = export_set(&st, "Saturday", &songs[..1], None, &[], &|_| {}).unwrap();
        let kept = r.engine_library.as_ref().and_then(|w| w.kept.clone()).expect("a copy of the changed library");
        assert!(r.warnings.iter().any(|w| w.contains("had changed since") && w.contains(&kept)), "{r:?}");
        let played = |f: &Path| -> i64 { rusqlite::Connection::open(f).unwrap().query_row("SELECT MAX(isPlayed) FROM Track", [], |r| r.get(0)).unwrap() };
        assert_eq!((played(&Path::new(&kept).join("m.db")), played(&db)), (1, 0));
        assert_eq!(read(), (2, vec!["Friday".to_string(), "Saturday".to_string()]));
        // and not again when nothing changed it since
        let r = export_set(&st, "Saturday", &songs[..1], None, &[], &|_| {}).unwrap();
        assert!(r.engine_library.is_some_and(|w| w.kept.is_none()));
        // a deck set a cue point on a song: the next write keeps it (and the copy), each song
        // keeps its id, and a new song gets one of its own
        let ids = || -> Vec<(String, i64)> {
            let c = rusqlite::Connection::open(&db).unwrap();
            let v = c.prepare("SELECT path, id FROM Track ORDER BY path").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
            v
        };
        let cues = |p: &str| -> Vec<u8> {
            let sql = "SELECT q.quickCues FROM Track t JOIN PerformanceData q ON q.trackId = t.id WHERE t.path = ?1";
            rusqlite::Connection::open(&db).unwrap().query_row(sql, [p], |r| r.get(0)).unwrap()
        };
        let was = ids();
        let (song, _) = was[0].clone();
        let other = was[1].0.clone();
        let (theirs, deck) = (cues(&other), b"a deck's cue points".to_vec());
        let sql = "UPDATE PerformanceData SET quickCues = ?1 WHERE trackId = (SELECT id FROM Track WHERE path = ?2)";
        rusqlite::Connection::open(&db).unwrap().execute(sql, rusqlite::params![deck, song]).unwrap();
        std::fs::File::options().write(true).open(&db).unwrap().set_modified(later + std::time::Duration::from_secs(600)).unwrap();
        let sunday = [songs[0].clone(), songs[2].clone()];
        let r = export_set(&st, "Sunday", &sunday, None, &[], &|_| {}).unwrap();
        let w = r.engine_library.clone().unwrap_or_else(|| panic!("{r:?}"));
        assert!(w.kept.is_some() && w.carried == 1, "{w:?}");
        assert!(r.warnings.iter().any(|w| w.contains("keeping the cue points and loops set on the decks (1 song)")), "{r:?}");
        assert_eq!((cues(&song), cues(&other)), (deck.clone(), theirs.clone()));
        let now = ids();
        assert_eq!(now.len(), 3, "{was:?} {now:?}");
        assert!(was.iter().all(|x| now.contains(x)), "{was:?} {now:?}");
        assert!(now.iter().all(|(p, id)| was.iter().any(|w| w.0 == *p) || *id > was.iter().map(|w| w.1).max().unwrap()));
        // and again while rekordbox's are as they were (nothing changed since)
        let r = export_set(&st, "Sunday", &sunday, None, &[], &|_| {}).unwrap();
        assert!(r.engine_library.is_some_and(|w| w.kept.is_none() && w.carried == 1));
        assert_eq!((cues(&song), ids()), (deck, now));
        // an Engine library from an older dubplate (no record): made from rekordbox, ids kept
        std::fs::remove_file(stick.join(".dubplate/engine-cues.json")).unwrap();
        let r = export_set(&st, "Sunday", &sunday, None, &[], &|_| {}).unwrap();
        assert!(r.engine_library.is_some_and(|w| w.carried == 0));
        assert_ne!(cues(&song), b"a deck's cue points".to_vec());
        assert_eq!(ids().len(), 3);
        let r = export_set(&st, "Saturday", &songs[..1], None, &[], &|_| {}).unwrap();
        assert!(r.engine_library.is_some_and(|w| w.kept.is_none()));
        // a copy isn't offered as a backup of the rekordbox library
        assert!(!list_backups(&st).iter().any(|b| b == "engine"));
        // a restore takes the Engine library back with it
        let before_saturday = list_backups(&st).last().unwrap().clone();
        let back = restore(&st, &before_saturday, &[]).unwrap();
        assert!(back.problem.is_none(), "{back:?}");
        assert_eq!(read(), (2, vec!["Friday".to_string()]));
        // an Engine library dubplate didn't make is never touched
        let other = tmp.path().join("other");
        std::fs::create_dir_all(other.join("Engine Library/Database2")).unwrap();
        let theirs = other.join("Engine Library/Database2/m.db");
        rusqlite::Connection::open(&theirs).unwrap().execute_batch("CREATE TABLE Information (uuid TEXT); INSERT INTO Information VALUES ('x');").unwrap();
        let was = std::fs::read(&theirs).unwrap();
        let r = export_set_for(&other.to_string_lossy(), "Friday", &songs[..1], None, "3.0.0", &[], &|_| {}).unwrap();
        assert!(r.engine_library.is_none() && r.warnings.iter().any(|w| w.contains("didn't make")), "{r:?}");
        assert_eq!(std::fs::read(&theirs).unwrap(), was);
        assert!(export_set_for(&st, "Friday", &songs[..1], None, "9.9.9", &[], &|_| {}).is_err());
        // a stick whose library is in a hidden .PIONEER folder is read the same way
        std::fs::rename(stick.join("PIONEER"), stick.join(".PIONEER")).unwrap();
        let (lists, tracks) = crate::sticks::playlists(&st).unwrap();
        assert_eq!((lists.len(), tracks), (1, 2));
        assert_eq!(crate::enginestick::keep_in_step(&st, "").unwrap().map(|w| (w.tracks, w.playlists)), Some((2, 1)));
    }

    #[test]
    fn a_song_already_on_the_stick_is_never_copied_again() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let songs = setup(tmp.path());
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(&stick).unwrap();
        let st = stick.to_string_lossy().into_owned();
        export_set(&st, "A", &songs[..2], None, &[], &|_| {}).unwrap();
        export_set(&st, "B", &songs[..1], None, &[], &|_| {}).unwrap();
        // Second was in A, not in B: still known, so it isn't copied again as "Second-2"
        let r = export_set(&st, "C", &songs[1..], None, &[], &|_| {}).unwrap();
        assert_eq!((r.tracks, r.copied, r.reused), (2, 1, 1), "{r:?}");
        let files = walk_files(&stick.join("Contents"));
        assert_eq!(files.len(), 3, "{files:?}");
        let v = rbl_export::verify(&stick).unwrap();
        assert!(v.is_ok() && v.tracks == 3 && v.playlists == 3, "{v:?}");
        // each song's row carries its id, one each, in dubplate's library
        let snap = rbl_export::snapshot::Snapshot::read(&stick).unwrap();
        let ids: std::collections::BTreeSet<u64> = snap.identity.values().map(|(_, id)| *id).collect();
        assert!(snap.identity.len() == 3 && ids.len() == 3 && !ids.contains(&0), "{:?}", snap.identity);
        assert!(snap.identity.values().all(|(db, _)| *db == STICK_DB_ID), "{:?}", snap.identity);
    }

    #[test]
    fn a_stick_from_before_song_ids_keeps_its_songs() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let songs = setup(tmp.path());
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(&stick).unwrap();
        let st = stick.to_string_lossy().into_owned();
        // what an older dubplate wrote: songs with no id, known to rbxport by path only
        let old: Vec<SourceTrack> = songs[..2].iter().map(|s| prepare(s, None, None, Tempo::default()).unwrap()).collect();
        assert!(old.iter().all(|t| t.id == 0));
        let list = SourcePlaylist { id: playlist_id("Old"), name: "Old".into(), track_indices: vec![0, 1], ..Default::default() };
        let options = ExportOptions { keep_unlisted: true, ..Default::default() };
        rbl_export::export_with_options(&stick, &old, &[list], &[], &options, &mut |_| {}).unwrap();
        // the first export with ids finds both (rbxport's manifest still names them by path)
        let r = export_set(&st, "B", &songs[..2], None, &[], &|_| {}).unwrap();
        assert_eq!((r.tracks, r.copied, r.reused), (2, 0, 2), "{r:?}");
        assert_eq!(walk_files(&stick.join("Contents")).len(), 2);
        // and from then on they are known by id, in or out of the last export
        export_set(&st, "C", &songs[..1], None, &[], &|_| {}).unwrap();
        let r = export_set(&st, "D", &songs[1..], None, &[], &|_| {}).unwrap();
        assert_eq!((r.tracks, r.copied, r.reused), (2, 1, 1), "{r:?}");
        assert_eq!(walk_files(&stick.join("Contents")).len(), 3);
    }

    #[test]
    fn song_ids_stay_put_and_never_clash() {
        let tmp = tempfile::tempdir().unwrap();
        let st = tmp.path().to_string_lossy().into_owned();
        let track = |p: &str| SourceTrack { source_path: p.into(), ..Default::default() };
        // "/b" already holds the id "/a" would have had
        let file = tmp.path().join(".dubplate/rekordbox-ids.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, format!(r#"{{"/b":{}}}"#, path_id("/a"))).unwrap();
        let keys = |t: &[SourceTrack]| t.iter().map(|t| t.source_path.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let mut t = vec![track("/a"), track("/b"), track("/a")];
        let k = keys(&t);
        song_ids(&st, &mut t, &k).unwrap();
        assert_eq!(t[1].id, u64::from(path_id("/a")));
        assert!(t[0].id != 0 && t[0].id != t[1].id && t[0].id == t[2].id, "{:?}", t.iter().map(|t| t.id).collect::<Vec<_>>());
        // the same ids next time, from the file
        let mut again = vec![track("/b"), track("/a")];
        let k = keys(&again);
        song_ids(&st, &mut again, &k).unwrap();
        assert_eq!((again[0].id, again[1].id), (t[1].id, t[0].id));
        // known by its place in the music folder from now on: a stick made with the song at
        // "/b" keeps its id when a guest sends it from anywhere else (its own copy, or one
        // fetched from the home)
        let place = "dubplate-music:/b".to_string();
        let mut home = vec![track("/b")];
        song_ids(&st, &mut home, std::slice::from_ref(&place)).unwrap();
        let mut guest = vec![track("/somewhere/else/b")];
        song_ids(&st, &mut guest, std::slice::from_ref(&place)).unwrap();
        assert_eq!((home[0].id, guest[0].id), (t[1].id, t[1].id));
        // a new song's id comes from its place, so it's the same whichever computer put it on
        let mut new = vec![track("/x/c.flac")];
        song_ids(&st, &mut new, &["dubplate-music:/c.flac".to_string()]).unwrap();
        assert_eq!(new[0].id, u64::from(path_id("dubplate-music:/c.flac")));
        // ids are positive 32-bit numbers
        assert!((1..=0x7fff_ffff).contains(&path_id("")) && (1..=0x7fff_ffff).contains(&path_id("/x/y.flac")));
    }

    #[test]
    fn a_rekordbox_stick_from_loose_files() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let songs = setup(tmp.path());
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(&stick).unwrap();
        let st = stick.to_string_lossy().into_owned();
        // a song listed twice goes in once instead of failing the export
        let songs = &songs[..2];
        let twice = vec![songs[0].clone(), songs[1].clone(), songs[0].clone()];
        let r = export_set(&st, "Friday", &twice, None, &[], &|_| {}).unwrap();
        assert_eq!((r.tracks, r.copied, r.reused), (2, 2, 0), "{r:?}");
        assert!(r.errors.is_empty(), "{r:?}");
        assert!(r.backup.is_none()); // nothing was on the stick yet
        assert!(stick.join("PIONEER/rekordbox/export.pdb").is_file());
        let v = rbl_export::verify(&stick).unwrap();
        assert!(v.is_ok() && v.tracks == 2 && v.playlists == 1 && v.analysis_present == 2, "{v:?}");
        // the analysis found the tempo
        let t = prepare(&songs[1], None, None, Tempo::default()).unwrap();
        assert!((t.bpm_x100 as i32 - 12800).abs() <= 100, "bpm {}", t.bpm_x100);
        // a second set goes next to the first; the stick is backed up first
        let r2 = export_set(&st, "Saturday", &songs[..1], None, &[], &|_| {}).unwrap();
        assert!(r2.backup.is_some());
        let files: Vec<_> = walk_files(&stick.join("Contents"));
        assert_eq!(files.len(), 2, "{files:?}");
        assert_eq!((r2.tracks, r2.copied, r2.reused), (1, 0, 1), "{r2:?}");
        let v = rbl_export::verify(&stick).unwrap();
        assert_eq!(v.playlists, 2, "{v:?}");
        assert_eq!(list_backups(&st).len(), 1);
        // the same set again changes nothing, and uses up no backup
        let r3 = export_set(&st, "Saturday", &songs[..1], None, &[], &|_| {}).unwrap();
        assert!(r3.backup.is_none(), "{r3:?}");
        assert_eq!(list_backups(&st).len(), 1);
        // sending Friday again (any case) replaces it rather than adding a third
        export_set(&st, "friday", &songs[1..], None, &[], &|_| {}).unwrap();
        let v = rbl_export::verify(&stick).unwrap();
        assert!(v.is_ok() && v.playlists == 2, "{v:?}");
        let all = list_backups(&st);
        assert_eq!(all.len(), 2);
        let first = all.last().unwrap().clone(); // oldest: before Saturday
        // the backups follow the stick, not where it's plugged in
        let moved = tmp.path().join("stick-on-another-day");
        std::fs::rename(&stick, &moved).unwrap();
        assert!(list_backups(&st).is_empty());
        assert!(restore(&st, &first, &[]).is_err()); // not plugged in: an error, nothing written
        assert!(!stick.exists());
        let mv = moved.to_string_lossy().into_owned();
        assert_eq!(list_backups(&mv), all);
        // the backup can be put back
        let back = restore(&mv, &first, &[]).unwrap();
        assert!(back.backup.is_some() && back.problem.is_none(), "{back:?}");
        let v = rbl_export::verify(&moved).unwrap();
        assert_eq!(v.playlists, 1);
        assert!(back.missing.is_empty(), "{back:?}"); // First stayed: Saturday holds it
        assert!(rbl_export::verify(&moved).unwrap().is_ok());
        assert!(!moved.join(".dubplate/restore").exists() && !moved.join(".dubplate/restore-done").exists());
        assert!(restore(&mv, "../x", &[]).is_err() && restore(&mv, "nope", &[]).is_err() && restore(&mv, ".partial-x", &[]).is_err());
        // and the stick takes more sets after a restore
        export_set(&mv, "Sunday", songs, None, &[], &|_| {}).unwrap();
        let v = rbl_export::verify(&moved).unwrap();
        assert!(v.is_ok() && v.playlists == 2 && v.tracks == 2, "{v:?}");
    }

    #[test]
    fn what_was_played_reads_back_and_stays_when_the_stick_is_written_again() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let songs = setup(tmp.path());
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(&stick).unwrap();
        let st = stick.to_string_lossy().into_owned();
        export_set(&st, "Friday", &songs[..2], None, &[], &|_| {}).unwrap();
        assert!(crate::sticks::history(&st).unwrap().is_empty());
        // a CDJ-3000 writes what it played into exportLibrary.db: Second, then First
        let conn = rbl_onelibrary::playlists::open_read_write(&stick.join("PIONEER/rekordbox/exportLibrary.db")).unwrap();
        let ids: Vec<(i64, String)> =
            conn.prepare("SELECT content_id, title FROM content").unwrap().query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect();
        let id = |t: &str| ids.iter().find(|(_, x)| x == t).unwrap().0;
        conn.execute_batch(&format!(
            "INSERT INTO history (history_id, sequenceNo, name, attribute, history_id_parent) VALUES (1, 1, 'HISTORY 001', 0, 0);
             INSERT INTO history_content (history_id, content_id, sequenceNo) VALUES (1, {}, 1), (1, {}, 2);",
            id("Second"),
            id("First")
        ))
        .unwrap();
        drop(conn);
        let got = crate::sticks::history(&st).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].name, "HISTORY 001");
        let titles: Vec<_> = got[0].songs.iter().map(|s| format!("{} - {}", s.artist, s.title)).collect();
        assert_eq!(titles, ["Artist - Second", "Artist - First"]);
        assert!(got[0].songs.iter().all(|s| stick.join(s.file.trim_start_matches('/')).is_file()), "{got:?}");
        // dubplate writing the stick again keeps it (rbxport carries it over, into export.pdb too)
        export_set(&st, "Saturday", &songs[2..], None, &[], &|_| {}).unwrap();
        assert_eq!(crate::sticks::history(&st).unwrap(), got);
        let snap = rbl_export::snapshot::Snapshot::read(&stick).unwrap();
        assert_eq!(snap.legacy_history.len(), 1, "{:?}", snap.legacy_history);
    }

    #[test]
    fn a_copied_stick_gets_its_own_name() {
        // on a real disk (not a RAM disk), so the system can say which volume it is
        let tmp = tempfile::tempdir_in(concat!(env!("CARGO_MANIFEST_DIR"), "/target")).unwrap();
        let st = tmp.path().to_string_lossy().into_owned();
        let serial = volume_serial(&st); // None where the system can't tell (some containers / CI)
        let id = stick_id(&st, true).unwrap().unwrap();
        assert_eq!(stick_id(&st, false).unwrap().as_ref(), Some(&id)); // stable
        let text = std::fs::read_to_string(tmp.path().join(".dubplate/stick-id")).unwrap();
        assert_eq!(text.lines().nth(1).filter(|s| !s.is_empty()), serial.as_deref());
        if serial.is_some() {
            std::fs::write(tmp.path().join(".dubplate/stick-id"), format!("{id}\nOTHER-STICK\n")).unwrap();
            assert_eq!(stick_id(&st, false).unwrap(), None);
            let new = stick_id(&st, true).unwrap().unwrap();
            assert_ne!(new, id);
        }
        // the same stick seen by Windows (1A2B3C4D) and Linux (1A2B-3C4D, or 16 digits for NTFS)
        assert_eq!(normal_serial("1A2B-3C4D"), normal_serial("1a2b3c4d"));
        assert_eq!(normal_serial("01D9F2C41A2B3C4D").as_deref(), Some("1A2B3C4D"));
        assert_eq!(normal_serial("12"), None);
        // written by an older dubplate without the serial: learnt, same name
        let id = stick_id(&st, true).unwrap().unwrap();
        std::fs::write(tmp.path().join(".dubplate/stick-id"), format!("{id}\n")).unwrap();
        assert_eq!(stick_id(&st, true).unwrap().as_ref(), Some(&id));
        // a damaged first copy (a stick pulled mid-write): the second copy keeps the name, and the
        // first is mended
        std::fs::write(tmp.path().join(".dubplate/stick-id"), b"").unwrap();
        assert_eq!(stick_id(&st, false).unwrap().as_ref(), Some(&id));
        assert_eq!(stick_id(&st, true).unwrap().as_ref(), Some(&id));
        assert!(std::fs::read_to_string(tmp.path().join(".dubplate/stick-id")).unwrap().starts_with(&id));
    }

    #[test]
    fn codecs_go_to_ffmpeg_damage_is_reported() {
        let e = |m: &str| format!("can't read the audio (unsupported or unreadable audio: {m})");
        assert!(codec_gap(&e("unsupported feature: core (codec):unsupported codec")));
        assert!(codec_gap("can't read the audio (no audio track in the file)")); // AC-3 in an .m4a
        assert!(codec_gap(&e("unsupported feature: aac: program config element")));
        assert!(!codec_gap(&e("unsupported feature: isomp4: missing moov atom")));
        assert!(!codec_gap(&e("unsupported feature: wav: missing data chunk")));
        assert!(!codec_gap(&e("unsupported feature: core (probe): no suitable format reader found")));
        assert!(!codec_gap(&e("io error: end of stream")));
        assert!(!codec_gap(&e("malformed stream: mpa: invalid frame")));
    }

    #[test]
    fn a_stick_is_never_the_library() {
        let tmp = tempfile::tempdir().unwrap();
        let music = tmp.path().join("Music");
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(music.join("Artist")).unwrap();
        std::fs::create_dir_all(&stick).unwrap();
        let lib = vec![music.to_string_lossy().into_owned()];
        let p = |x: &Path| x.to_string_lossy().into_owned();
        assert!(not_the_library(&p(&stick), &lib).is_ok());
        assert!(not_the_library(&p(&music), &lib).is_err()); // the library itself
        assert!(not_the_library(&p(&music.join("Artist")), &lib).is_err()); // inside it
        assert!(not_the_library(&p(tmp.path()), &lib).is_err()); // holding it
        assert!(not_the_library(&p(&stick), &[String::new()]).is_ok());
        let songs = vec![Song { path: p(&music.join("x.wav")), artist: String::new(), title: String::new(), album: String::new() }];
        assert!(export_set(&p(&music), "Set", &songs, None, &lib, &|_| {}).unwrap_err().contains("music library"));
        assert!(!music.join("PIONEER").exists() && !music.join(".dubplate").exists());
    }

    #[test]
    fn retagged_songs_keep_their_stick_analysis() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path().join("app"));
        let Some(p) = crate::analysis::tests::noise_mp3(&tmp.path().join("Noise.mp3"), "192k") else {
            eprintln!("ffmpeg isn't installed: skipped");
            return;
        };
        let song = Song { path: p.clone(), artist: "A".into(), title: String::new(), album: String::new() };
        let first = prepare(&song, None, None, Tempo::default()).unwrap();
        assert_eq!((first.title.as_str(), first.genre.as_str()), ("Before", "Techno"));
        let was = cache_key(&p, "", "").unwrap();
        let file = |n: &str| Path::new(&(cache_base(n) + ".json")).is_file();
        let latest = latest_file(&p, "", "");
        assert!(file(&was) && Path::new(&latest).is_file());
        // one analysed before dubplate noted them gets its note the next time it's used
        std::fs::remove_file(&latest).unwrap();
        prepare(&song, None, None, Tempo::default()).unwrap();
        assert!(Path::new(&latest).is_file());

        // another app changes its tags: the stick gets the same analysis, with the new tags
        crate::analysis::tests::retag_elsewhere(&p);
        let now = cache_key(&p, "", "").unwrap();
        assert_ne!(was, now);
        let second = prepare(&song, None, None, Tempo::default()).unwrap();
        assert_eq!((second.title.as_str(), second.genre.as_str()), ("After", "Hard Techno"));
        assert_eq!(second.file_size, std::fs::metadata(&p).unwrap().len());
        assert_eq!((second.analysis.clone(), second.bpm_x100, second.duration_sec), (first.analysis.clone(), first.bpm_x100, first.duration_sec));
        assert!(file(&now) && !file(&was), "kept as the file is now, the old one cleared away");
        assert!(load_cached(&cache_base(&now)).is_some());

        // another BPM range is another analysis: not taken from this one
        let other = Tempo { range: (100, 200), fix: None };
        assert!(same_sound_before(&song, &made_with(None, other), "", &now, &read_tags(&p)).is_none());

        // encoded again: analysed again (and that one kept)
        let again = crate::analysis::tests::noise_mp3(&tmp.path().join("Noise 128.mp3"), "128k").unwrap();
        std::fs::rename(&again, &p).unwrap();
        let fresh = cache_key(&p, "", "").unwrap();
        assert!(same_sound_before(&song, "", "", &fresh, &read_tags(&p)).is_none(), "its sound changed");
        let third = prepare(&song, None, None, Tempo::default()).unwrap();
        assert_eq!(third.bitrate, 128);
        assert!(file(&fresh));
    }

    /// a test sound made with ffmpeg (None when ffmpeg isn't installed)
    fn ffmpeg_song(path: &Path, args: &[&str]) -> Option<String> {
        let ff = crate::copy::ffmpeg_path().0?;
        let ok = std::process::Command::new(ff)
            .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=6"])
            .args(args)
            .arg(path)
            .status()
            .ok()?
            .success();
        ok.then(|| path.to_string_lossy().into_owned())
    }

    #[test]
    fn every_kind_of_song_goes_on_the_stick() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path().join("app"));
        let src = tmp.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let mk = |name: &str, args: &[&str]| ffmpeg_song(&src.join(name), args);
        let Some(ogg) = mk("A - Vorbis.ogg", &["-c:a", "libvorbis"]) else {
            eprintln!("ffmpeg isn't installed: skipped");
            return;
        };
        let opus = mk("A - Opus.opus", &["-c:a", "libopus"]).unwrap();
        let aac = mk("A - Aac.m4a", &["-c:a", "aac"]).unwrap();
        let ogg_opus = mk("A - Opus In Ogg.ogg", &["-c:a", "libopus"]).unwrap();
        let hires = mk("A - Hires.flac", &["-ar", "192000", "-sample_fmt", "s32"]).unwrap();
        let song = |p: &String| Song { path: p.clone(), artist: "A".into(), title: String::new(), album: String::new() };
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(&stick).unwrap();
        let st = stick.to_string_lossy().into_owned();
        let set: Vec<Song> = [&ogg, &opus, &aac, &ogg_opus].into_iter().map(song).collect();
        let r = export_set(&st, "Formats", &set, parse_convert("aiff"), &[], &|_| {}).unwrap();
        assert!(r.errors.is_empty(), "{r:?}");
        assert_eq!((r.tracks, r.converted), (4, 4), "{r:?}");
        let v = rbl_export::verify(&stick).unwrap();
        assert!(v.is_ok() && v.tracks == 4 && v.analysis_present == 4, "{v:?}");
        // the Opus song is on the stick under its own name
        let names: Vec<String> = walk(&stick.join("Contents")).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert!(names.iter().any(|n| n.starts_with("A - Opus")), "{names:?}");
        // the library's files are as they were
        assert!(Path::new(&opus).is_file() && Path::new(&ogg).is_file());
        // left as they are: a file no deck plays is pointed out
        let r = export_set(&st, "Hires", &[song(&hires), song(&ogg)], None, &[], &|_| {}).unwrap();
        assert!(r.warnings.iter().any(|w| w.contains("192 kHz")), "{r:?}");
        assert!(r.warnings.iter().any(|w| w.contains("don't play .ogg")), "{r:?}");
        // Opus left as it is goes on as its FLAC copy, which those decks play: no warning
        let r = export_set(&st, "Opus", &[song(&opus)], None, &[], &|_| {}).unwrap();
        assert!(r.warnings.is_empty() && r.errors.is_empty(), "{r:?}");
        // a changed song's new copy replaces the old one
        let decoded = Path::new(&paths::app_dir()).join("decoded");
        let opus_copies = || walk(&decoded).into_iter().filter(|f| f.to_string_lossy().ends_with("A - Opus.flac")).collect::<Vec<_>>();
        let first = opus_copies();
        assert_eq!(first.len(), 1, "{first:?}");
        std::fs::OpenOptions::new().append(true).open(&opus).unwrap().set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
        export_set(&st, "Opus", &[song(&opus)], parse_convert("aiff"), &[], &|_| {}).unwrap();
        let now = opus_copies();
        assert_eq!(now.len(), 1, "{now:?}");
        assert_ne!(now, first);
    }

    #[test]
    fn which_device_a_folder_is_on() {
        let info = "22 1 8:2 / / rw,relatime shared:1 - ext4 /dev/sda2 rw\n\
                    90 22 8:17 / /media/me/DJ\\040STICK rw,nosuid shared:50 - vfat /dev/sdb1 rw,uid=1000\n\
                    91 22 0:5 / /media/me/DJ rw shared:51 - tmpfs tmpfs rw\n";
        assert_eq!(mount_source(info, Path::new("/media/me/DJ STICK/PIONEER")).as_deref(), Some("/dev/sdb1"));
        assert_eq!(mount_source(info, Path::new("/media/me/DJ")).as_deref(), Some("tmpfs"));
        assert_eq!(mount_source(info, Path::new("/home/me")).as_deref(), Some("/dev/sda2"));
        // /media/me/DJX is not under /media/me/DJ
        assert_eq!(mount_source(info, Path::new("/media/me/DJX")).as_deref(), Some("/dev/sda2"));
        // the link pointing at the device names its UUID
        let tmp = tempfile::tempdir().unwrap();
        let dev = tmp.path().join("sdb1");
        std::fs::write(&dev, b"").unwrap();
        let by = tmp.path().join("by-uuid");
        std::fs::create_dir_all(&by).unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&dev, by.join("1A2B-3C4D")).unwrap();
            std::os::unix::fs::symlink(tmp.path().join("other"), by.join("FFFF-0000")).unwrap();
            assert_eq!(uuid_of(&dev, &by).as_deref(), Some("1A2B-3C4D"));
        }
    }

    #[test]
    fn a_removed_songs_analysis_goes_unless_a_listed_song_shares_its_folder() {
        // the folders rekordbox itself uses (rbl-export's reference tracks)
        assert_eq!(analysis_dir("/Contents/Hosanna, Westend/Drum Death - Extended Mix/20130688_drum_death_(extended_mix).mp3", "PIONEER"), "/PIONEER/USBANLZ/P002/0002583E");
        assert_eq!(analysis_dir("/Contents/Meduza, Aya Anne, GENESI (ITA)/Freak EP/20063130_freak_(feat._aya_anne)_(feat._aya_a.mp3", "PIONEER"), "/PIONEER/USBANLZ/P018/00008F82");
        let tmp = tempfile::tempdir().unwrap();
        let st = tmp.path().to_string_lossy().into_owned();
        let make = |rel: &str, files: &[&str]| {
            let at = analysis_dir(&format!("/{rel}"), ".PIONEER");
            let dir = tmp.path().join(at.trim_start_matches('/'));
            std::fs::create_dir_all(&dir).unwrap();
            for f in files {
                std::fs::write(dir.join(f), b"12345").unwrap();
            }
            (at.trim_start_matches('/').to_lowercase(), dir)
        };
        // a folder shared with a listed song (its ANLZ0001): only the removed song's files go
        let (shared, a) = make("Contents/A/a.mp3", &["ANLZ0000.DAT", "ANLZ0000.EXT", "ANLZ0001.DAT", "ANLZ0001.2EX", "notes.txt"]);
        let (_, b) = make("Contents/B/b.mp3", &["ANLZ0000.DAT", "ANLZ0000.EXT"]);
        let used = std::collections::HashSet::from([format!("{shared}/anlz0001")]);
        let freed = remove_analysis_of(&st, ".PIONEER", &["Contents/A/a.mp3".into(), "Contents/B/b.mp3".into(), "Contents/C/none.mp3".into()], &used).unwrap();
        assert_eq!(freed, 20);
        let mut kept: Vec<String> = std::fs::read_dir(&a).unwrap().flatten().map(|f| f.file_name().to_string_lossy().into_owned()).collect();
        kept.sort();
        assert_eq!(kept, ["ANLZ0001.2EX", "ANLZ0001.DAT", "notes.txt"]);
        // a folder left empty goes, and the one it was in when that's empty too
        assert!(!b.exists());
        assert!(a.parent() == b.parent() || !b.parent().unwrap().exists());
    }

    #[test]
    fn an_engine_stick_puts_an_mp3s_beat_grid_on_its_first_sound() {
        use rbl_audio::compatibility::Format;
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path().join("app"));
        let lib = tmp.path().join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        let wav = lib.join("Artist - Clicks.wav");
        float_clicks(&wav, 120.0, 300.0, 20);
        // the same clicks as a LAME MP3: a tag frame and the encoder's delay (2,257 samples) that
        // the Pioneer decks play before them and Engine doesn't
        let cache = rbl_export::cache::PreparationCache::new(tmp.path().join("converted"));
        let made = cache.with_converted(&wav, Format::Mp3, &mut |_, _| {}, &|| false, |p, _, _| Ok(p.to_path_buf())).unwrap();
        let mp3 = lib.join("Artist - Clicks MP3.mp3");
        std::fs::copy(&made, &mp3).unwrap();
        assert!((crate::mp3::engine_lead_ms(&mp3) - 2257.0 / 44.1).abs() < 0.01);
        assert_eq!(crate::mp3::engine_lead_ms(&mp3), crate::mp3::deck_lead_ms(&mp3));
        assert_eq!(crate::mp3::engine_lead_ms(&wav), 0.0);
        let song = |p: &Path, title: &str| Song { path: p.to_string_lossy().into_owned(), artist: "Artist".into(), title: title.into(), album: String::new() };
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(&stick).unwrap();
        let st = stick.to_string_lossy().into_owned();
        let r = export_set_for(&st, "Clicks", &[song(&wav, "Clicks"), song(&mp3, "Clicks MP3")], None, "3.0.0", &[], &|_| {}).unwrap();
        assert!(r.engine_library.is_some(), "{r:?}");
        // where each song's beats fall within a beat (500 ms) in the Engine library: the same
        let db = stick.join("Engine Library/Database2/m.db");
        let phase = |ext: &str| -> f64 {
            let sql = "SELECT p.beatData FROM Track t JOIN PerformanceData p ON p.trackId = t.id WHERE t.filename LIKE ?1";
            let blob: Vec<u8> = rusqlite::Connection::open(&db).unwrap().query_row(sql, [format!("%.{ext}")], |r| r.get(0)).unwrap();
            let (bpm, first) = crate::enginedj::beat_data(&blob).and_then(|d| d.1).unwrap();
            assert!((bpm - 120.0).abs() < 0.1, "{ext}: {bpm} BPM");
            first.rem_euclid(500.0)
        };
        let (w, m) = (phase("wav"), phase("mp3"));
        assert!((w - m).abs() <= 2.0, "the WAV's beats at {w} ms, the MP3's at {m} ms (51 ms apart on rekordbox's timeline)");
        // the other way: an Engine DJ library's grid for the MP3 lands 51 ms later on the decks
        let e = crate::traktor::Entry { grid_ms: Some(300.0), ..Default::default() };
        let on_decks = crate::mp3::on_deck_timeline(&mp3.to_string_lossy(), "Engine DJ", &e).grid_ms.unwrap();
        assert!((on_decks - 300.0 - 2257.0 / 44.1).abs() < 0.01, "{on_decks}");
    }

    #[test]
    fn a_restore_lists_the_songs_left_over_and_can_take_them_off_or_go_ahead_anyway() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let songs = setup(tmp.path());
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(&stick).unwrap();
        let st = stick.to_string_lossy().into_owned();
        export_set(&st, "Friday", &songs[..1], None, &[], &|_| {}).unwrap();
        assert!(unlisted_songs(&st).unwrap().is_empty());
        export_set(&st, "Saturday", &songs[1..], None, &[], &|_| {}).unwrap();
        let before_saturday = list_backups(&st).last().unwrap().clone();
        let back = restore(&st, &before_saturday, &[]).unwrap();
        assert_eq!(back.unlisted.len(), 2, "{back:?}");
        assert!(back.unlisted.iter().all(|u| u.starts_with("Contents/")) && back.unlisted_bytes > 0, "{back:?}");
        // their analysis is where rbxport put it, and goes with them
        let anlz = |rel: &str| stick.join(analysis_dir(&format!("/{rel}"), "PIONEER").trim_start_matches('/'));
        assert!(back.unlisted.iter().all(|u| anlz(u).join("ANLZ0000.DAT").is_file()), "{back:?}");
        assert_eq!(remove_unlisted(&st, &[]).unwrap().0, 2);
        assert!(unlisted_songs(&st).unwrap().is_empty());
        assert!(back.unlisted.iter().all(|u| !anlz(u).exists()), "{back:?}");
        assert!(rbl_export::verify(&stick).unwrap().missing_audio.is_empty()); // Friday's song stays
        let left: Vec<String> = walk(&stick.join("Contents")).iter().filter_map(|f| f.strip_prefix(&stick).ok()).map(|r| r.to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(anlz(&left[0]).join("ANLZ0000.DAT").is_file() && crate::sticks::analysis_files(&st).unwrap().len() == 1);
        // an export cut off in a way rbxport can't settle: said so, then "Restore anyway" sets it aside
        std::fs::create_dir_all(stick.join(".rbxport-publication/Contents")).unwrap();
        std::fs::write(stick.join(".rbxport-publication/publication.json"), b"not json").unwrap();
        let e = restore(&st, &before_saturday, &[]).unwrap_err();
        assert!(e.starts_with(STUCK), "{e}");
        assert!(remove_unlisted(&st, &[]).is_err()); // nothing is taken off a stick in that state
        let r = restore_with(&st, &before_saturday, &[], true).unwrap();
        assert!(r.set_aside.as_deref().is_some_and(|p| p.contains("set-aside-")), "{r:?}");
        assert!(!rbl_export::recovery_pending(&stick));
        let aside = std::fs::read_dir(own_dir(&st)).unwrap().flatten().any(|d| d.file_name().to_string_lossy().starts_with("set-aside-"));
        assert!(aside);
    }

    #[test]
    fn stick_errors_in_plain_words() {
        let gone = if cfg!(windows) { "Could not publish x: (os error 1167)" } else { "Could not publish x: Input/output error (os error 5)" };
        assert!(plain_error(gone).unwrap().contains("pulled out"));
        assert!(plain_error("Could not create a staging folder: Read-only file system (os error 30) at path \"/s/.rbxport-staging-a\"").unwrap().contains("read-only"));
        assert!(plain_error("No space left on device (os error 28)").unwrap().contains("full"));
        let stuck = plain_error("the stick has an unfinished export that couldn't be settled (Publication target appeared at Contents/a.mp3; recovery data was retained)").unwrap();
        assert!(stuck.starts_with(STUCK) && stuck.contains("Restore anyway"));
        assert!(plain_error("USB sync conflict: Cannot read Device Library: file is too small to be a DeviceSQL database.").unwrap().contains("backup"));
        // plain text stays as it is, and unknown errors only lose rbxport's jargon
        for p in [gone, "No space left on device (os error 28)", "Could not create the folder: Read-only file system"] {
            let once = plain_or_cleaned(p);
            assert_eq!(plain_or_cleaned(&once), once);
        }
        assert_eq!(
            plain_or_cleaned("USB sync conflict: Publication failed: needs 208005504 bytes; recovery required: x"),
            format!("needs {}", paths::human(208_005_504))
        );
    }

    #[test]
    fn songs_clearly_too_big_for_a_stick_are_told_apart() {
        let tmp = tempfile::tempdir().unwrap();
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(stick.join("Contents/A")).unwrap();
        std::fs::write(stick.join("Contents/A/on.mp3"), vec![0u8; 1000]).unwrap();
        let song = |name: &str, n: usize| {
            let p = tmp.path().join(name);
            std::fs::write(&p, vec![0u8; n]).unwrap();
            Song { path: p.to_string_lossy().into_owned(), artist: String::new(), title: String::new(), album: String::new() }
        };
        let songs = [song("on.mp3", 1000), song("new.flac", 5000)];
        let st = stick.to_string_lossy();
        assert_eq!(least_space(&st, &songs, false), 5000); // the one already there counts nothing
        assert_eq!(least_space(&st, &songs, true), 1000);
    }

    #[test]
    fn backups_keep_the_first_and_never_lose_the_one_being_restored() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let songs = setup(tmp.path());
        let stick = tmp.path().join("stick");
        std::fs::create_dir_all(&stick).unwrap();
        let st = stick.to_string_lossy().into_owned();
        export_set(&st, "One", &songs[..1], None, &[], &|_| {}).unwrap();
        let mut made = Vec::new();
        for _ in 0..14 {
            let b = backup(&st).unwrap().unwrap();
            drop_partials(&st);
            made.push(b);
        }
        // none is deleted unasked; a tidy keeps the first, the newest and the one protected
        assert_eq!(list_backups(&st).len(), 14);
        assert_eq!(tidy_plan(&list_backups(&st), KEEP_BACKUPS, &[]).len(), 4);
        assert!(!tidy_plan(&list_backups(&st), 3, &[&made[5]]).contains(&made[5]));
        assert_eq!(backup_sizes(&st).len(), 14);
        assert!(tidy_backups(&st, 1, &[]).is_err());
        assert_eq!(tidy_backups(&st, KEEP_BACKUPS, &[]).unwrap().0, 4);
        let all = list_backups(&st);
        assert_eq!(all.len(), KEEP_BACKUPS);
        assert_eq!(all.last(), made.first(), "the first backup is kept");
        assert_eq!(all[0], *made.last().unwrap());
        // restoring the oldest while the list is full: the backup made first doesn't push it out
        let oldest = all.last().unwrap().clone();
        restore(&st, &oldest, &[]).unwrap();
        assert!(list_backups(&st).contains(&oldest));
        assert!(list_backups(&st).len() <= KEEP_BACKUPS + 1);
        // an export that changes nothing leaves the backups as they were
        let now = list_backups(&st);
        export_set(&st, "One", &songs[..1], None, &[], &|_| {}).unwrap();
        assert_eq!(list_backups(&st), now);
        assert!(stick.join("PIONEER/rekordbox/export.pdb").is_file());
        // a song that can't be read is left out and listed; the rest go on
        let bad = tmp.path().join("src/Broken - Song.wav");
        std::fs::write(&bad, b"RIFF....WAVEfmt nonsense").unwrap();
        let mut set = songs[..2].to_vec();
        set.push(Song { path: bad.to_string_lossy().into_owned(), artist: "Broken".into(), title: "Song".into(), album: String::new() });
        let r = export_set(&st, "Two", &set, None, &[], &|_| {}).unwrap();
        assert_eq!(r.tracks, 2);
        assert_eq!(r.errors.len(), 1, "{r:?}");
        // a damaged file of a kind dubplate reads is reported as unreadable, never as needing
        // ffmpeg installed (with ffmpeg there, it says ffmpeg couldn't read it either)
        let why = &r.errors[0].1;
        assert!(why.contains("can't read the audio") && !why.contains("ffmpeg installed") && !why.contains("can't decode this file itself"), "{r:?}");
        if crate::copy::ffmpeg_path().0.is_some() {
            assert!(r.errors[0].1.contains("ffmpeg couldn't read it either"), "{r:?}");
            // and no copy is left behind for it
            let decoded = Path::new(&paths::app_dir()).join("decoded");
            assert!(!walk(&decoded).iter().any(|f| f.to_string_lossy().contains("Broken")), "{:?}", walk(&decoded));
        }
        // a restore cut off between its renames: the next run puts the old library back first
        let pioneer = stick.join("PIONEER");
        let work = stick.join(".dubplate/restore");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("root"), "PIONEER").unwrap();
        std::fs::rename(pioneer.join("rekordbox"), work.join("old-rekordbox")).unwrap();
        copy_library_dir("rekordbox", &work.join("old-rekordbox"), &work.join("new-rbxport"), false).unwrap(); // a staged leftover
        copy_library_dir("rekordbox", &work.join("old-rekordbox"), &pioneer.join("rekordbox"), false).unwrap(); // half put in place
        std::fs::write(pioneer.join("rekordbox/marker"), b"half").unwrap();
        let before_recover = list_backups(&st);
        recover(&st).unwrap();
        assert!(pioneer.join("rekordbox/export.pdb").is_file() && !pioneer.join("rekordbox/marker").exists() && !work.exists());
        // what was in the library's place wasn't a backup's copy, so it was kept before being set aside
        let newest = list_backups(&st)[0].clone();
        assert!(!before_recover.contains(&newest));
        let api = Path::new(&backups_base(&stick_id(&st, false).unwrap().unwrap())).join(&newest);
        assert!(api.join("rekordbox/marker").is_file());
        assert!(rbl_export::verify(&stick).unwrap().is_ok());
        // a library folder the cut-off restore added where the stick had none is taken out again
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(work.join("root"), "PIONEER").unwrap();
        std::fs::write(work.join("added-rbxport"), b"").unwrap();
        std::fs::rename(pioneer.join("rbxport"), stick.join("keep-rbxport")).unwrap();
        std::fs::create_dir_all(pioneer.join("rbxport")).unwrap(); // the backup's, put in place
        std::fs::create_dir_all(work.join("half-rbxport")).unwrap(); // left by an earlier attempt
        recover(&st).unwrap();
        assert!(!pioneer.join("rbxport").exists() && !work.exists());
        std::fs::rename(stick.join("keep-rbxport"), pioneer.join("rbxport")).unwrap();
        // rbxport's safekeeping left in a finished restore's folder goes back to the stick
        let left = stick.join(".dubplate/restore-done-9/old-rbxport/recovered-1");
        std::fs::create_dir_all(&left).unwrap();
        std::fs::write(left.join("theirs.bin"), b"keep me").unwrap();
        settle(&st).unwrap();
        assert_eq!(std::fs::read(pioneer.join("rbxport/recovered-1/theirs.bin")).unwrap(), b"keep me");
        assert!(!stick.join(".dubplate/restore-done-9").exists());
        rbl_core::durable::remove_tree(&pioneer.join("rbxport/recovered-1")).unwrap();
        // ...and one whose swap had finished stands (only its leftovers go)
        let done = stick.join(".dubplate/restore-done-123");
        std::fs::create_dir_all(done.join("old-rekordbox")).unwrap();
        std::fs::write(pioneer.join("rekordbox/marker"), b"restored").unwrap();
        settle(&st).unwrap();
        assert!(pioneer.join("rekordbox/marker").is_file() && !done.exists());
        std::fs::remove_file(pioneer.join("rekordbox/marker")).unwrap();
        // a set re-sent without a song takes it off the stick (as rekordbox does); restoring the
        // set from before says it's gone rather than pretending
        let other = tmp.path().join("stick2");
        std::fs::create_dir_all(&other).unwrap();
        let o = other.to_string_lossy().into_owned();
        export_set(&o, "A", &songs[..2], None, &[], &|_| {}).unwrap();
        // replacing a set: the new song counts as copied even though another left the stick
        let r = export_set(&o, "A", &songs[1..], None, &[], &|_| {}).unwrap();
        assert_eq!((r.tracks, r.copied, r.reused), (2, 1, 1), "{r:?}");
        let b = r.backup.unwrap();
        assert_eq!(walk_files(&other.join("Contents")).len(), 2);
        let back = restore(&o, &b, &[]).unwrap();
        assert_eq!(back.missing.len(), 1, "{back:?}");
        assert!(back.problem.is_none(), "removed songs are reported as missing, not as a problem: {back:?}");
        // two sticks keep their own backups
        assert_ne!(stick_id(&st, false).unwrap(), stick_id(&o, false).unwrap());
        assert_eq!(list_backups(&o).len(), 2); // before the second A, and before the restore
        // a copy of a stick (same files, another stick's serial) is a stick of its own
        let idf = other.join(".dubplate/stick-id");
        let id = stick_id(&o, false).unwrap().unwrap();
        std::fs::write(&idf, format!("{id}\nNOT-THIS-STICK\n")).unwrap();
        if volume_serial(&o).is_some() {
            assert_eq!(stick_id(&o, false).unwrap(), None);
            assert!(list_backups(&o).is_empty());
            assert_ne!(stick_id(&o, true).unwrap().unwrap(), id);
        }
        // a stick written by older rekordbox (export.pdb only): dubplate adds to it, and putting
        // the first backup back is fine, not "a problem"
        let old = tmp.path().join("stick3");
        std::fs::create_dir_all(&old).unwrap();
        let ol = old.to_string_lossy().into_owned();
        export_set(&ol, "Old", &songs[..1], None, &[], &|_| {}).unwrap();
        std::fs::remove_file(old.join("PIONEER/rekordbox/exportLibrary.db")).unwrap();
        let _ = std::fs::remove_dir_all(old.join("PIONEER/rbxport"));
        assert!(has_library(&ol));
        let r = export_set(&ol, "New", &songs[1..2], None, &[], &|_| {}).unwrap();
        let first = r.backup.expect("the old library was backed up");
        let back = restore(&ol, &first, &[]).unwrap();
        assert!(back.problem.is_none(), "{back:?}");
        assert!(!old.join("PIONEER/rekordbox/exportLibrary.db").exists());
        // nothing readable: an error, and no backup used up
        let n = list_backups(&st).len();
        assert!(export_set(&st, "Three", &set[2..], None, &[], &|_| {}).is_err());
        assert_eq!(list_backups(&st).len(), n);
    }
}

