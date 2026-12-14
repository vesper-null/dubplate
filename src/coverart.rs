//! Cover art: pictures from the Cover Art Archive (MusicBrainz's), sized for the library or for
//! old decks, and the pictures a change took out, kept so it can be undone.
//!
//! The library gets pictures up to 1200 px (sharp everywhere, not a 5 MB scan in every song).
//! A plain USB stick can get a smaller copy for older decks: one baseline JPEG, at most 500 px,
//! which every player that shows cover art reads; the song in the library stays as it is.

use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader};

use crate::paths;

/// the largest side of a picture put in a song in the library
pub const LIBRARY_PX: u32 = 1200;
/// the largest side of a picture on a stick for older decks
pub const DECK_PX: u32 = 500;
/// a picture on a stick for older decks is no bigger than this
const DECK_BYTES: usize = 200 << 10;
/// a picture from a file, before it's made smaller
const MOST_BYTES: usize = 40 << 20;

/// a picture ready to go into a song
#[derive(Debug, Clone, PartialEq)]
pub struct Pic {
    pub data: Vec<u8>,
    pub mime: &'static str,
    pub w: u32,
    pub h: u32,
}

/// the kind of picture, from its first bytes: JPEG or PNG (the two every player reads)
pub fn sniff(d: &[u8]) -> Option<&'static str> {
    match d {
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        _ => None,
    }
}

fn reader(d: &[u8]) -> Result<ImageReader<Cursor<&[u8]>>, String> {
    let mut r = ImageReader::new(Cursor::new(d));
    r.set_format(match sniff(d) {
        Some("image/png") => image::ImageFormat::Png,
        Some(_) => image::ImageFormat::Jpeg,
        None => return Err("It isn't a JPEG or PNG picture.".into()),
    });
    Ok(r)
}

/// the picture, turned the way its camera says it's meant to be seen (decks ignore that note)
fn decode(d: &[u8]) -> Result<DynamicImage, String> {
    let bad = |e: image::ImageError| format!("The picture can't be read ({e}).");
    let mut dec = reader(d)?.into_decoder().map_err(bad)?;
    let turn = dec.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(dec).map_err(bad)?;
    img.apply_orientation(turn);
    Ok(img)
}

/// the picture is stored turned (a camera's note says how to show it)
fn turned(d: &[u8]) -> bool {
    reader(d).ok().and_then(|r| r.into_decoder().ok()).and_then(|mut dec| dec.orientation().ok()).is_some_and(|o| o != Orientation::NoTransforms)
}

/// a picture's width and height, read from its header
fn size_of(d: &[u8]) -> Result<(u32, u32), String> {
    reader(d)?.into_dimensions().map_err(|e| format!("The picture can't be read ({e})."))
}

/// a baseline JPEG of the picture, its largest side at most `px` (never made larger)
fn jpeg(img: &DynamicImage, px: u32, quality: u8) -> Result<Pic, String> {
    let img = if img.width().max(img.height()) > px { img.resize(px, px, FilterType::Lanczos3) } else { img.clone() };
    let rgb = img.to_rgb8();
    let mut data = Vec::new();
    JpegEncoder::new_with_quality(&mut data, quality).encode_image(&rgb).map_err(|e| format!("The picture couldn't be made ({e})."))?;
    Ok(Pic { data, mime: "image/jpeg", w: rgb.width(), h: rgb.height() })
}

/// a picture for a song in the library: kept as it is when it's a JPEG or PNG up to 1200 px,
/// else made into a 1200 px JPEG
pub fn for_library(data: Vec<u8>) -> Result<Pic, String> {
    if data.len() > MOST_BYTES {
        return Err("The picture is too big (over 40 MB).".into());
    }
    let mime = sniff(&data).ok_or("Use a JPEG or PNG picture.")?;
    let (w, h) = size_of(&data)?;
    if w == 0 || h == 0 {
        return Err("The picture is empty.".into());
    }
    if w.max(h) <= LIBRARY_PX && data.len() <= 3 << 20 && !turned(&data) {
        // read once to be sure it isn't broken
        decode(&data)?;
        return Ok(Pic { data, mime, w, h });
    }
    jpeg(&decode(&data)?, LIBRARY_PX, 90)
}

/// a JPEG written in one pass (baseline), not progressive: older decks show only those
fn baseline(d: &[u8]) -> bool {
    let mut i = 2;
    while i + 4 <= d.len() && d[i] == 0xFF {
        let m = d[i + 1];
        if (0xC0..=0xCF).contains(&m) && !matches!(m, 0xC4 | 0xC8 | 0xCC) {
            return matches!(m, 0xC0 | 0xC1);
        }
        if m == 0xD8 || (0xD0..=0xD7).contains(&m) || m == 0x01 {
            i += 2;
            continue;
        }
        i += 2 + usize::from(u16::from_be_bytes([d[i + 2], d[i + 3]]));
    }
    false
}

