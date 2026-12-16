//! Where each DJ app's timeline starts in an MP3, against the decks'.
//!
//! An MP3 often begins with a tag frame (Xing, Info or VBRI: the encoder's notes, no music), and
//! programs disagree about whether it takes up time. The decks count it as one frame of silence
//! when it matches the audio after it, and start after it when it doesn't (rbxport's
//! `rbl_core::mpeg`, worked out from rekordbox and checked against 200 sticks' waveforms). The
//! DJ apps each do their own thing, so their beat grids and cue points go onto a stick moved by
//! one frame (1,152 samples: 26 ms at 44.1 kHz) on about one MP3 in four.
//!
//! Against symphonia (which skips a tag frame, and nothing else):
//! - Mixxx skips the first frame whatever it is: measured on 747 MP3s from a Mixxx library
//!   against the stick analyser's beats (`rekordbox::tests::mp3_lead_proof`): 26 ms apart on
//!   files whose tag frame the decks keep, and on files with no tag frame; 0 where the decks
//!   start after the tag frame.
//! - Serato is one frame later than Mixxx on every MP3 (Mixxx's own correction for Serato's cue
//!   points, `SeratoTags::guessTimingOffsetMillis`), so it keeps the tag frame's place.
//! - Traktor the same: that is dj-data-converter's published Traktor-to-rekordbox rule (26 ms on
//!   a tag frame without a valid LAME tag, which are the ones the decks start after; 0 on the
//!   rest).
//! - rekordbox's times are the decks' already. VirtualDJ hasn't been measured, so its go on
//!   unchanged.
//!
//! Engine DJ counts from an MP3's first sound, as a gapless decode does: no tag frame, no
//! encoder delay ([`engine_lead_ms`]).

use std::io::{Read, Seek, SeekFrom};

/// what the start of an MP3 says
#[derive(Debug, Clone, Copy, PartialEq)]
struct Head {
    /// it begins with a Xing, Info or VBRI frame
    tag_frame: bool,
    /// samples in a frame: 1,152 (MPEG-1) or 576
    frame: u32,
    sample_rate: u32,
}

/// the first frame of an MPEG Layer III stream, found the way rbxport finds it: a frame header
/// followed by another of the same version, layer and sample rate
fn head(bytes: &[u8]) -> Option<Head> {
    // (version, layer bits, sample rate index, channel mode, length, samples, rate)
    let parse = |at: usize| -> Option<(u8, u8, u8, u8, usize, u32, u32)> {
        let [a, b, c, d] = *bytes.get(at..at + 4)? else { return None };
        if a != 0xFF || b & 0xE0 != 0xE0 {
            return None;
        }
        let (version, layer, sri) = ((b >> 3) & 3, (b >> 1) & 3, (c >> 2) & 3);
        if version == 1 || layer != 1 || sri == 3 {
            return None;
        }
        let kbps: [u32; 15] = if version == 3 {
            [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320]
        } else {
            [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]
        };
        let bitrate = *kbps.get(usize::from(c >> 4))?;
        if bitrate == 0 {
            return None;
        }
        let rate = [44_100u32, 48_000, 32_000][usize::from(sri)] >> [2, 0, 1, 0][usize::from(version)];
        let samples = if version == 3 { 1152 } else { 576 };
        let length = (samples / 8 * bitrate * 1000 / rate) as usize + usize::from((c >> 1) & 1);
        Some((version, layer, sri, d >> 6, length, samples, rate))
    };
    let at = (0..bytes.len()).find(|&at| {
        parse(at).is_some_and(|h| parse(at + h.4).is_some_and(|n| (n.0, n.1, n.2) == (h.0, h.1, h.2)))
    })?;
    let (version, _, _, mode, length, frame, sample_rate) = parse(at)?;
    let frame_bytes = bytes.get(at..at + length).unwrap_or(&bytes[at..]);
    let side = match (version == 3, mode == 3) {
        (true, false) => 32,
        (true, true) | (false, false) => 17,
        (false, true) => 9,
    };
    let tag = frame_bytes.get(4 + side..8 + side);
    let tag_frame = if matches!(tag, Some(b"Xing" | b"Info")) {
        frame_bytes.get(4..4 + side).is_some_and(|s| s.iter().all(|&b| b == 0))
    } else {
        frame_bytes.get(36..40) == Some(b"VBRI")
    };
    Some(Head { tag_frame, frame, sample_rate })
}