/// the picture older decks read (a baseline JPEG, at most 500 px and 200 KB). None: it already is
/// one. Err: it can't be read (the song's copy then keeps it as it is).
pub fn for_decks(d: &[u8]) -> Result<Option<Pic>, String> {
    if sniff(d) == Some("image/jpeg") && d.len() <= DECK_BYTES && baseline(d) && !turned(d) && size_of(d).is_ok_and(|(w, h)| w.max(h) <= DECK_PX) {
        return Ok(None);
    }
    let img = decode(d)?;
    for q in [85, 75, 60] {
        let p = jpeg(&img, DECK_PX, q)?;
        if p.data.len() <= DECK_BYTES {
            return Ok(Some(p));
        }
    }
    jpeg(&img, DECK_PX / 2, 75).map(Some)
}

// ---------------------------------------------------------------------- the Cover Art Archive

/// a MusicBrainz release id (a UUID), the only thing put in the address
pub fn release_ok(id: &str) -> bool {
    id.len() == 36 && id.chars().enumerate().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == '-' } else { c.is_ascii_hexdigit() })
}

static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        // only the program's name and version are sent
        .user_agent(&format!("dubplate/{}", env!("CARGO_PKG_VERSION")))
        .build()
});

/// a release's front cover from the Cover Art Archive, `px` wide (250, 500 or 1200). None: it
/// has none there.
pub fn front(release: &str, px: u32) -> Result<Option<Vec<u8>>, String> {
    if !release_ok(release) {
        return Err("That isn't a MusicBrainz release.".into());
    }
    let base = std::env::var("DUBPLATE_COVERART_URL").unwrap_or_else(|_| "https://coverartarchive.org".into());
    match AGENT.get(&format!("{base}/release/{release}/front-{px}")).call() {
        Ok(r) => {
            let mut data = Vec::new();
            r.into_reader().take(MOST_BYTES as u64 + 1).read_to_end(&mut data).map_err(|e| format!("The cover art didn't arrive whole ({}).", e.kind()))?;
            if data.len() > MOST_BYTES || sniff(&data).is_none() {
                return Err("The Cover Art Archive sent something that isn't a JPEG or PNG picture.".into());
            }
            Ok(Some(data))
        }
        Err(ureq::Error::Status(404, _)) => Ok(None),
        Err(ureq::Error::Status(c, _)) => Err(format!("The Cover Art Archive answered {c}; try again later.")),
        // only the kind of problem
        Err(ureq::Error::Transport(t)) => Err(format!("Couldn't reach the Cover Art Archive: {}.", t.kind())),
    }
}

/// a release's small cover (None: it has none)
type Thumb = Option<Arc<Vec<u8>>>;

/// small covers already fetched for the page
static THUMBS: LazyLock<Mutex<HashMap<String, Thumb>>> = LazyLock::new(Default::default);

/// a release's small front cover, for the page (fetched once while dubplate runs)
pub fn thumb(release: &str) -> Result<Thumb, String> {
    if let Some(t) = THUMBS.lock().unwrap_or_else(PoisonError::into_inner).get(release) {
        return Ok(t.clone());
    }
    let t = front(release, 250)?.map(Arc::new);
    let mut all = THUMBS.lock().unwrap_or_else(PoisonError::into_inner);
    if all.len() >= 600 {
        all.clear();
    }
    all.insert(release.to_string(), t.clone());
    Ok(t)
}