/// the first 64 KB after any ID3v2 tags
fn start_of<R: Read + Seek>(r: &mut R) -> std::io::Result<Vec<u8>> {
    let mut at = 0u64;
    loop {
        r.seek(SeekFrom::Start(at))?;
        let mut tag = [0u8; 10];
        if r.read(&mut tag)? < 10 || &tag[..3] != b"ID3" {
            break;
        }
        let size = tag[6..10].iter().fold(0u64, |s, &b| (s << 7) | u64::from(b & 0x7F));
        at += 10 + size + if tag[5] & 0x10 == 0 { 0 } else { 10 };
    }
    r.seek(SeekFrom::Start(at))?;
    let mut bytes = Vec::with_capacity(64 * 1024);
    r.take(64 * 1024).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// frames an app's timeline runs ahead of symphonia's; None where its times are the decks' or
/// aren't known
fn app_frames(app: &str, tag_frame: bool) -> Option<i64> {
    match app {
        "Mixxx" => Some(if tag_frame { 0 } else { -1 }),
        "Traktor" | "Serato" => Some(i64::from(tag_frame)),
        _ => None,
    }
}

/// what to add to an app's times in this file, in ms, for them to land on the same audio on
/// the decks (0 for anything but an MP3 the app and the decks count differently)
fn shift_in<R: Read + Seek>(r: &mut R, app: &str) -> f64 {
    let Ok(bytes) = start_of(r) else { return 0.0 };
    let Some(h) = head(&bytes) else { return 0.0 };
    let Some(app) = app_frames(app, h.tag_frame) else { return 0.0 };
    let decks = rbl_core::mpeg::rekordbox_lead_frames(r);
    let frames = decks - app * i64::from(h.frame);
    frames as f64 * 1000.0 / f64::from(h.sample_rate)
}

/// an app's beat grid and cue points for a song, on the decks' timeline: moved when the song is
/// an MP3 the app counts differently, otherwise as they are
pub fn on_deck_timeline<'a>(path: &str, app: &str, e: &'a crate::traktor::Entry) -> std::borrow::Cow<'a, crate::traktor::Entry> {
    use std::borrow::Cow;
    if !path.to_ascii_lowercase().ends_with(".mp3") || (e.grid_ms.is_none() && e.cues.is_empty()) {
        return Cow::Borrowed(e);
    }
    let ms = if app == "Engine DJ" {
        engine_lead_ms(std::path::Path::new(path))
    } else {
        let Ok(mut f) = std::fs::File::open(path) else { return Cow::Borrowed(e) };
        shift_in(&mut f, app)
    };
    if ms == 0.0 {
        return Cow::Borrowed(e);
    }
    Cow::Owned(moved(e, ms))
}

/// a song's beat grid and cue points, `ms` later
pub fn moved(e: &crate::traktor::Entry, ms: f64) -> crate::traktor::Entry {
    let mut moved = e.clone();
    moved.grid_ms = moved.grid_ms.map(|g| g + ms);
    for c in &mut moved.cues {
        c.start_ms += ms;
    }
    moved
}

/// How far, in ms, the decks' timeline for a file runs ahead of its audio as a conversion reads
/// it. A conversion decodes gapless: it drops an MP3's encoder delay and the decoder's 529
/// samples, which the decks play (as rbxport's analysis does). The decks also count a tag frame
/// as a frame of silence where `rbl_core::mpeg` says so. A LAME MP3 at 44.1 kHz: 1,152 + 576 +
/// 529 samples, 51 ms. 0 for WAV, AIFF, FLAC and anything that can't be read.
pub fn deck_lead_ms(path: &std::path::Path) -> f64 {
    use symphonia::core::{codecs::CODEC_TYPE_MP3, formats::FormatOptions, io::MediaSourceStream, meta::MetadataOptions, probe::Hint};
    let Ok(f) = std::fs::File::open(path) else { return 0.0 };
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let stream = MediaSourceStream::new(Box::new(f), Default::default());
    let options = FormatOptions { enable_gapless: true, ..Default::default() };
    let Ok(probed) = symphonia::default::get_probe().format(&hint, stream, &options, &MetadataOptions::default()) else { return 0.0 };
    let Some(track) = probed.format.default_track() else { return 0.0 };
    let p = &track.codec_params;
    let Some(rate) = p.sample_rate.filter(|r| *r > 0) else { return 0.0 };
    let lead = if p.codec == CODEC_TYPE_MP3 {
        std::fs::File::open(path).map_or(0, |mut f| rbl_core::mpeg::rekordbox_lead_frames(&mut f))
    } else {
        0
    };
    (lead + i64::from(p.delay.unwrap_or(0))) as f64 * 1000.0 / f64::from(rate)
}

/// How far, in ms, the decks' timeline for an MP3 runs ahead of Engine DJ's. Engine counts from
/// the first sound, as a gapless decode does: it drops the tag frame, the encoder delay and the
/// decoder's 529 samples, all of which the decks play, so this is [`deck_lead_ms`]. Measured on
/// a Denon SC LIVE 4 (Engine 5.3) with click tracks against rekordbox's own analysis: 2,257
/// samples for a LAME MP3, 1,105 for an ffmpeg one, 0 with no tag frame (EngineX-OS issue 318
/// on GitHub). 0 for anything but an MP3. Only the start of the audio is read: the tags before
/// it are skipped (they can hold a megabyte of cover art, and a stick has hundreds of songs).
pub fn engine_lead_ms(path: &std::path::Path) -> f64 {
    use symphonia::core::{formats::FormatOptions, io::MediaSourceStream, meta::MetadataOptions, probe::Hint};
    if !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp3")) {
        return 0.0;
    }
    let Ok(mut f) = std::fs::File::open(path) else { return 0.0 };
    let Ok(start) = start_of(&mut f) else { return 0.0 };
    let lead = rbl_core::mpeg::rekordbox_lead_frames(&mut f);
    let stream = MediaSourceStream::new(Box::new(std::io::Cursor::new(start)), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("mp3");
    let options = FormatOptions { enable_gapless: true, ..Default::default() };
    let Ok(probed) = symphonia::default::get_probe().format(&hint, stream, &options, &MetadataOptions::default()) else { return 0.0 };
    let Some(p) = probed.format.default_track().map(|t| &t.codec_params) else { return 0.0 };
    let Some(rate) = p.sample_rate.filter(|r| *r > 0) else { return 0.0 };
    (lead + i64::from(p.delay.unwrap_or(0))) as f64 * 1000.0 / f64::from(rate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// an MPEG-1 Layer III frame at 128 kbit/s and 44.1 kHz (417 bytes), in `mode` (0 stereo,
    /// 1 joint stereo), with `tag` straight after its zeroed side information
    fn frame(mode: u8, tag: &[u8]) -> Vec<u8> {
        let mut f = vec![0xFF, 0xFB, 0x90, mode << 6];
        f.resize(417, 0);
        f[36..36 + tag.len()].copy_from_slice(tag);
        f
    }

    fn mp3(first: Vec<u8>, mode: u8) -> Cursor<Vec<u8>> {
        let mut b = b"ID3\x04\x00\x00\x00\x00\x00\x05hello".to_vec();
        b.extend(first);
        for _ in 0..8 {
            b.extend(frame(mode, b""));
        }
        Cursor::new(b)
    }

    const FRAME_MS: f64 = 1152.0 * 1000.0 / 44_100.0;

    #[test]
    fn each_app_lands_on_the_decks() {
        // a LAME file: an Info frame like the audio after it, which the decks play as silence
        let lame = || mp3(frame(1, b"Info"), 1);
        // an ffmpeg file: the Info frame says stereo over joint-stereo audio, the decks start after it
        let ffmpeg = || mp3(frame(0, b"Info"), 1);
        // no tag frame at all
        let plain = || mp3(frame(1, b""), 1);
        let close = |a: f64, b: f64| (a - b).abs() < 0.01;
        assert!(close(shift_in(&mut lame(), "Mixxx"), FRAME_MS));
        assert!(close(shift_in(&mut ffmpeg(), "Mixxx"), 0.0));
        assert!(close(shift_in(&mut plain(), "Mixxx"), FRAME_MS));
        for app in ["Traktor", "Serato"] {
            assert!(close(shift_in(&mut lame(), app), 0.0));
            assert!(close(shift_in(&mut ffmpeg(), app), -FRAME_MS));
            assert!(close(shift_in(&mut plain(), app), 0.0));
        }
        for app in ["rekordbox", "VirtualDJ"] {
            assert!(close(shift_in(&mut lame(), app), 0.0));
            assert!(close(shift_in(&mut ffmpeg(), app), 0.0));
        }
        // not an MP3 at all
        assert!(close(shift_in(&mut Cursor::new(b"fLaC\0\0\0\x22".to_vec()), "Mixxx"), 0.0));
    }

    #[test]
    fn grid_and_cues_move_together() {
        let dir = std::env::temp_dir().join(format!("dubplate-mp3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.mp3");
        std::fs::write(&path, mp3(frame(1, b"Info"), 1).into_inner()).unwrap();
        let p = path.to_string_lossy();
        let e = crate::traktor::Entry {
            grid_ms: Some(100.0),
            cues: vec![crate::traktor::Cue { name: String::new(), kind: 0, start_ms: 1000.0, len_ms: 500.0, hotcue: Some(0), color: None }],
            ..Default::default()
        };
        let m = on_deck_timeline(&p, "Mixxx", &e);
        assert!((m.grid_ms.unwrap() - (100.0 + FRAME_MS)).abs() < 0.01);
        assert!((m.cues[0].start_ms - (1000.0 + FRAME_MS)).abs() < 0.01);
        assert_eq!(m.cues[0].len_ms, 500.0);
        assert!(matches!(on_deck_timeline(&p, "Traktor", &e), std::borrow::Cow::Borrowed(_)));
        // Engine DJ counts from after the tag frame (no LAME delay in this one): a frame later
        let m = on_deck_timeline(&p, "Engine DJ", &e);
        assert!((m.grid_ms.unwrap() - (100.0 + FRAME_MS)).abs() < 0.01, "{:?}", m.grid_ms);
        assert!(matches!(on_deck_timeline(&p.replace(".mp3", ".flac"), "Mixxx", &e), std::borrow::Cow::Borrowed(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