/// a picture the page sent (base64, as a data: address's part after the comma)
pub fn base64(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        } as u32)
    };
    let s = s.rsplit(',').next()?.trim_end_matches('=');
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace()) {
        acc = (acc << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

// ------------------------------------------------------- pictures kept so a change can be undone

#[cfg(test)]
thread_local! {
    /// a test's own folder for kept pictures (tests run side by side, each on its own thread)
    pub static TEST_DIR: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// where pictures a change took out (or put in) are kept, while Recent changes can undo it
fn kept_dir() -> String {
    #[cfg(test)]
    if let Some(d) = TEST_DIR.with(|d| d.borrow().clone()) {
        return d;
    }
    paths::join(&paths::app_dir(), "cover-art-undo")
}

/// keep a song's cover pictures as its file holds them; their name ("" for none)
pub fn keep(pics: &[Vec<u8>]) -> Result<String, String> {
    if pics.is_empty() {
        return Ok(String::new());
    }
    use sha2::Digest;
    let mut all = Vec::new();
    for p in pics {
        all.extend((p.len() as u32).to_le_bytes());
        all.extend(p);
    }
    let name: String = sha2::Sha256::digest(&all)[..16].iter().map(|b| format!("{b:02x}")).collect();
    let dir = kept_dir();
    let file = paths::join(&dir, &format!("{name}.pics"));
    if !paths::exists(&file) {
        std::fs::create_dir_all(&dir).map_err(|e| format!("dubplate can't keep the old cover art for undo ({e})."))?;
        let tmp = format!("{file}.part");
        std::fs::write(&tmp, &all).and_then(|()| std::fs::rename(&tmp, &file)).map_err(|e| format!("dubplate can't keep the old cover art for undo ({e})."))?;
    }
    Ok(name)
}

/// the pictures kept under that name
pub fn kept(name: &str) -> Result<Vec<Vec<u8>>, String> {
    if name.is_empty() {
        return Ok(vec![]);
    }
    let gone = || "The cover art it had isn't kept any more.".to_string();
    if name.len() != 32 || !name.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(gone());
    }
    let all = std::fs::read(paths::join(&kept_dir(), &format!("{name}.pics"))).map_err(|_| gone())?;
    let mut out = Vec::new();
    let mut i = 0;
    while i + 4 <= all.len() {
        let n = u32::from_le_bytes([all[i], all[i + 1], all[i + 2], all[i + 3]]) as usize;
        out.push(all.get(i + 4..i + 4 + n).ok_or_else(gone)?.to_vec());
        i += 4 + n;
    }
    Ok(out)
}

/// let go of kept pictures no change in Recent changes needs any more
pub fn tidy(needed: &[String]) {
    let Ok(rd) = std::fs::read_dir(kept_dir()) else { return };
    let old = std::time::SystemTime::now() - Duration::from_secs(3600);
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        let stem = n.trim_end_matches(".part").trim_end_matches(".pics");
        // (one written in the last hour may belong to a change still being made)
        let young = e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t > old);
        if !young && !needed.iter().any(|k| k == stem) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: u32, h: u32, png: bool) -> Vec<u8> {
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 90])));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, if png { image::ImageFormat::Png } else { image::ImageFormat::Jpeg }).unwrap();
        out.into_inner()
    }

    #[test]
    fn library_pictures_are_kept_or_made_1200() {
        let small = picture(600, 600, false);
        assert_eq!(for_library(small.clone()).unwrap().data, small);
        let png = picture(300, 200, true);
        let p = for_library(png.clone()).unwrap();
        assert_eq!((p.mime, p.data == png, p.w, p.h), ("image/png", true, 300, 200));
        let big = for_library(picture(3000, 2000, true)).unwrap();
        assert_eq!((big.mime, big.w, big.h), ("image/jpeg", 1200, 800));
        assert!(baseline(&big.data));
        assert!(for_library(b"GIF89a....".to_vec()).is_err());
        assert!(for_library(vec![0xff, 0xd8, 0xff, 0xe0, 0, 4]).is_err());
    }

    #[test]
    fn deck_pictures_are_small_baseline_jpegs() {
        let ok = picture(500, 500, false);
        assert!(baseline(&ok));
        assert_eq!(for_decks(&ok).unwrap(), None);
        let p = for_decks(&picture(1400, 1400, true)).unwrap().unwrap();
        assert_eq!((p.mime, p.w, p.h), ("image/jpeg", 500, 500));
        assert!(baseline(&p.data) && p.data.len() <= DECK_BYTES);
        // a progressive JPEG (SOF2) is made again
        let mut prog = ok.clone();
        let at = prog.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        prog[at + 1] = 0xC2;
        assert!(!baseline(&prog));
    }

    #[test]
    fn release_ids_and_kept_pictures() {
        assert!(release_ok("76df3287-6cda-33eb-8e9a-044b5e15ffdd"));
        assert!(!release_ok("../../etc/passwd-0000-0000-000000000000"));
        assert_eq!(keep(&[]).unwrap(), "");
        assert_eq!(kept("").unwrap(), Vec::<Vec<u8>>::new());
        assert!(kept("not-a-name").is_err());
        assert_eq!(base64("data:image/png;base64,aGVsbG8gd29ybGQ=").unwrap(), b"hello world");
        assert_eq!(base64("AP8A/w==").unwrap(), [0, 255, 0, 255]);
        assert!(base64("a*b").is_none());
    }
}
