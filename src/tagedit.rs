//! Changing a song's tags in the file itself: title, artist, album, album artist, genre, year,
//! track, comment and label, in MP3, FLAC, M4A, WAV and AIFF files.
//!
//! dubplate writes ID3 tags (MP3, WAV, AIFF) and FLAC comments itself: only the changed fields'
//! frames or comments are replaced, and every other byte of the tag is copied as it was. (A
//! general tag library rewrites every frame it reads: tried on copies of real songs, it changed
//! Serato's grouping, ratings, links and sort names, and parts of every FLAC.) M4A files go
//! through lofty, which keeps them intact.
//!
//! A song is never written in place. The changed song is written beside it, and only takes its
//! place once reading it back shows that
//! - the fields asked for say what was asked, and the other fields what they said before;
//! - every other part of the tags is still there as it was: Serato's and Traktor's data (cue
//!   points, beat grids, overviews), cover art, MusicBrainz ids, ReplayGain, BPM, key, ratings,
//!   and what puppi3's analyzer and the DJ apps wrote. Binary parts byte for byte, text by its
//!   words;
//! - the sound itself is untouched, byte for byte (an M4A's is also decoded and compared).
//!
//! Otherwise nothing changes. An ID3 tag keeps its version (2.3 stays 2.3: older decks and Serato
//! read that); a song without one gets 2.3.
//!
//! Cover art is written the same way: the front cover (and a picture of no type, which many
//! taggers use as the cover) is replaced, any other picture (a back cover, an artist photo) stays.

use crate::paths;
use lofty::config::{ParseOptions, WriteOptions};
use lofty::id3::v2::{FrameId, Id3v2Tag, Id3v2Version};
use lofty::mp4::{Atom, AtomData, AtomIdent, Ilst};
use lofty::ogg::tag::VorbisComments;
use lofty::prelude::*;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};

use crate::coverart::Pic;

/// the fields that can be changed, in the editor's order
pub const FIELDS: [&str; 9] = ["title", "artist", "album", "albumartist", "genre", "year", "track", "comment", "label"];

/// fields and their values. Most hold one; a tag can hold several (an ID3v2.4 or FLAC artist
/// given twice). A field that's missing or empty isn't in the file.
pub type Values = BTreeMap<String, Vec<String>>;

/// one song's change, kept so it can be undone
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Edit {
    pub path: String,
    /// the changed fields, as they were and as they are now
    pub before: Values,
    pub after: Values,
    /// the file as the change left it: an undo puts it back only while it's still that file
    pub size: u64,
    pub mtime: i64,
    /// the file before the change (size, seconds), for dubplate's own records of it
    #[serde(skip)]
    pub was: (u64, u64),
    /// the cover pictures as they were and as they are now (kept by coverart::keep; "" none),
    /// when the change touched them
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art: Option<(String, String)>,
    /// the frames (FLAC comments) the change replaced, byte for byte, by field, and where they
    /// sat: an undo puts these back, not new ones made from the values (an ID3 or FLAC song; an
    /// M4A's: the order of its atoms)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<Raw>,
}

impl Edit {
    /// the names its undo keeps things on the disk under (old cover pictures, an old tag)
    pub fn kept(&self) -> Vec<String> {
        let mut v: Vec<String> = self.art.iter().flat_map(|(a, b)| [a.clone(), b.clone()]).collect();
        v.extend(self.raw.as_ref().and_then(|r| r.get(V22)).cloned());
        v
    }
}

/// the frames of a song's tag a change replaced, by field (hex: each frame or FLAC comment after
/// its length), and the notes an undo needs besides them (see NO_TAG and the others)
pub type Raw = BTreeMap<String, String>;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    s.as_bytes().chunks(2).filter_map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect()
}

/// what a write does to a song's cover art
#[derive(Clone, Debug)]
pub enum Art {
    /// this picture as the front cover
    Set(Arc<Pic>),
    /// no cover
    Remove,
    /// the pictures kept under this name, as they were (an undo)
    Kept(String),
}

/// the cover art, beside the fields, when it's part of a change
const COVER: &str = "cover";

/// one write at a time
static WRITING: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Mp3,
    Wav,
    Aiff,
    Flac,
    Mp4,
}

fn kind(path: &str) -> Result<Kind, String> {
    let ext = std::path::Path::new(path).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    Ok(match ext.as_str() {
        "mp3" => Kind::Mp3,
        "wav" => Kind::Wav,
        "aif" | "aiff" | "aifc" => Kind::Aiff,
        "flac" => Kind::Flac,
        "m4a" | "mp4" => Kind::Mp4,
        _ => return Err(format!("dubplate can't change the tags of .{ext} files yet (MP3, FLAC, M4A, WAV and AIFF only).")),
    })
}

/// can dubplate change this file's tags? (by its type)
pub fn can_edit(path: &str) -> bool {
    kind(path).is_ok()
}

/// where each field is kept, per kind of tag (the first name is the one written when the file
/// has none of them)
const ID3: [(&str, &[&str]); 9] = [
    ("title", &["TIT2"]),
    ("artist", &["TPE1"]),
    ("album", &["TALB"]),
    ("albumartist", &["TPE2"]),
    ("genre", &["TCON"]),
    ("year", &["TDRC", "TYER", "TDAT", "TIME", "TRDA"]),
    ("track", &["TRCK"]),
    ("comment", &["COMM"]),
    ("label", &["TPUB"]),
];
const VORBIS: [(&str, &[&str]); 9] = [
    ("title", &["TITLE"]),
    ("artist", &["ARTIST"]),
    ("album", &["ALBUM"]),
    ("albumartist", &["ALBUMARTIST", "ALBUM ARTIST"]),
    ("genre", &["GENRE"]),
    ("year", &["DATE", "YEAR"]),
    ("track", &["TRACKNUMBER"]),
    ("comment", &["COMMENT", "DESCRIPTION"]),
    ("label", &["LABEL", "ORGANIZATION", "PUBLISHER"]),
];
const MP4: [(&str, &[&str]); 9] = [
    ("title", &["©nam"]),
    ("artist", &["©ART"]),
    ("album", &["©alb"]),
    ("albumartist", &["aART"]),
    ("genre", &["©gen", "gnre"]),
    ("year", &["©day"]),
    ("track", &["trkn"]),
    ("comment", &["©cmt"]),
    ("label", &["----:com.apple.iTunes:LABEL"]),
];

fn names(table: &[(&str, &'static [&'static str]); 9], field: &str) -> &'static [&'static str] {
    table.iter().find(|(f, _)| *f == field).map_or(&[], |(_, n)| n)
}

/// "©nam" / "----:mean:name" as an MP4 atom name
fn mp4_ident(name: &str) -> AtomIdent<'static> {
    if let Some(rest) = name.strip_prefix("----:") {
        let (mean, n) = rest.split_once(':').unwrap_or((rest, ""));
        return AtomIdent::Freeform { mean: Cow::Owned(mean.into()), name: Cow::Owned(n.into()) };
    }
    let mut b = [0u8; 4];
    for (i, c) in name.chars().take(4).enumerate() {
        b[i] = if c == '©' { 0xA9 } else { c as u8 };
    }
    AtomIdent::Fourcc(b)
}

// ------------------------------------------------------------------------------------ reading

/// a song's tag, as the kind of file keeps it (read with lofty)
#[derive(Clone)]
enum Tags {
    /// with the version the file had (none: it had no ID3 tag)
    Id3(Id3v2Tag, Option<Id3v2Version>),
    Vorbis(VorbisComments),
    Ilst(Ilst),
}

/// read a file's tag from its bytes
fn read_tags(k: Kind, bytes: &[u8]) -> Result<Tags, String> {
    read_tags_from(k, &mut Cursor::new(bytes))
}

/// read a file's tag (only the tag is read, not the sound)
fn read_tags_from<R: std::io::Read + std::io::Seek>(k: Kind, c: &mut R) -> Result<Tags, String> {
    let mut opts = ParseOptions::new().read_properties(false);
    fn bad(e: impl std::fmt::Display) -> String {
        format!("dubplate can't read its tags ({e}).")
    }
    let id3 = |t: Option<&Id3v2Tag>| match t {
        Some(t) => Tags::Id3(t.clone(), Some(t.original_version())),
        None => Tags::Id3(Id3v2Tag::default(), None),
    };
    Ok(match k {
        Kind::Mp3 => id3(lofty::mpeg::MpegFile::read_from(c, opts).map_err(bad)?.id3v2()),
        Kind::Wav => id3(lofty::iff::wav::WavFile::read_from(c, opts).map_err(bad)?.id3v2()),
        Kind::Aiff => id3(lofty::iff::aiff::AiffFile::read_from(c, opts).map_err(bad)?.id3v2()),
        // a track number as it's written ("7/12", "07"): lofty would read it as "7"
        Kind::Flac => Tags::Vorbis(lofty::flac::FlacFile::read_from(c, opts.implicit_conversions(false)).map_err(bad)?.vorbis_comments().cloned().unwrap_or_default()),
        Kind::Mp4 => Tags::Ilst(lofty::mp4::Mp4File::read_from(c, opts).map_err(bad)?.ilst().cloned().unwrap_or_default()),
    })
}

/// the fields' values in a tag
fn values(t: &Tags) -> Values {
    values_as(t, false)
}

/// the fields' values in a tag; with `empty`, a field that's there but holds nothing as [""] (an
/// undo puts it back so: taking it out could bring another one it hid to light, a second comment)
fn values_as(t: &Tags, empty: bool) -> Values {
    let mut out = Values::new();
    for f in FIELDS {
        let v: Vec<String> = match t {
            Tags::Id3(t, _) => match f {
                "comment" => t.comment().map(|c| vec![c.into_owned()]).unwrap_or_default(),
                // (a 2.3 tag's TYER is read as a TDRC holding text)
                "year" => t.date().map(|d| vec![d.to_string()]).unwrap_or_else(|| [id3_texts(t, "TDRC"), id3_texts(t, "TYER")].into_iter().find(|v| !v.is_empty()).unwrap_or_default()),
                _ => id3_texts(t, names(&ID3, f)[0]),
            },
            Tags::Vorbis(t) => names(&VORBIS, f).iter().map(|k| t.get_all(k).map(str::to_string).collect::<Vec<_>>()).find(|v| !v.is_empty()).unwrap_or_default(),
            Tags::Ilst(t) => match f {
                "track" => match (t.track(), t.track_total()) {
                    (Some(n), Some(of)) if of > 0 => vec![format!("{n}/{of}")],
                    (Some(n), _) => vec![n.to_string()],
                    _ => vec![],
                },
                // every genre it has; a genre kept as a number (the old ID3 list): the name it
                // stands for
                "genre" => Some(mp4_texts(t, "©gen")).filter(|g| !g.is_empty()).or_else(|| t.genre().map(|g| vec![g.into_owned()])).unwrap_or_default(),
                _ => mp4_texts(t, names(&MP4, f)[0]),
            },
        };
        let there = !v.is_empty();
        let v: Vec<String> = v.into_iter().filter(|s| !s.is_empty()).collect();
        if !v.is_empty() {
            out.insert(f.to_string(), v);
        } else if empty && there {
            out.insert(f.to_string(), vec![String::new()]);
        }
    }
    out
}

fn id3_texts(t: &Id3v2Tag, id: &str) -> Vec<String> {
    t.get_texts(&FrameId::Valid(Cow::Owned(id.into()))).map(|v| v.map(str::to_string).collect()).unwrap_or_default()
}

fn mp4_texts(t: &Ilst, name: &str) -> Vec<String> {
    let Some(a) = t.get(&mp4_ident(name)) else { return vec![] };
    a.data()
        .filter_map(|d| match d {
            AtomData::UTF8(s) | AtomData::UTF16(s) => Some(s.clone()),
            _ => None,
        })
        .collect()
}

/// a song's fields as they are in the file
pub fn read(path: &str) -> Result<Values, String> {
    let k = kind(path)?;
    let f = std::fs::File::open(paths::longp(path)).map_err(|e| format!("dubplate can't read it ({e})."))?;
    Ok(values(&read_tags_from(k, &mut std::io::BufReader::new(f))?))
}

// --------------------------------------------------------------------------------- the values

/// "7" or "7/12"
fn track_numbers(s: &str) -> Result<(u32, Option<u32>), String> {
    let bad = || format!("“{s}” isn't a track number: write it as 7, or 7/12.");
    let (n, of) = match s.split_once('/') {
        Some((n, of)) => (n.trim(), Some(of.trim())),
        None => (s.trim(), None),
    };
    let n: u32 = n.parse().map_err(|_| bad())?;
    let of = of.map(|o| o.parse::<u32>().map_err(|_| bad())).transpose()?;
    Ok((n, of))
}

/// a date as ID3v2.3 keeps it: (year, "DDMM", "HHMM") from "2019", "2019-05-03" or
/// "2019-05-03T21:30" (anything else isn't a date it can split)
fn date_parts(s: &str) -> Option<(&str, Option<String>, Option<String>)> {
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| b.get(r).is_some_and(|x| x.iter().all(u8::is_ascii_digit));
    if !digits(0..4) {
        return None;
    }
    match b.len() {
        4 => Some((&s[..4], None, None)),
        10 if b[4] == b'-' && b[7] == b'-' && digits(5..7) && digits(8..10) => Some((&s[..4], Some(format!("{}{}", &s[8..10], &s[5..7])), None)),
        16 if b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':' && digits(5..7) && digits(8..10) && digits(11..13) && digits(14..16) => {
            Some((&s[..4], Some(format!("{}{}", &s[8..10], &s[5..7])), Some(format!("{}{}", &s[11..13], &s[14..16]))))
        }
        _ => None,
    }
}

/// check what's typed before anything is written: Err(why) for a value the field can't hold
pub fn check_value(field: &str, value: &str) -> Result<(), String> {
    if !FIELDS.contains(&field) {
        return Err(format!("dubplate doesn't change the “{field}” tag."));
    }
    let v = value.trim();
    if v.is_empty() {
        return Ok(());
    }
    // a hidden character a tag can't hold (an MP3 splits a field at a null), or would show as junk
    if v.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
        return Err(format!("The {} has a hidden character in it that tags can't hold: type it again.", label(field)));
    }
    match field {
        "year" if !(v.len() >= 4 && v.as_bytes()[..4].iter().all(u8::is_ascii_digit)) => Err(format!("“{v}” isn't a year: write it as 2019, or 2019-05-03.")),
        // 7, 7/12, or a record's side and track: A1
        "track" => {
            let (n, of) = v.split_once('/').unwrap_or((v, "0"));
            let n = n.trim_start_matches(|c: char| c.is_ascii_alphabetic());
            let ok = |x: &str| !x.is_empty() && x.len() <= 6 && x.bytes().all(|c| c.is_ascii_digit());
            if ok(n) && ok(of.trim()) {
                Ok(())
            } else {
                Err(format!("“{v}” isn't a track number: write it as 7, 7/12 or A1."))
            }
        }
        _ => Ok(()),
    }
}

/// a field's name in words
pub fn label(f: &str) -> &'static str {
    match f {
        "title" => "title",
        "artist" => "artist",
        "album" => "album",
        "albumartist" => "album artist",
        "genre" => "genre",
        "year" => "year",
        "track" => "track number",
        "comment" => "comment",
        "label" => "label",
        _ => "tag",
    }
}

// ------------------------------------------------------------------------------------ writing

/// the changed song, written beside it until it takes its place
fn temp_path(path: &str) -> String {
    paths::join(paths::dirname(path), &format!(".{}.dubplate-tags", paths::basename(path)))
}

/// removes the written copy unless it took the song's place
struct Leftover(Option<String>);
impl Drop for Leftover {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_file(paths::longp(&p));
        }
    }
}

fn stamp(m: &std::fs::Metadata) -> (u64, u64) {
    let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    (m.len(), t)
}

/// change some fields of a song (the others stay as they are; a field set to nothing goes), and
/// its cover art. Ok(None): it already says that.
pub fn write(path: &str, want: &Values, art: Option<&Art>) -> Result<Option<Edit>, String> {
    write_as(path, want, art, None)
}

/// write, with the changed fields' frames `old` (an undo putting back what a change replaced)
/// instead of new ones made from `want`
fn write_as(path: &str, want: &Values, art: Option<&Art>, old: Option<&Raw>) -> Result<Option<Edit>, String> {
    let k = kind(path)?;
    let _one = WRITING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // a shortcut (symlink) to the song: the song it leads to changes, and the shortcut stays one
    let real = match std::fs::symlink_metadata(paths::longp(path)) {
        Ok(m) if m.file_type().is_symlink() => std::fs::canonicalize(paths::longp(path)).map_err(|e| format!("dubplate can't find it ({e})."))?.to_string_lossy().into_owned(),
        _ => path.to_string(),
    };
    let long = paths::longp(&real);
    let meta = std::fs::metadata(&long).map_err(|e| format!("dubplate can't find it ({e})."))?;
    let was = stamp(&meta);
    let mut before = std::fs::read(&long).map_err(|e| format!("dubplate can't read it ({e})."))?;
    // an undo of a change that made an old-format tag over: that tag back
    if let Some(name) = old.and_then(|o| o.get(V22)) {
        return put_back_v22(path, &real, &meta, was, &before, name, want);
    }
    // an old-format (2.2) tag, which dubplate doesn't write: made over as 2.3 with every frame it
    // has (a change writes into that), the old one kept for an undo
    let mut old22 = None;
    if k == Kind::Mp3 && old.is_none() && before.starts_with(b"ID3\x02") {
        let up = upgrade_v22(&before)?;
        same_read(&before, &up)?;
        old22 = Some(split_id3(&before).0.to_vec());
        before = up;
    }
    let tags = read_tags(k, &before)?;
    // a second tag right after the first: readers differ on which one they show
    if k == Kind::Mp3 && split_id3(&before).1.starts_with(b"ID3") && !split_id3(&before).0.is_empty() {
        return Err("It has two ID3 tags, one after the other (readers differ on which they show), so dubplate left it as it was. Another tagger can merge them.".into());
    }
    // an ID3v2.3 tag holds a year (not a date) and one value per field
    let v23 = match &tags {
        Tags::Id3(_, Some(Id3v2Version::V2)) => return Err("Its ID3 tag is in an old format (2.2) that dubplate doesn't write.".into()),
        Tags::Id3(_, v) => *v != Some(Id3v2Version::V4),
        _ => false,
    };
    let now = values(&tags);
    let mut changes = Values::new();
    for (f, v) in want {
        // as given (what's typed is checked and trimmed before it gets here; an undo puts back
        // exactly what was there, even a value that wouldn't pass that check)
        if !FIELDS.contains(&f.as_str()) {
            return Err(format!("dubplate doesn't change the “{f}” tag."));
        }
        // [""]: there, holding nothing (only an undo asks for that)
        let mut v: Vec<String> = if *v == [""] { v.clone() } else { v.iter().filter(|s| !s.is_empty()).cloned().collect() };
        // an ID3v2.3 date has a day or none: "2019-05" is kept as its year (an undo puts back the
        // frames themselves, so it expects what was read from them)
        if v23 && old.is_none() && f == "year" {
            v = v.into_iter().map(|s| if s.len() == 7 && date_parts(&s[..4]).is_some() { s[..4].to_string() } else { s }).collect();
        }
        if v23 && old.is_none() && v.len() > 1 {
            v = vec![v.join("; ")];
        }
        // an M4A keeps a track number as a number: "07" is 7, and "A1" can't be kept
        if k == Kind::Mp4 && f == "track" && !v.is_empty() && !v[0].is_empty() {
            let (n, of) = track_numbers(&v[0]).map_err(|_| format!("An M4A file keeps its track number as a plain number, so “{}” can't go in it: write it as 7, or 7/12.", v[0]))?;
            v = vec![match of.filter(|&o| o > 0) {
                Some(o) => format!("{n}/{o}"),
                None => n.to_string(),
            }];
        }
        if now.get(f).map_or(&[][..], Vec::as_slice) != v.as_slice() {
            changes.insert(f.clone(), v);
        }
    }
    // the cover pictures as the file keeps them now, and as they'll be
    let old_pics = if art.is_some() { cover_pics(k, &before)? } else { vec![] };
    let pics: Option<Vec<Vec<u8>>> = match art {
        None => None,
        Some(a) => {
            let new = match a {
                Art::Set(p) => vec![native(k, id3_version(k, &before)?, p)],
                Art::Remove => vec![],
                Art::Kept(name) => crate::coverart::kept(name)?,
            };
            (new != old_pics).then_some(new)
        }
    };
    if changes.is_empty() && pics.is_none() {
        return Ok(None);
    }
    // the frames this change replaces, kept for an undo
    let mut raw = if k == Kind::Mp4 { Some(Raw::from([(ATOMS.to_string(), atoms_text(&mp4_order(&tags)))])) } else { Some(raw_of(k, &before, &changes, pics.is_some())?) };
    let after = splice(k, &before, &tags, &changes, pics.as_deref(), old)?;
    let (left, tmp_long, written) = stage(&real, &meta, &after)?;
    let mut changed: Vec<&str> = changes.keys().map(String::as_str).collect();
    if pics.is_some() {
        changed.push(COVER);
    }
    let why = |w: String| format!("{w}, so dubplate left the song as it was.");
    same_outside(k, &before, &written, &changed, old).map_err(why)?;
    let back = values(&read_tags(k, &written).map_err(why)?);
    for f in FIELDS {
        let expect = changes.get(f).or_else(|| now.get(f)).filter(|v| !v.iter().all(String::is_empty));
        if back.get(f) != expect {
            // cleared, and another name it's also kept under now shows instead
            if let (None, Some(other), true) = (expect, back.get(f), old.is_none() && changes.contains_key(f)) {
                return Err(why(format!("Its {} is also kept under another name, holding “{}”, which would show instead (another tagger can remove that one)", label(f), other.join("; "))));
            }
            return Err(why(format!("Its {} didn't read back as written", label(f))));
        }
    }
    if let Some(pics) = &pics {
        // read back twice: as dubplate reads the file, and as lofty (another reader) does
        let other = lofty_covers(k, &written).map_err(why)?;
        let picture_ok = match art {
            Some(Art::Set(p)) => other == [p.data.clone()],
            _ => other.len() == pics.len(),
        };
        if cover_pics(k, &written).map_err(why)? != *pics || !picture_ok {
            return Err(why("Its cover art didn't read back as written".into()));
        }
    }
    if k == Kind::Mp4 {
        same_sound(&long, &tmp_long).map_err(why)?;
    }
    // the pictures it had (and gets), and an old-format tag, kept for an undo before the song
    // changes
    let art = match &pics {
        Some(p) => Some((crate::coverart::keep(&old_pics)?, crate::coverart::keep(p)?)),
        None => None,
    };
    if let (Some(t), Some(r)) = (&old22, raw.as_mut()) {
        let name = crate::coverart::keep(std::slice::from_ref(t)).map_err(|_| "dubplate can't keep its old tag for undo.".to_string())?;
        r.insert(V22.into(), name);
    }
    swap(&long, left, &tmp_long, was)?;
    let m = crate::changes::made(path).unwrap_or_default();
    let was_there = values_as(&tags, true);
    let before_vals = changes.keys().map(|f| (f.clone(), was_there.get(f).cloned().unwrap_or_default())).collect();
    Ok(Some(Edit { path: path.to_string(), before: before_vals, after: changes, size: m.size, mtime: m.mtime, was, art, raw }))
}

/// the changed song written beside it, on the disk before it takes the song's place (a crash or
/// a pulled drive never leaves a half-written song), and read back from there for the checks:
/// (the copy, which goes if it isn't swapped in; its path; what's in it)
fn stage(real: &str, meta: &std::fs::Metadata, after: &[u8]) -> Result<(Leftover, String, Vec<u8>), String> {
    if meta.permissions().readonly() {
        return Err("The file is read-only.".into());
    }
    let tmp = temp_path(real);
    let tmp_long = paths::longp(&tmp);
    let left = Leftover(Some(tmp));
    let cant = |e: std::io::Error| format!("dubplate can't write beside it ({e}).");
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&tmp_long).map_err(cant)?;
        file.write_all(after).and_then(|()| file.sync_all()).map_err(cant)?;
    }
    let _ = std::fs::set_permissions(&tmp_long, meta.permissions());
    let written = std::fs::read(&tmp_long).map_err(cant)?;
    Ok((left, tmp_long, written))
}

/// the checked copy in the song's place, where nothing else changed the song meanwhile
fn swap(long: &str, mut left: Leftover, tmp_long: &str, was: (u64, u64)) -> Result<(), String> {
    if std::fs::metadata(long).map(|m| stamp(&m)).ok() != Some(was) {
        return Err("It changed while dubplate was writing; try again.".into());
    }
    std::fs::rename(tmp_long, long).map_err(|e| {
        if cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32)) {
            "It's open in another program (a DJ app playing it?): close that and try again.".to_string()
        } else {
            format!("dubplate couldn't put the changed song in place ({e}); the song is as it was.")
        }
    })?;
    left.0 = None;
    Ok(())
}

/// an undo of a change that made an old-format (2.2) tag over as 2.3: the old tag, byte for byte,
/// in front of the sound as it is (`want`: the changed fields as they were, to check it by)
fn put_back_v22(path: &str, real: &str, meta: &std::fs::Metadata, was: (u64, u64), now: &[u8], name: &str, want: &Values) -> Result<Option<Edit>, String> {
    let gone = || "Its old tag isn't kept any more, so it was left as it is.".to_string();
    let tag = crate::coverart::kept(name).map_err(|_| gone())?.into_iter().next().ok_or_else(gone)?;
    if !tag.starts_with(b"ID3\x02") || split_id3(&tag).0.len() != tag.len() || !split_id3(split_id3(now).1).0.is_empty() {
        return Err(gone());
    }
    let after = [&tag[..], split_id3(now).1].concat();
    let (left, tmp_long, written) = stage(real, meta, &after)?;
    let why = |w: String| format!("{w}, so dubplate left the song as it is.");
    if written != after || split_id3(&written).1 != split_id3(now).1 {
        return Err(why("Its sound would have changed".into()));
    }
    let back = values_as(&read_tags(Kind::Mp3, &written).map_err(why)?, true);
    for (f, v) in want {
        if back.get(f).map_or(&[][..], Vec::as_slice) != v.as_slice() {
            return Err(why(format!("Its {} didn't read back as it was", label(f))));
        }
    }
    swap(&paths::longp(real), left, &tmp_long, was)?;
    let m = crate::changes::made(path).unwrap_or_default();
    Ok(Some(Edit { path: path.to_string(), size: m.size, mtime: m.mtime, was, ..Default::default() }))
}

/// the song with the changes and the cover pictures (when given) in its tags
fn splice(k: Kind, before: &[u8], tags: &Tags, changes: &Values, pics: Option<&[Vec<u8>]>, old: Option<&Raw>) -> Result<Vec<u8>, String> {
    Ok(match k {
        Kind::Mp3 => {
            let (tag, rest) = split_id3(before);
            [id3_splice(tag, changes, pics, old)?, rest.to_vec()].concat()
        }
        Kind::Wav | Kind::Aiff => riff_splice(before, k, changes, pics, old)?,
        Kind::Flac => flac_splice(before, changes, pics, old)?,
        Kind::Mp4 => {
            let Tags::Ilst(t) = tags else { return Err("Its tags can't be read safely".into()) };
            let mut t = t.clone();
            for (f, v) in changes {
                mp4_set(&mut t, f, v)?;
            }
            if let Some(pics) = pics {
                mp4_pictures(&mut t, pics);
            }
            // (an undo: in the order they were before the change)
            let t = in_order(t, &atoms_of(old).unwrap_or_else(|| mp4_order(tags)));
            let mut c = Cursor::new(before.to_vec());
            t.save_to(&mut c, WriteOptions::new()).map_err(|e| format!("dubplate couldn't write its tags ({e}); the song is as it was."))?;
            c.into_inner()
        }
    })
}

/// put a change back, while the song is still as the change left it. Err(why) when it isn't.
pub fn undo(e: &Edit) -> Result<Option<Edit>, String> {
    let m = crate::changes::made(&e.path).ok_or("It isn't there any more.")?;
    if m.size != e.size || m.mtime != e.mtime {
        return Err("It changed since (another program wrote to it), so it was left as it is.".into());
    }
    let art = e.art.as_ref().map(|(was, _)| Art::Kept(was.clone()));
    write_as(&e.path, &e.before, art.as_ref(), e.raw.as_ref())
}

// What an undo needs besides the fields' old frames, in an Edit's raw frames under names no field
// has: the song had no tag; where each old frame (FLAC: comment, cover block) sat among the ones
// the change kept; which frames (FLAC: which comment names) the change took as each field's
const NO_TAG: &str = "(no tag)";
const LAYOUT: &str = "(layout)";
const BLOCKS: &str = "(blocks)";
const YEAR: &str = "(year)";
const COMMENT: &str = "(comment)";
const KEYS: &str = "(keys)";
/// an M4A's atoms, in the order they were before the change
const ATOMS: &str = "(atoms)";
/// a cover, in a layout
const PIC: &str = "(cover)";
/// the room an ID3 tag had (its frames and the padding after them)
const SPACE: &str = "(space)";
/// the song's tag was in the old format (2.2) and the change made it over as 2.3: the name the
/// old tag is kept under (as cover pictures are), for an undo to put it back byte for byte
const V22: &str = "(v2.2)";

/// the ID3 frames an undo's change took as its fields' (None: not an undo, or a change recorded
/// without them)
fn took_frames(old: Option<&Raw>) -> Option<Takes> {
    let o = old?;
    let y = o.get(YEAR)?;
    Some(Takes { year: YEARS.iter().copied().find(|x| x.join(",") == *y)?, comment_lang: Some(o.get(COMMENT)?.clone()) })
}

/// the FLAC comment names an undo's change took as its fields' (field → names; "year=DATE+YEAR",
/// or one name, as every change recorded before fields were written under all their names)
fn took_keys(old: Option<&Raw>) -> BTreeMap<&str, Vec<&str>> {
    old.and_then(|o| o.get(KEYS)).map(|s| s.split(',').filter_map(|x| x.split_once('=')).map(|(f, k)| (f, k.split('+').collect())).collect()).unwrap_or_default()
}

/// an item, with its length before it
fn pack(v: &mut Vec<u8>, item: &[u8]) {
    v.extend((item.len() as u32).to_le_bytes());
    v.extend(item);
}

/// the items packed one after another
fn unpack(b: &[u8]) -> Vec<Vec<u8>> {
    let mut v = Vec::new();
    let mut i = 0;
    while let Some(n) = b.get(i..i + 4).map(le32) {
        v.extend(b.get(i + 4..i + 4 + n as usize).map(<[u8]>::to_vec));
        i += 4 + n as usize;
    }
    v
}

/// an Edit's layout: each old item's field (or PIC) and the number of kept items before it, in order
fn places(o: &Raw, key: &str) -> Vec<(String, usize)> {
    o.get(key).map_or_else(Vec::new, |s| s.split(',').filter_map(|x| x.rsplit_once('@')).filter_map(|(f, n)| Some((f.to_string(), n.parse().ok()?))).collect())
}

/// an undo's items: the ones it keeps, in their order, with the ones it puts back where they sat
/// (`back`: each field's, and the covers, in order; any not placed go at the end)
fn put_back<T>(kept: Vec<T>, at: &[(String, usize)], back: &mut BTreeMap<String, std::collections::VecDeque<T>>) -> Vec<T> {
    let mut out = Vec::new();
    let mut next = at.iter().peekable();
    for (k, item) in kept.into_iter().enumerate() {
        while let Some((what, _)) = next.next_if(|(_, n)| *n <= k) {
            out.extend(back.get_mut(what).and_then(std::collections::VecDeque::pop_front));
        }
        out.push(item);
    }
    for (what, _) in next {
        out.extend(back.get_mut(what).and_then(std::collections::VecDeque::pop_front));
    }
    for q in back.values_mut() {
        out.extend(q.drain(..));
    }
    out
}

/// the frames (FLAC comments) of the song that the changed fields' new ones replace, and where
/// they and (with `art`) its covers sat: for an undo that puts back the song as it was
fn raw_of(k: Kind, b: &[u8], changes: &Values, art: bool) -> Result<Raw, String> {
    let changed: Vec<&str> = changes.keys().map(String::as_str).collect();
    let mut out: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut extra: BTreeMap<String, String> = BTreeMap::new();
    let mut layout = Vec::new();
    if k == Kind::Flac {
        let f = flac(b)?;
        let mut kept = 0;
        let mut blocks = Vec::new();
        for (t, body) in &f.blocks {
            if art && is_cover_block(*t, body) {
                blocks.push(format!("{PIC}@{kept}"));
            } else {
                kept += 1;
            }
        }
        extra.insert(BLOCKS.into(), blocks.join(","));
        match f.blocks.iter().find(|(t, _)| *t == 4) {
            Some((_, block)) => {
                let (_, entries) = vorbis_raw(block).ok_or("Its FLAC comments can't be read safely")?;
                let keys: Vec<String> = entries.iter().map(|e| vorbis_key(e)).collect();
                let active: Vec<(&str, Vec<&str>)> = changed.iter().map(|f| (*f, vorbis_takes(&keys, f))).collect();
                extra.insert(KEYS.into(), active.iter().map(|(f, k)| format!("{f}={}", k.join("+"))).collect::<Vec<_>>().join(","));
                let mut kept = 0;
                for e in &entries {
                    let key = vorbis_key(e);
                    match active.iter().find(|(_, k)| k.contains(&key.as_str())) {
                        Some((field, _)) => {
                            pack(out.entry(field.to_string()).or_default(), e);
                            layout.push(format!("{field}@{kept}"));
                        }
                        None => kept += 1,
                    }
                }
            }
            None => {
                extra.insert(NO_TAG.into(), String::new());
            }
        }
    } else {
        let tag = id3_tag_of(k, b)?;
        if tag.is_empty() {
            extra.insert(NO_TAG.into(), String::new());
        }
        let (ver, frames, space) = id3_frames(tag)?;
        if !tag.is_empty() {
            extra.insert(SPACE.into(), space.to_string());
        }
        let t = takes(if ver == 0 { 3 } else { ver }, &frames);
        extra.insert(YEAR.into(), t.year.join(","));
        extra.insert(COMMENT.into(), t.comment_lang.clone().unwrap_or_default());
        let mut kept = 0;
        for f in &frames {
            if let Some(field) = t.field_of(f, &changed) {
                pack(out.entry(field.to_string()).or_default(), &f.whole);
                layout.push(format!("{field}@{kept}"));
            } else if art && is_cover_frame(f) {
                layout.push(format!("{PIC}@{kept}"));
            } else {
                kept += 1;
            }
        }
    }
    extra.insert(LAYOUT.into(), layout.join(","));
    Ok(out.into_iter().map(|(f, b)| (f, hex(&b))).chain(extra).collect())
}

/// an M4A tag's atoms, in their order
fn mp4_order(t: &Tags) -> Vec<AtomIdent<'static>> {
    match t {
        Tags::Ilst(t) => t.clone().into_iter().map(|a| a.ident().clone().into_owned()).collect(),
        _ => vec![],
    }
}

/// an M4A's atom names, written down (for an undo)
fn atoms_text(order: &[AtomIdent<'static>]) -> String {
    order
        .iter()
        .map(|i| match i {
            AtomIdent::Fourcc(f) => format!("f{}", hex(f)),
            AtomIdent::Freeform { mean, name } => format!("x{}:{}", hex(mean.as_bytes()), hex(name.as_bytes())),
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// the order of an M4A's atoms before the change an undo puts back
fn atoms_of(old: Option<&Raw>) -> Option<Vec<AtomIdent<'static>>> {
    let s = old?.get(ATOMS)?;
    let text = |h: &str| String::from_utf8(unhex(h)).ok();
    s.split(',')
        .filter(|x| !x.is_empty())
        .map(|x| match x.split_at(1) {
            ("f", h) => <[u8; 4]>::try_from(unhex(h).as_slice()).ok().map(AtomIdent::Fourcc),
            ("x", h) => {
                let (m, n) = h.split_once(':')?;
                Some(AtomIdent::Freeform { mean: Cow::Owned(text(m)?), name: Cow::Owned(text(n)?) })
            }
            _ => None,
        })
        .collect()
}

/// the tag's atoms in the order they had (`order`), new ones last. lofty moves atoms around when
/// it takes one out, and the order can matter: ffmpeg (Mixxx, many players) reads the gapless
/// note (iTunSMPB) for the sound only when it comes before the cover; after it, the song plays
/// 60 ms later.
fn in_order(t: Ilst, order: &[AtomIdent<'static>]) -> Ilst {
    let mut atoms: Vec<Atom<'static>> = t.into_iter().collect();
    atoms.sort_by_key(|a| order.iter().position(|i| i == a.ident()).unwrap_or(usize::MAX));
    let mut out = Ilst::default();
    for a in atoms {
        // (one atom a name: this keeps them in this order)
        out.replace_atom(a);
    }
    out
}

/// set a field in an M4A's tag (no values: take it out)
fn mp4_set(t: &mut Ilst, field: &str, vals: &[String]) -> Result<(), String> {
    for n in names(&MP4, field) {
        t.remove(&mp4_ident(n)).for_each(drop);
    }
    // (an M4A keeps no empty field: [""] is none)
    if vals.iter().all(String::is_empty) {
        return Ok(());
    }
    if field == "track" {
        let (n, of) = track_numbers(&vals[0])?;
        t.set_track(n);
        if let Some(of) = of {
            t.set_track_total(of);
        }
    } else {
        // each value its own data, as they're read (an undo puts several back as they were)
        let data = vals.iter().map(|v| AtomData::UTF8(v.clone())).collect();
        t.insert(Atom::from_collection(mp4_ident(names(&MP4, field)[0]), data).ok_or("no value to write")?);
    }
    Ok(())
}

// ---------------------------------------------------------------------- ID3 tags, written here

/// a new ID3 frame
fn id3_frame(ver: u8, id: &str, data: &[u8]) -> Vec<u8> {
    let n = data.len() as u32;
    let size = if ver == 4 { [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F] } else { n.to_be_bytes() };
    [id.as_bytes(), &size, &[0, 0], data].concat()
}

/// text the way the tag's version keeps it: (encoding, bytes). 2.4: UTF-8. 2.3: Latin-1 where
/// that's enough, else UTF-16 with its byte-order mark.
fn id3_encode(ver: u8, s: &str) -> (u8, Vec<u8>) {
    if ver == 4 {
        (3, s.as_bytes().to_vec())
    } else if s.chars().all(|c| (c as u32) < 0x100) {
        (0, s.chars().map(|c| c as u8).collect())
    } else {
        (1, [0xFF, 0xFE].into_iter().chain(s.encode_utf16().flat_map(u16::to_le_bytes)).collect())
    }
}

/// the frames that hold a field's new values
fn id3_new_frames(ver: u8, field: &str, vals: &[String], lang: &[u8], t: &Takes) -> Vec<u8> {
    if vals.is_empty() {
        return vec![];
    }
    let text = |id: &str, value: &str| {
        let (enc, text) = id3_encode(ver, value);
        id3_frame(ver, id, &[&[enc][..], &text].concat())
    };
    match field {
        // 2.3: the year, its day and month, its time, each in its own frame
        "year" if t.year.len() > 1 => match date_parts(&vals[0]) {
            Some((y, dm, hm)) => [Some(text("TYER", y)), dm.map(|x| text("TDAT", &x)), hm.map(|x| text("TIME", &x))].into_iter().flatten().flatten().collect(),
            None => text("TYER", &vals.join("; ")),
        },
        "year" => text(t.year[0], &vals.join("; ")),
        "comment" => {
            let (enc, text) = id3_encode(ver, &vals.join("; "));
            // the description: none (empty, ended)
            let desc: &[u8] = match enc {
                1 => &[0xFF, 0xFE, 0, 0],
                _ => &[0],
            };
            id3_frame(ver, "COMM", &[&[enc][..], lang, desc, &text].concat())
        }
        f => text(names(&ID3, f)[0], &if ver == 4 { vals.join("\0") } else { vals.join("; ") }),
    }
}

/// which frames of a tag a changed field replaces: those its value is read from. A field also
/// kept under another name (a 2.4 tag's stray TYER beside its TDRC, a comment in a second
/// language) keeps that as it is.
struct Takes {
    /// 2.3: TYER, TDAT and TIME (read as one date); 2.4: TDRC, or TYER where that's all it has
    year: &'static [&'static str],
    /// the comment: the first one without a description, in its language
    comment_lang: Option<String>,
}

fn takes(ver: u8, frames: &[Id3Frame]) -> Takes {
    let has = |id: &str| frames.iter().any(|f| f.id == id);
    let year: &[&str] = if ver != 4 {
        &["TYER", "TDAT", "TIME"]
    } else if has("TDRC") || !has("TYER") {
        &["TDRC"]
    } else {
        &["TYER"]
    };
    let comment_lang = frames.iter().find_map(|f| match &f.part {
        Part::Words(w) if f.id == "COMM" && w.get(1).is_none_or(String::is_empty) => Some(w.first().cloned().unwrap_or_default()),
        _ => None,
    });
    // none yet: a new one is written in English
    Takes { year, comment_lang: comment_lang.or_else(|| Some("eng".into())) }
}

impl Takes {
    /// the field a frame belongs to, if it's one being changed. The comment field is the comment
    /// without a description: iTunes' and the DJ apps' named comments aren't it.
    fn field_of<'a>(&self, f: &Id3Frame, changed: &[&'a str]) -> Option<&'a str> {
        changed.iter().copied().find(|field| match *field {
            "year" => self.year.contains(&f.id.as_str()),
            "comment" => f.id == "COMM" && matches!(&f.part, Part::Words(w) if w.get(1).is_none_or(String::is_empty) && w.first() == self.comment_lang.as_ref()),
            other => names(&ID3, other)[0] == f.id,
        })
    }
}

/// an ID3 tag with the changed fields' frames replaced (in the place of the first old one, else
/// at the end), and its cover pictures with `pics` when given; every other frame is copied as it
/// was. The tag keeps its size where the new frames fit in its padding.
fn id3_splice(tag: &[u8], changes: &Values, pics: Option<&[Vec<u8>]>, old: Option<&Raw>) -> Result<Vec<u8>, String> {
    let (ver, frames, space) = if tag.is_empty() { (3, vec![], 0) } else { id3_frames(tag)? };
    let changed: Vec<&str> = changes.keys().map(String::as_str).collect();
    // an undo takes as each field's the frames the change took (not the ones a field it emptied
    // may now show: a second comment, an old-style year)
    let t = took_frames(old).unwrap_or_else(|| takes(ver, &frames));
    if let Some(o) = old {
        // every frame put back where it was
        let kept: Vec<Vec<u8>> = frames.iter().filter(|f| t.field_of(f, &changed).is_none() && !(pics.is_some() && is_cover_frame(f))).map(|f| f.whole.clone()).collect();
        let mut back: BTreeMap<String, std::collections::VecDeque<Vec<u8>>> = changed.iter().map(|f| (f.to_string(), unpack(&o.get(*f).map(|h| unhex(h)).unwrap_or_default()).into())).collect();
        if let Some(p) = pics {
            back.insert(PIC.into(), p.iter().cloned().collect());
        }
        let body = put_back(kept, &places(o, LAYOUT), &mut back).concat();
        // in the room it had: a change that made the tag bigger left it bigger
        let space = o.get(SPACE).and_then(|s| s.parse::<usize>().ok()).filter(|&s| body.len() <= s).unwrap_or(space);
        return id3_tag(ver, tag, space, body, o.contains_key(NO_TAG));
    }
    let lang_of = |f: &Id3Frame| match &f.part {
        Part::Words(w) if w.first().is_some_and(|l| l.len() == 3 && l.is_ascii()) => w[0].as_bytes().to_vec(),
        _ => b"eng".to_vec(),
    };
    let made = |field: &str, lang: &[u8]| id3_new_frames(ver, field, &changes[field], lang, &t);
    let mut body = Vec::new();
    let mut placed: Vec<&str> = Vec::new();
    for f in &frames {
        if let Some(pics) = pics.filter(|_| is_cover_frame(f)) {
            if !placed.contains(&COVER) {
                body.extend(pics.concat());
                placed.push(COVER);
            }
            continue;
        }
        match t.field_of(f, &changed) {
            Some(field) => {
                if !placed.contains(&field) {
                    body.extend(made(field, &lang_of(f)));
                    placed.push(field);
                }
            }
            None => body.extend(&f.whole),
        }
    }
    for field in &changed {
        if !placed.contains(field) {
            body.extend(made(field, b"eng"));
        }
    }
    if let Some(pics) = pics.filter(|_| !placed.contains(&COVER)) {
        body.extend(pics.concat());
    }
    id3_tag(ver, tag, space, body, false)
}

/// the years an ID3 tag's date can be kept in (see Takes)
const YEARS: [&[&str]; 3] = [&["TYER", "TDAT", "TIME"], &["TDRC"], &["TYER"]];

/// an ID3 tag of these frames (`body`), in the space the old one (`tag`) had where they fit.
/// Nothing left in it: no tag where the song had none (`none`, or no old tag); a tag of its own
/// that a change emptied stays (empty, in its version), for the change's undo to fill again.
fn id3_tag(ver: u8, tag: &[u8], space: usize, body: Vec<u8>, none: bool) -> Result<Vec<u8>, String> {
    if body.is_empty() && (tag.is_empty() || none) {
        return Ok(vec![]);
    }
    let pad = if body.len() <= space { space - body.len() } else { 2048 };
    let n = (body.len() + pad) as u32;
    if n >= 1 << 28 {
        return Err("Its ID3 tag would be too big".into());
    }
    let size = [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F];
    Ok([&b"ID3"[..], &[ver, 0, 0], &size, &body, &vec![0; pad]].concat())
}

/// ID3v2.2 frames and the 2.3 frames that hold the same, inside alike (PIC is made over as an APIC
/// by apic_of_pic)
const V22_IDS: [(&str, &str); 68] = [
    ("BUF", "RBUF"), ("CNT", "PCNT"), ("COM", "COMM"), ("CRA", "AENC"), ("ETC", "ETCO"), ("EQU", "EQUA"), ("GEO", "GEOB"),
    ("IPL", "IPLS"), ("MCI", "MCDI"), ("MLL", "MLLT"), ("POP", "POPM"), ("REV", "RVRB"), ("RVA", "RVAD"), ("SLT", "SYLT"),
    ("STC", "SYTC"), ("TAL", "TALB"), ("TBP", "TBPM"), ("TCM", "TCOM"), ("TCO", "TCON"), ("TCP", "TCMP"), ("TCR", "TCOP"),
    ("TDA", "TDAT"), ("TDY", "TDLY"), ("TEN", "TENC"), ("TFT", "TFLT"), ("TIM", "TIME"), ("TKE", "TKEY"), ("TLA", "TLAN"),
    ("TLE", "TLEN"), ("TMT", "TMED"), ("TOA", "TOPE"), ("TOF", "TOFN"), ("TOL", "TOLY"), ("TOR", "TORY"), ("TOT", "TOAL"),
    ("TP1", "TPE1"), ("TP2", "TPE2"), ("TP3", "TPE3"), ("TP4", "TPE4"), ("TPA", "TPOS"), ("TPB", "TPUB"), ("TRC", "TSRC"),
    ("TRD", "TRDA"), ("TRK", "TRCK"), ("TS2", "TSO2"), ("TSA", "TSOA"), ("TSC", "TSOC"), ("TSI", "TSIZ"), ("TSP", "TSOP"),
    ("TSS", "TSSE"), ("TST", "TSOT"), ("TT1", "TIT1"), ("TT2", "TIT2"), ("TT3", "TIT3"), ("TXT", "TEXT"), ("TXX", "TXXX"),
    ("TYE", "TYER"), ("UFI", "UFID"), ("ULT", "USLT"), ("WAF", "WOAF"), ("WAR", "WOAR"), ("WAS", "WOAS"), ("WCM", "WCOM"),
    ("WCP", "WCOP"), ("WPB", "WPUB"), ("WXX", "WXXX"), ("PCS", "PCST"), ("GP1", "GRP1"),
];

/// an MP3 whose tag is ID3v2.2 with that tag made over as 2.3, frame by frame and in the same
/// order (each frame's inside as it was); a frame 2.3 has no place for, or a compressed tag: Err
fn upgrade_v22(b: &[u8]) -> Result<Vec<u8>, String> {
    let (tag, rest) = split_id3(b);
    let cant = |why: String| format!("Its ID3 tag is in an old format (2.2) {why}, so dubplate left it as it was. Another tagger can bring it up to date.");
    let unreadable = || "Its ID3 tag can't be read safely".to_string();
    if tag.len() < 10 {
        return Err(unreadable());
    }
    if tag[5] & 0x40 != 0 {
        return Err(cant("and compressed".into()));
    }
    let end = (10 + syncsafe(&tag[6..10]) as usize).min(tag.len());
    let body: Cow<[u8]> = if tag[5] & 0x80 != 0 { Cow::Owned(deunsync(&tag[10..end])) } else { Cow::Borrowed(&tag[10..end]) };
    let mut frames = Vec::new();
    let mut pos = 0;
    while pos + 6 <= body.len() {
        let id = &body[pos..pos + 3];
        if !id.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) {
            break; // the padding
        }
        let n = (usize::from(body[pos + 3]) << 16) | (usize::from(body[pos + 4]) << 8) | usize::from(body[pos + 5]);
        let data = body.get(pos + 6..pos + 6 + n).ok_or_else(unreadable)?;
        let id = String::from_utf8_lossy(id);
        frames.extend(match V22_IDS.iter().find(|(old, _)| *old == id) {
            Some((_, new)) => id3_frame(3, new, data),
            None if id == "PIC" => apic_of_pic(data).ok_or_else(|| cant("and its cover picture is of a kind it can't name".into()))?,
            None => return Err(cant(format!("with a {id} frame that the newer one has no place for"))),
        });
        pos += 6 + n;
    }
    if body[pos..].iter().any(|&c| c != 0) {
        return Err(unreadable());
    }
    // in the room the old tag had, where it fits
    Ok([&id3_tag(3, tag, body.len(), frames, false)?[..], rest].concat())
}

/// a 2.2 cover picture (PIC: a 3-letter image format) as a 2.3 one (APIC: its MIME type)
fn apic_of_pic(d: &[u8]) -> Option<Vec<u8>> {
    let mime: &[u8] = match d.get(1..4)?.to_ascii_uppercase().as_slice() {
        b"JPG" => b"image/jpeg",
        b"PNG" => b"image/png",
        b"GIF" => b"image/gif",
        b"BMP" => b"image/bmp",
        _ => return None,
    };
    Some(id3_frame(3, "APIC", &[&d[..1], mime, &[0], &d[4..]].concat()))
}

/// a 2.2 tag made over as 2.3 reads the same as before, as lofty (another reader) reads them:
/// the fields, the cover pictures and how many frames
fn same_read(a: &[u8], b: &[u8]) -> Result<(), String> {
    let differs = || "Its old-format (2.2) tag didn't come out the same in the newer format, so dubplate left the song as it was.".to_string();
    let (ta, tb) = (read_tags(Kind::Mp3, a)?, read_tags(Kind::Mp3, b)?);
    let count = |t: &Tags| match t {
        Tags::Id3(t, _) => t.into_iter().count(),
        _ => 0,
    };
    if values_as(&ta, true) != values_as(&tb, true) || count(&ta) != count(&tb) || lofty_covers(Kind::Mp3, a)? != lofty_covers(Kind::Mp3, b)? {
        return Err(differs());
    }
    Ok(())
}

/// a WAV or AIFF with its ID3 chunk's tag changed (a new chunk at the end, where it had none);
/// every other chunk copied as it was
fn riff_splice(b: &[u8], k: Kind, changes: &Values, pics: Option<&[Vec<u8>]>, old: Option<&Raw>) -> Result<Vec<u8>, String> {
    let r = riff(b, k)?;
    let tags: Vec<&Chunk> = r.chunks.iter().filter(|c| is_tag_chunk(c.id)).collect();
    if tags.len() > 1 {
        return Err("It has two ID3 tags, so dubplate left the song as it was.".into());
    }
    let tag = id3_splice(tags.first().map_or(&[][..], |c| c.body), changes, pics, old)?;
    let wav = k == Kind::Wav;
    let size = |n: usize| if wav { (n as u32).to_le_bytes() } else { (n as u32).to_be_bytes() };
    let chunk = |id: &[u8]| {
        let mut c = [id, &size(tag.len())[..], &tag].concat();
        if tag.len() % 2 == 1 {
            c.push(0);
        }
        c
    };
    let mut out = Vec::with_capacity(b.len() + tag.len());
    out.extend(r.magic);
    out.extend([0; 4]);
    out.extend(r.form);
    // (an empty tag: no chunk)
    for c in &r.chunks {
        if !is_tag_chunk(c.id) {
            out.extend(c.whole);
        } else if !tag.is_empty() {
            out.extend(chunk(c.id));
        }
    }
    if tags.is_empty() && !tag.is_empty() {
        out.extend(chunk(if wav { b"id3 " } else { b"ID3 " }));
    }
    if out.len() - 8 > u32::MAX as usize {
        return Err("It's too big for its file type".into());
    }
    let n = size(out.len() - 8);
    out[4..8].copy_from_slice(&n);
    out.extend(r.after);
    Ok(out)
}

fn is_tag_chunk(id: &[u8]) -> bool {
    id.eq_ignore_ascii_case(b"id3 ")
}

/// a FLAC with the changed fields' comments replaced, and its cover pictures with `pics` when
/// given; every other comment, block (other pictures, seek table, cue sheet, application data)
/// and the sound copied as they were. The padding grows or shrinks to keep the sound where it
/// was, when it can.
fn flac_splice(b: &[u8], changes: &Values, pics: Option<&[Vec<u8>]>, old: Option<&Raw>) -> Result<Vec<u8>, String> {
    let f = flac(b)?;
    let room = |blocks: &[(u8, Cow<[u8]>)]| -> i64 { blocks.iter().filter(|(t, _)| *t != 1).map(|(_, x)| x.len() as i64 + 4).sum() };
    let mut blocks: Vec<(u8, Cow<[u8]>)> = f.blocks.iter().map(|(t, x)| (*t, Cow::Borrowed(*x))).collect();
    let was = room(&blocks);
    if !changes.is_empty() {
        let at: Vec<usize> = f.blocks.iter().enumerate().filter(|(_, (t, _))| *t == 4).map(|(i, _)| i).collect();
        if at.len() > 1 {
            return Err("It has two comment blocks, so dubplate left the song as it was.".into());
        }
        let new = vorbis_splice(at.first().map(|&i| f.blocks[i].1), changes, old)?;
        // an undo of a change that gave the song its comments: none again
        let none = old.is_some_and(|o| o.contains_key(NO_TAG)) && vorbis_raw(&new).is_some_and(|(_, e)| e.is_empty());
        match at.first() {
            Some(&i) if none => drop(blocks.remove(i)),
            Some(&i) => blocks[i].1 = Cow::Owned(new),
            None => blocks.insert(1.min(blocks.len()), (4, Cow::Owned(new))),
        }
    }
    if let (Some(pics), Some(o)) = (pics, old) {
        // an undo: every cover back where it was
        let kept: Vec<(u8, Cow<[u8]>)> = blocks.into_iter().filter(|(t, x)| !is_cover_block(*t, x)).collect();
        let mut back = BTreeMap::from([(PIC.to_string(), pics.iter().map(|p| (6, Cow::Owned(p.clone()))).collect())]);
        blocks = put_back(kept, &places(o, BLOCKS), &mut back);
    } else if let Some(pics) = pics {
        // in the place of the first old cover, else after the comments
        let first = blocks.iter().position(|(t, x)| is_cover_block(*t, x));
        blocks.retain(|(t, x)| !is_cover_block(*t, x));
        let at = first.unwrap_or_else(|| blocks.iter().position(|(t, _)| *t == 4).map_or(1.min(blocks.len()), |i| i + 1));
        for (j, p) in pics.iter().enumerate() {
            blocks.insert(at + j, (6, Cow::Owned(p.clone())));
        }
    }
    let grows = room(&blocks) - was;
    if let Some(p) = blocks.iter_mut().find(|(t, _)| *t == 1) {
        let n = p.1.len() as i64 - grows;
        if n >= 0 {
            p.1 = Cow::Owned(vec![0; n as usize]);
        }
    }
    let mut out = Vec::with_capacity(b.len() + 4096);
    out.extend(f.before);
    out.extend(b"fLaC");
    let last = blocks.len() - 1;
    for (i, (t, body)) in blocks.iter().enumerate() {
        let n = body.len();
        if n >= 1 << 24 {
            return Err(if *t == 6 { "Its cover art would be too big" } else { "Its comments would be too big" }.into());
        }
        out.push(t | if i == last { 0x80 } else { 0 });
        out.extend([(n >> 16) as u8, (n >> 8) as u8, n as u8]);
        out.extend(body.iter());
    }
    out.extend(f.audio);
    Ok(out)
}

/// a Vorbis comment block with the changed fields' comments replaced (in the place of the first
/// old one, under the name it had; else at the end); the others copied as they were
fn vorbis_splice(block: Option<&[u8]>, changes: &Values, old: Option<&Raw>) -> Result<Vec<u8>, String> {
    let bad = || "Its FLAC comments can't be read safely".to_string();
    let (vendor, entries): (&[u8], Vec<&[u8]>) = match block {
        Some(b) => vorbis_raw(b).ok_or_else(bad)?,
        None => (b"dubplate", vec![]),
    };
    let keys: Vec<String> = entries.iter().map(|e| vorbis_key(e)).collect();
    // an undo takes as each field's the names the change took (not one a field it emptied may now
    // show: YEAR under a DATE)
    let took = took_keys(old);
    let active: Vec<(&str, Vec<&str>)> = changes.keys().map(|f| (f.as_str(), took.get(f.as_str()).cloned().unwrap_or_else(|| vorbis_takes(&keys, f)))).collect();
    let field_of = |e: &[u8]| -> Option<&str> {
        let key = vorbis_key(e);
        active.iter().find(|(_, k)| k.contains(&key.as_str())).map(|(f, _)| *f)
    };
    let mut out: Vec<Vec<u8>> = Vec::new();
    if let Some(o) = old {
        // every comment put back where it was
        let kept: Vec<Vec<u8>> = entries.iter().filter(|e| field_of(e).is_none()).map(|e| e.to_vec()).collect();
        let mut back: BTreeMap<String, std::collections::VecDeque<Vec<u8>>> = changes.keys().map(|f| (f.clone(), unpack(&o.get(f).map(|h| unhex(h)).unwrap_or_default()).into())).collect();
        out = put_back(kept, &places(o, LAYOUT), &mut back);
    } else {
        // (each name a field is kept under, where its first comment was)
        let mut placed: Vec<String> = Vec::new();
        for e in &entries {
            match field_of(e) {
                Some(field) => {
                    let upper = vorbis_key(e);
                    if !placed.contains(&upper) {
                        let key = e.split(|&c| c == b'=').next().unwrap_or_default();
                        // a YEAR beside a DATE holds the year only, as taggers write it
                        let date_too = active.iter().any(|(f, k)| *f == "year" && k.contains(&"DATE"));
                        let year_only = |v: &String| match v.get(..4) {
                            Some(y) if upper == "YEAR" && date_too && y.bytes().all(|c| c.is_ascii_digit()) && v.as_bytes().get(4).is_none_or(|&c| c == b'-') => y.to_string(),
                            _ => v.clone(),
                        };
                        out.extend(changes[field].iter().map(|v| [key, b"=", year_only(v).as_bytes()].concat()));
                        placed.push(upper);
                    }
                }
                None => out.push(e.to_vec()),
            }
        }
        for field in changes.keys() {
            if !active.iter().any(|(f, k)| f == field && k.iter().any(|k| placed.iter().any(|p| p == k))) {
                let key = vorbis_active(&keys, field).as_bytes();
                out.extend(changes[field].iter().map(|v| [key, b"=", v.as_bytes()].concat()));
            }
        }
    }
    let mut b = Vec::new();
    b.extend((vendor.len() as u32).to_le_bytes());
    b.extend(vendor);
    b.extend((out.len() as u32).to_le_bytes());
    for e in out {
        b.extend((e.len() as u32).to_le_bytes());
        b.extend(e);
    }
    Ok(b)
}

/// an entry's name, in capitals ("artist=X" → "ARTIST")
fn vorbis_key(e: &[u8]) -> String {
    String::from_utf8_lossy(e.split(|&c| c == b'=').next().unwrap_or_default()).to_ascii_uppercase()
}

/// the name a field's value is read from in these comments (the first of its names there)
fn vorbis_active(keys: &[String], field: &str) -> &'static str {
    let n = names(&VORBIS, field);
    n.iter().copied().find(|k| keys.iter().any(|x| x == k)).unwrap_or(n[0])
}

/// FLAC fields whose names all mean the same thing (DATE and YEAR, ALBUMARTIST and ALBUM ARTIST):
/// a change writes, or clears, every one of them the song has, so none is left saying the old
/// value. Not the label: songs often keep the music publisher under PUBLISHER and a rights society
/// under ORGANIZATION. Nor the comment: DESCRIPTION often holds something else.
const TOGETHER: [&str; 2] = ["year", "albumartist"];

/// the comment names a changed field takes: every one of its names these comments hold (a field
/// in TOGETHER), else the one its value is read from; another name it's also kept under stays
fn vorbis_takes(keys: &[String], field: &str) -> Vec<&'static str> {
    let n = names(&VORBIS, field);
    let have: Vec<&str> = n.iter().copied().filter(|k| keys.iter().any(|x| x == k)).collect();
    if TOGETHER.contains(&field) && !have.is_empty() {
        return have;
    }
    vec![vorbis_active(keys, field)]
}

/// a Vorbis comment block's vendor and entries ("KEY=value"), as stored
fn vorbis_raw(b: &[u8]) -> Option<(&[u8], Vec<&[u8]>)> {
    let vlen = le32(b.get(..4)?) as usize;
    let vendor = b.get(4..4 + vlen)?;
    let mut pos = 4 + vlen;
    let count = le32(b.get(pos..pos + 4)?) as usize;
    pos += 4;
    let mut entries = Vec::with_capacity(count.min(4096));
    for _ in 0..count {
        let n = le32(b.get(pos..pos + 4)?) as usize;
        entries.push(b.get(pos + 4..pos + 4 + n)?);
        pos += 4 + n;
    }
    Some((vendor, entries))
}

// ------------------------------------------------------------------------- the read-back check

/// everything outside the changed fields (and the cover, when it's among them) is the same in `a`
/// (the song) and `b` (the changed one)
fn same_outside(k: Kind, a: &[u8], b: &[u8], changed: &[&str], old: Option<&Raw>) -> Result<(), String> {
    let cover = changed.contains(&COVER);
    let fields: Vec<&str> = changed.iter().copied().filter(|f| *f != COVER).collect();
    let changed = fields.as_slice();
    match k {
        Kind::Mp3 => {
            let (ta, ra) = split_id3(a);
            let (tb, rb) = split_id3(b);
            if ra != rb {
                return Err("Its sound would have changed".into());
            }
            same_id3(ta, tb, changed, cover, old)
        }
        Kind::Wav | Kind::Aiff => {
            let (ra, rb) = (riff(a, k)?, riff(b, k)?);
            fn rest<'a>(r: &Riff<'a>) -> Vec<(&'a [u8], &'a [u8])> {
                r.chunks.iter().filter(|c| !is_tag_chunk(c.id)).map(|c| (c.id, c.body)).collect()
            }
            if ra.form != rb.form || rest(&ra) != rest(&rb) || ra.after != rb.after {
                return Err("Its sound or another part of the file would have changed".into());
            }
            fn tag<'a>(r: &Riff<'a>) -> &'a [u8] {
                r.chunks.iter().find(|c| is_tag_chunk(c.id)).map_or(&[][..], |c| c.body)
            }
            same_id3(tag(&ra), tag(&rb), changed, cover, old)
        }
        Kind::Flac => {
            let (fa, fb) = (flac(a)?, flac(b)?);
            if fa.before != fb.before || fa.audio != fb.audio {
                return Err("Its sound would have changed".into());
            }
            fn others<'a>(f: &Flac<'a>, cover: bool) -> Vec<(u8, &'a [u8])> {
                let mut v: Vec<(u8, &[u8])> = f.blocks.iter().filter(|(t, x)| *t != 1 && *t != 4 && !(cover && is_cover_block(*t, x))).copied().collect();
                v.sort();
                v
            }
            if others(&fa, cover) != others(&fb, cover) {
                return Err("Its cover art or another part of the file would have changed".into());
            }
            let entries_of = |f: &Flac<'_>| -> Vec<String> {
                f.blocks.iter().find(|(t, _)| *t == 4).and_then(|b| vorbis_raw(b.1)).map(|(_, e)| e.iter().map(|x| vorbis_key(x)).collect()).unwrap_or_default()
            };
            // the names the change may replace: the same ones as the splice
            let before_keys = entries_of(&fa);
            let took = took_keys(old);
            let keys: Vec<&str> = changed.iter().flat_map(|f| took.get(f).cloned().unwrap_or_else(|| vorbis_takes(&before_keys, f))).collect();
            let kept = |f: &Flac<'_>| -> Result<Vec<(String, String)>, String> {
                let Some(block) = f.blocks.iter().find(|(t, _)| *t == 4) else { return Ok(vec![]) };
                let (_, entries) = vorbis_raw(block.1).ok_or("Its FLAC comments can't be read safely")?;
                let mut v: Vec<(String, String)> = entries
                    .iter()
                    .map(|e| {
                        let e = String::from_utf8_lossy(e);
                        let (k, v) = e.split_once('=').unwrap_or((&e, ""));
                        (k.to_ascii_uppercase(), v.to_string())
                    })
                    .filter(|(k, _)| !keys.contains(&k.as_str()))
                    .collect();
                v.sort();
                Ok(v)
            };
            let (ka, kb) = (kept(&fa)?, kept(&fb)?);
            if ka != kb {
                let what = ka.iter().find(|e| !kb.contains(e)).or_else(|| kb.iter().find(|e| !ka.contains(e))).map_or("?", |(k, _)| k.as_str());
                return Err(format!("Its {what} tag would have changed"));
            }
            Ok(())
        }
        Kind::Mp4 => {
            if mdat(a)? != mdat(b)? {
                return Err("Its sound would have changed".into());
            }
            let mut idents: Vec<AtomIdent> = changed.iter().flat_map(|f| names(&MP4, f)).map(|n| mp4_ident(n)).collect();
            if cover {
                idents.push(mp4_ident("covr"));
            }
            let keep = |bytes: &[u8]| -> Result<Vec<String>, String> {
                let Tags::Ilst(t) = read_tags(Kind::Mp4, bytes)? else { return Ok(vec![]) };
                let mut v: Vec<String> = t.into_iter().filter(|a| !idents.contains(a.ident())).map(|a| format!("{a:?}")).collect();
                v.sort();
                Ok(v)
            };
            if keep(a)? != keep(b)? {
                return Err("Another of its tags would have changed".into());
            }
            // and in the order they were: the ones kept, then the new ones
            // (an undo: in the order they were before the change)
            let (oa, ob) = (atoms_of(old).unwrap_or(mp4_order(&read_tags(Kind::Mp4, a)?)), mp4_order(&read_tags(Kind::Mp4, b)?));
            let expect: Vec<&AtomIdent> = oa.iter().filter(|i| ob.contains(i)).chain(ob.iter().filter(|i| !oa.contains(i))).collect();
            if ob.iter().collect::<Vec<_>>() != expect {
                return Err("Its tags would have changed order".into());
            }
            Ok(())
        }
    }
}

/// an MP3's ID3v2 tag at its start (with its padding), and the rest of the file
fn split_id3(b: &[u8]) -> (&[u8], &[u8]) {
    if b.len() >= 10 && &b[..3] == b"ID3" {
        let footer = if b[5] & 0x10 != 0 { 10 } else { 0 };
        let n = (10 + syncsafe(&b[6..10]) as usize + footer).min(b.len());
        return (&b[..n], &b[n..]);
    }
    (&[], b)
}

fn syncsafe(b: &[u8]) -> u32 {
    b.iter().fold(0u32, |n, x| (n << 7) | u32::from(x & 0x7F))
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// undo ID3's "unsynchronisation" (a 0 put after every 0xFF)
fn deunsync(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        out.push(b[i]);
        if b[i] == 0xFF && b.get(i + 1) == Some(&0) {
            i += 1;
        }
        i += 1;
    }
    out
}

/// what an ID3 frame holds: its words (text frames, comments, lyrics, user text and links), or
/// its bytes
#[derive(PartialEq, Eq, PartialOrd, Ord, Debug, Clone)]
enum Part {
    Words(Vec<String>),
    Bytes(Vec<u8>),
}

/// a frame of an ID3 tag, as it's stored
struct Id3Frame {
    id: String,
    /// the whole frame, header and all, to copy as it is
    whole: Vec<u8>,
    part: Part,
}

/// an ID3v2 tag's version, frames, and the room its frames have (with the padding), read
/// straight from the file
fn id3_frames(tag: &[u8]) -> Result<(u8, Vec<Id3Frame>, usize), String> {
    if tag.is_empty() {
        return Ok((0, vec![], 0));
    }
    let unreadable = || "Its ID3 tag can't be read safely".to_string();
    if tag.len() < 10 || &tag[..3] != b"ID3" {
        return Err(unreadable());
    }
    let (ver, flags) = (tag[3], tag[5]);
    if !(3..=4).contains(&ver) {
        return Err(format!("Its ID3 tag is in an old format (2.{ver}) that dubplate doesn't write"));
    }
    let end = (10 + syncsafe(&tag[6..10]) as usize).min(tag.len());
    let body: Cow<[u8]> = if ver == 3 && flags & 0x80 != 0 { Cow::Owned(deunsync(&tag[10..end])) } else { Cow::Borrowed(&tag[10..end]) };
    let mut pos = 0usize;
    if flags & 0x40 != 0 && body.len() >= 4 {
        pos = if ver == 3 { 4 + be32(&body[..4]) as usize } else { syncsafe(&body[..4]) as usize };
        if pos > body.len() {
            return Err(unreadable());
        }
    }
    // 2.4, "every frame unsynchronised" said once for the whole tag: each frame copied says it
    // itself (a tag dubplate writes says nothing for the whole tag)
    let all_unsync = ver == 4 && flags & 0x80 != 0;
    let mut out = Vec::new();
    while pos + 10 <= body.len() {
        let id = &body[pos..pos + 4];
        if !id.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) {
            break; // the padding
        }
        let raw = &body[pos + 4..pos + 8];
        // iTunes once wrote 2.4 sizes without the 7-bit coding
        let size = if ver == 4 && raw.iter().all(|b| b & 0x80 == 0) { syncsafe(raw) } else { be32(raw) } as usize;
        let f2 = body[pos + 9] | if all_unsync { 0x02 } else { 0 };
        let start = pos + 10;
        let Some(data) = body.get(start..start + size) else { return Err(unreadable()) };
        let mut whole = body[pos..start + size].to_vec();
        whole[9] = f2;
        pos = start + size;
        let id = String::from_utf8_lossy(id).into_owned();
        // compressed or encrypted: kept as it is
        let packed = if ver == 4 { f2 & 0x0C != 0 } else { f2 & 0xC0 != 0 };
        let mut data: Cow<[u8]> = Cow::Borrowed(data);
        if ver == 4 && !packed {
            if f2 & 0x01 != 0 && data.len() >= 4 {
                data = Cow::Owned(data[4..].to_vec());
            }
            if f2 & 0x02 != 0 {
                data = Cow::Owned(deunsync(&data));
            }
        }
        let wordy = id.starts_with('T') || id == "WXXX" || id == "COMM" || id == "USLT";
        let part = if wordy && !packed && !data.is_empty() { Part::Words(id3_words(&id, &data)) } else { Part::Bytes(data.into_owned()) };
        out.push(Id3Frame { id, whole, part });
    }
    // only padding (zeros) may follow the frames: anything else is a frame that can't be read
    // (an odd name, a size counted another way), and a write would leave it out
    if body.get(pos..).unwrap_or_default().iter().any(|&b| b != 0) {
        return Err(unreadable());
    }
    Ok((ver, out, body.len()))
}

/// the words in a text frame: [language,] the strings it holds (a description first, where it
/// has one), trailing empty ones left out
fn id3_words(id: &str, d: &[u8]) -> Vec<String> {
    let enc = d[0];
    let (lang, text) = if (id == "COMM" || id == "USLT") && d.len() >= 4 { (Some(String::from_utf8_lossy(&d[1..4]).into_owned()), &d[4..]) } else { (None, &d[1..]) };
    let s: String = match enc {
        1 | 2 => {
            let mut big = enc == 2;
            let mut units = Vec::with_capacity(text.len() / 2);
            for p in text.as_chunks::<2>().0 {
                let u = u16::from_be_bytes(*p);
                match u {
                    0xFEFF => big = true,
                    0xFFFE => big = false,
                    _ => units.push(if big { u } else { u.swap_bytes() }),
                }
            }
            String::from_utf16_lossy(&units)
        }
        3 => String::from_utf8_lossy(text).into_owned(),
        _ => text.iter().map(|&b| char::from(b)).collect(),
    };
    let mut parts: Vec<String> = s.split('\0').map(str::to_string).collect();
    while parts.last().is_some_and(String::is_empty) && parts.len() > 1 {
        parts.pop();
    }
    if parts.len() == 1 && parts[0].is_empty() {
        parts.clear();
    }
    lang.into_iter().chain(parts).collect()
}

/// the frames of two ID3 tags are the same, apart from the changed fields' (and the cover
/// pictures, when `cover`)
fn same_id3(a: &[u8], b: &[u8], changed: &[&str], cover: bool, old: Option<&Raw>) -> Result<(), String> {
    let (va, fa, _) = id3_frames(a)?;
    let (vb, fb, _) = id3_frames(b)?;
    if va != 0 && vb != 0 && va != vb {
        return Err(format!("Its ID3 tag would have gone from version 2.{va} to 2.{vb}"));
    }
    // the frames the change may replace: the same ones as the splice
    let t = took_frames(old).unwrap_or_else(|| takes(if va == 0 { 3 } else { va }, &fa));
    let keep = |f: &[Id3Frame]| -> Vec<(String, Part)> {
        let mut v: Vec<(String, Part)> = f.iter().filter(|x| t.field_of(x, changed).is_none() && !(cover && is_cover_frame(x))).map(|x| (x.id.clone(), x.part.clone())).collect();
        v.sort();
        v
    };
    let (ka, kb) = (keep(&fa), keep(&fb));
    if ka != kb {
        let what = ka.iter().find(|x| !kb.contains(x)).or_else(|| kb.iter().find(|x| !ka.contains(x))).map_or("?", |(id, _)| id.as_str());
        return Err(format!("Its {what} tag data would have changed"));
    }
    Ok(())
}

/// a WAV (RIFF) or AIFF (FORM) file's chunks, in their order
struct Riff<'a> {
    magic: &'a [u8],
    form: &'a [u8],
    chunks: Vec<Chunk<'a>>,
    /// anything after the container (some taggers put an ID3 tag there)
    after: &'a [u8],
}

struct Chunk<'a> {
    id: &'a [u8],
    body: &'a [u8],
    /// header, body and the pad byte after an odd-sized body
    whole: &'a [u8],
}

fn riff(b: &[u8], k: Kind) -> Result<Riff<'_>, String> {
    let bad = || "Its file layout can't be read safely".to_string();
    let wav = k == Kind::Wav;
    if b.len() < 12 || (wav && &b[..4] != b"RIFF") || (!wav && &b[..4] != b"FORM") {
        return Err(bad());
    }
    let size = if wav { le32(&b[4..8]) } else { be32(&b[4..8]) } as usize;
    let end = (8 + size).min(b.len());
    let mut r = Riff { magic: &b[..4], form: &b[8..12], chunks: vec![], after: &b[end..] };
    let mut pos = 12;
    while pos + 8 <= end {
        let n = if wav { le32(&b[pos + 4..pos + 8]) } else { be32(&b[pos + 4..pos + 8]) } as usize;
        let body = b.get(pos + 8..pos + 8 + n).filter(|_| pos + 8 + n <= end).ok_or_else(bad)?;
        let next = (pos + 8 + n + (n & 1)).min(end);
        r.chunks.push(Chunk { id: &b[pos..pos + 4], body, whole: &b[pos..next] });
        pos = next;
    }
    // past the container: nothing, padding, or a tag some taggers put there. Anything else (the
    // sound, when the container's size is wrong) would end up behind a new tag chunk.
    let tail_ok = |t: &[u8]| t.iter().all(|&c| c == 0) || t.starts_with(b"ID3") || t.starts_with(b"TAG") || t.starts_with(b"APETAGEX");
    if 8 + size < 12 || !tail_ok(r.after) || !b[pos.min(end)..end].iter().all(|&c| c == 0) {
        return Err(bad());
    }
    Ok(r)
}

/// a FLAC's parts: what's before "fLaC" (a stray ID3 tag), its metadata blocks in their order
/// (type, body), and the sound
struct Flac<'a> {
    before: &'a [u8],
    blocks: Vec<(u8, &'a [u8])>,
    audio: &'a [u8],
}

fn flac(b: &[u8]) -> Result<Flac<'_>, String> {
    let bad = || "Its FLAC layout can't be read safely".to_string();
    let start = split_id3(b).0.len();
    if b.get(start..start + 4) != Some(b"fLaC") {
        return Err(bad());
    }
    let mut f = Flac { before: &b[..start], blocks: vec![], audio: &[] };
    let mut pos = start + 4;
    loop {
        let h = b.get(pos..pos + 4).ok_or_else(bad)?;
        let (last, ty, n) = (h[0] & 0x80 != 0, h[0] & 0x7F, (usize::from(h[1]) << 16) | (usize::from(h[2]) << 8) | usize::from(h[3]));
        f.blocks.push((ty, b.get(pos + 4..pos + 4 + n).ok_or_else(bad)?));
        pos += 4 + n;
        if last {
            break;
        }
    }
    f.audio = &b[pos..];
    Ok(f)
}

/// an MP4's sound: what its "mdat" boxes hold
fn mdat(b: &[u8]) -> Result<Vec<&[u8]>, String> {
    let bad = || "Its MP4 layout can't be read safely".to_string();
    let mut out = vec![];
    let mut pos = 0usize;
    while pos + 8 <= b.len() {
        let mut n = be32(&b[pos..pos + 4]) as usize;
        let mut head = 8;
        if n == 1 {
            let x = b.get(pos + 8..pos + 16).ok_or_else(bad)?;
            n = usize::try_from(u64::from_be_bytes(x.try_into().unwrap_or_default())).unwrap_or(usize::MAX);
            head = 16;
        } else if n == 0 {
            n = b.len() - pos;
        }
        if n < head {
            return Err(bad());
        }
        let end = pos.saturating_add(n).min(b.len());
        if &b[pos + 4..pos + 8] == b"mdat" {
            out.push(&b[pos + head..end]);
        }
        pos = end;
    }
    Ok(out)
}

/// an M4A's sound decodes the same from both files (its boxes say where the sound is: moved
/// wrongly, the changed file would play noise)
fn same_sound(a: &str, b: &str) -> Result<(), String> {
    let dec = |p: &str| rbl_audio::decode_mono(std::path::Path::new(p), Some(20.0)).map(|x| x.samples);
    match (dec(a), dec(b)) {
        (Ok(x), Ok(y)) if x == y => Ok(()),
        (Err(_), _) => Ok(()), // the song itself doesn't decode here: nothing to compare against
        _ => Err("Its sound didn't decode the same from the changed file".into()),
    }
}

// --------------------------------------------------------------------------------- cover art

/// an ID3 frame that is the song's cover: a picture, front cover or of no type (compressed,
/// encrypted or grouped frames are left as they are)
fn is_cover_frame(f: &Id3Frame) -> bool {
    let plain = f.whole.get(9).is_some_and(|fl| fl & 0xEC == 0);
    plain && f.id == "APIC" && matches!(&f.part, Part::Bytes(d) if apic_type(d).is_some_and(|t| t == 0 || t == 3))
}

/// an APIC frame's picture type
fn apic_type(d: &[u8]) -> Option<u8> {
    let z = d.get(1..)?.iter().position(|&c| c == 0)?;
    d.get(2 + z).copied()
}

/// a FLAC picture block that is the song's cover (front cover, or of no type)
fn is_cover_block(t: u8, body: &[u8]) -> bool {
    t == 6 && body.len() >= 4 && matches!(be32(&body[..4]), 0 | 3)
}

/// the ID3 tag of an MP3, WAV or AIFF (empty: none)
fn id3_tag_of(k: Kind, b: &[u8]) -> Result<&[u8], String> {
    Ok(match k {
        Kind::Mp3 => split_id3(b).0,
        Kind::Wav | Kind::Aiff => riff(b, k)?.chunks.iter().find(|c| is_tag_chunk(c.id)).map_or(&[][..], |c| c.body),
        _ => &[],
    })
}

/// the ID3 version the song's tag is written in (a song without one gets 2.3)
fn id3_version(k: Kind, b: &[u8]) -> Result<u8, String> {
    let tag = id3_tag_of(k, b)?;
    Ok(if tag.len() >= 4 && &tag[..3] == b"ID3" { tag[3] } else { 3 })
}

/// the song's cover pictures as its file keeps them: whole APIC frames, FLAC picture blocks, or
/// an M4A's pictures
fn cover_pics(k: Kind, b: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    Ok(match k {
        Kind::Mp3 | Kind::Wav | Kind::Aiff => id3_frames(id3_tag_of(k, b)?)?.1.into_iter().filter(is_cover_frame).map(|f| f.whole).collect(),
        Kind::Flac => flac(b)?.blocks.iter().filter(|(t, x)| is_cover_block(*t, x)).map(|(_, x)| x.to_vec()).collect(),
        Kind::Mp4 => match read_tags(k, b)? {
            Tags::Ilst(t) => t.pictures().into_iter().flatten().map(|p| p.data().to_vec()).collect(),
            _ => vec![],
        },
    })
}

/// a picture as the song's kind of file keeps it, as its front cover
fn native(k: Kind, ver: u8, p: &Pic) -> Vec<u8> {
    match k {
        Kind::Mp3 | Kind::Wav | Kind::Aiff => id3_frame(ver, "APIC", &[&[0u8][..], p.mime.as_bytes(), &[0, 3, 0], &p.data].concat()),
        Kind::Flac => {
            let mut b = Vec::with_capacity(p.data.len() + 64);
            b.extend(3u32.to_be_bytes());
            b.extend((p.mime.len() as u32).to_be_bytes());
            b.extend(p.mime.as_bytes());
            // no description; width, height, 24 bits a pixel, no palette
            for n in [0, p.w, p.h, 24, 0, p.data.len() as u32] {
                b.extend(n.to_be_bytes());
            }
            b.extend(&p.data);
            b
        }
        Kind::Mp4 => p.data.clone(),
    }
}

/// an M4A's pictures replaced
fn mp4_pictures(t: &mut Ilst, pics: &[Vec<u8>]) {
    use lofty::picture::{MimeType, Picture, PictureType};
    t.remove_pictures();
    for d in pics {
        let mime = match d.as_slice() {
            [0x89, b'P', ..] => MimeType::Png,
            [b'G', b'I', b'F', ..] => MimeType::Gif,
            [b'B', b'M', ..] => MimeType::Bmp,
            _ => MimeType::Jpeg,
        };
        t.insert_picture(Picture::unchecked(d.clone()).pic_type(PictureType::CoverFront).mime_type(mime).build());
    }
}

/// the cover pictures' bytes, as lofty reads them (a second reader, for the read-back check)
fn lofty_covers(k: Kind, b: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    use lofty::ogg::OggPictureStorage;
    use lofty::picture::PictureType as P;
    let pics: Vec<lofty::picture::Picture> = match k {
        Kind::Flac => {
            let opts = ParseOptions::new().read_properties(false);
            let f = lofty::flac::FlacFile::read_from(&mut Cursor::new(b), opts).map_err(|e| format!("Its cover art can't be read back ({e})"))?;
            f.pictures().iter().map(|(p, _)| p.clone()).collect()
        }
        _ => match read_tags(k, b)? {
            Tags::Id3(t, _) => lofty::tag::Tag::from(t).pictures().to_vec(),
            Tags::Ilst(t) => return Ok(t.pictures().into_iter().flatten().map(|p| p.data().to_vec()).collect()),
            Tags::Vorbis(_) => vec![],
        },
    };
    // the front cover first (a picture of no type may be a label scan or an artist photo)
    let mut pics: Vec<_> = pics.into_iter().filter(|p| matches!(p.pic_type(), P::Other | P::CoverFront)).collect();
    pics.sort_by_key(|p| p.pic_type() != P::CoverFront);
    Ok(pics.into_iter().map(|p| p.data().to_vec()).collect())
}

/// the song at `path` (a file of the kind `named` is) as it goes on a stick for older decks: its
/// cover one small baseline JPEG, the rest as it is (checked as a tag change is). None: nothing
/// to change (no cover, one that's already fine or can't be read, or a kind of file dubplate
/// doesn't write). `check_sound`: an M4A's sound is decoded from the result too (when it's
/// written; a copy preview only compares it).
pub fn for_decks(path: &str, named: &str, check_sound: bool) -> Result<Option<Vec<u8>>, String> {
    let Ok(k) = kind(named) else { return Ok(None) };
    let before = std::fs::read(paths::longp(path)).map_err(|e| format!("dubplate can't read it ({e})."))?;
    // (a tag dubplate can't read safely: copied as it is)
    if cover_pics(k, &before).is_err() {
        return Ok(None);
    }
    let Some(first) = lofty_covers(k, &before).ok().and_then(|c| c.into_iter().next()) else { return Ok(None) };
    let pic = match crate::coverart::for_decks(&first) {
        Ok(Some(p)) => p,
        _ => return Ok(None),
    };
    let tags = read_tags(k, &before)?;
    if let Tags::Id3(_, Some(Id3v2Version::V2)) = tags {
        return Ok(None);
    }
    let pics = vec![native(k, id3_version(k, &before)?, &pic)];
    let after = splice(k, &before, &tags, &Values::new(), Some(&pics), None)?;
    let why = |w: String| format!("{w}, so it was copied as it is");
    same_outside(k, &before, &after, &[COVER], None).map_err(why)?;
    if cover_pics(k, &after).map_err(why)? != pics || lofty_covers(k, &after).map_err(why)? != [pic.data] {
        return Err(why("Its smaller cover art didn't read back as written".into()));
    }
    if values(&read_tags(k, &after).map_err(why)?) != values(&tags) {
        return Err(why("Its tags didn't read back the same".into()));
    }
    if k == Kind::Mp4 && check_sound {
        // its boxes, moved by the smaller cover, still lead to the sound (as after a tag change)
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let tmp = std::env::temp_dir().join(format!("dubplate-deck-{}-{}.m4a", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let tmp = tmp.to_string_lossy().into_owned();
        let _gone = Leftover(Some(tmp.clone()));
        std::fs::write(&tmp, &after).map_err(|e| why(format!("Its smaller copy couldn't be checked ({e})")))?;
        same_sound(path, &tmp).map_err(why)?;
    }
    Ok(Some(after))
}

// --------------------------------------------------------------------------- many songs at once

/// why a song a reader tripped up on was left as it was
const TRIPPED: &str = "dubplate hit a bug reading this song, so it was left as it was.";

/// what writing to several songs did
#[derive(Default, Debug)]
pub struct Outcome {
    pub edits: Vec<Edit>,
    /// songs that already said that
    pub same: usize,
    /// (path, why)
    pub failed: Vec<(String, String)>,
}

/// set each song's fields and cover (`each` is told which one is next)
pub fn write_all(songs: &[(String, Values, Option<Art>)], mut each: impl FnMut(usize, &str)) -> Outcome {
    let mut o = Outcome::default();
    for (i, (p, want, art)) in songs.iter().enumerate() {
        each(i, p);
        // a song that trips up a reader is that song failing: the others still go, and what was
        // written is still recorded (for Undo)
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| write(p, want, art.as_ref()))).unwrap_or_else(|_| Err(TRIPPED.into())) {
            Ok(Some(e)) => o.edits.push(e),
            Ok(None) => o.same += 1,
            Err(e) => o.failed.push((p.clone(), e)),
        }
    }
    o
}

/// put a change back on every song it changed, where the song is still as it left it:
/// (the songs put back, (path, why) for those left as they are)
pub fn undo_all(edits: &[Edit], mut each: impl FnMut(usize, &str)) -> (Vec<Edit>, Vec<(String, String)>) {
    let (mut back, mut left) = (Vec::new(), Vec::new());
    for (i, e) in edits.iter().enumerate() {
        each(i, &e.path);
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| undo(e))).unwrap_or_else(|_| Err(TRIPPED.into())) {
            Ok(Some(done)) => back.push(done),
            Ok(None) => {}
            Err(why) => left.push((e.path.clone(), why)),
        }
    }
    (back, left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::id3::v2::{Frame, TextInformationFrame};
    use lofty::TextEncoding;

    fn vals(pairs: &[(&str, &str)]) -> Values {
        pairs.iter().map(|(k, v)| (k.to_string(), if v.is_empty() { vec![] } else { vec![v.to_string()] })).collect()
    }

    /// a short silent WAV, so lofty and the checks have a real file
    fn wav(path: &std::path::Path) {
        let mut w = b"RIFF".to_vec();
        w.extend((36u32 + 8000).to_le_bytes().iter().chain(b"WAVEfmt ").chain(&16u32.to_le_bytes()));
        w.extend([1, 0, 1, 0]);
        w.extend(8000u32.to_le_bytes().iter().chain(&16000u32.to_le_bytes()).chain(&[2, 0, 16, 0]).chain(b"data"));
        w.extend(8000u32.to_le_bytes());
        w.extend((0..8000u32).map(|i| (i % 251) as u8));
        std::fs::write(path, w).unwrap();
    }

    /// an MP3 made of a few silent frames, with an ID3v2.3 tag holding Serato's and Traktor's data
    fn mp3(path: &std::path::Path) {
        use lofty::id3::v2::{BinaryFrame, GeneralEncapsulatedObject};
        let mut audio = Vec::new();
        for _ in 0..20 {
            // MPEG-1 layer 3, 128 kbps, 44.1 kHz: 417-byte frames
            let mut f = vec![0xFF, 0xFB, 0x90, 0x64];
            f.resize(417, 0x55);
            audio.extend(f);
        }
        std::fs::write(path, &audio).unwrap();
        let mut t = Id3v2Tag::default();
        t.set_title("Old Title".into());
        t.set_artist("Artist".into());
        t.set_genre("Hard Trance".into());
        t.insert(Frame::Text(TextInformationFrame::new(FrameId::Valid("TBPM".into()), TextEncoding::Latin1, "150")));
        t.insert(Frame::Text(TextInformationFrame::new(FrameId::Valid("TKEY".into()), TextEncoding::Latin1, "8A")));
        let g = GeneralEncapsulatedObject::new(TextEncoding::Latin1, Some("application/octet-stream".into()), None, Some("Serato Markers2".into()), vec![1, 2, 3, 0, 255, 0, 7]);
        t.insert(Frame::Binary(BinaryFrame::new(FrameId::Valid("GEOB".into()), g.as_bytes(WriteOptions::default()).unwrap())));
        t.insert(Frame::Binary(BinaryFrame::new(FrameId::Valid("PRIV".into()), b"TRAKTOR4\0\x01\x02\x03\xff".to_vec())));
        t.save_to_path(path, WriteOptions::new().use_id3v23(true)).unwrap();
    }

    #[test]
    fn an_mp3_keeps_its_dj_data_and_version() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("song.mp3");
        mp3(&p);
        let path = p.to_string_lossy().into_owned();
        let raw_before = std::fs::read(&p).unwrap();
        let (_, frames_before, _) = id3_frames(split_id3(&raw_before).0).unwrap();
        assert_eq!(raw_before[3], 3, "made as ID3v2.3");

        let e = write(&path, &vals(&[("title", "New Title"), ("label", "Dark Label"), ("year", "2019"), ("comment", "hype 9")]), None).unwrap().unwrap();
        assert_eq!(e.before["title"], ["Old Title"]);
        assert!(e.before["label"].is_empty());
        let now = read(&path).unwrap();
        assert_eq!(now["title"], ["New Title"]);
        assert_eq!(now["label"], ["Dark Label"]);
        assert_eq!(now["year"], ["2019"]);
        assert_eq!(now["genre"], ["Hard Trance"], "untouched");
        let raw = std::fs::read(&p).unwrap();
        assert_eq!(raw[3], 3, "still ID3v2.3");
        let (_, frames, _) = id3_frames(split_id3(&raw).0).unwrap();
        for id in ["GEOB", "PRIV", "TBPM", "TKEY"] {
            let whole = |f: &[Id3Frame]| f.iter().find(|f| f.id == id).map(|f| f.whole.clone());
            assert!(whole(&frames).is_some());
            assert_eq!(whole(&frames), whole(&frames_before), "{id} kept byte for byte");
        }
        assert_eq!(split_id3(&raw).1, split_id3(&raw_before).1, "the sound is the same bytes");
        assert!(!std::path::Path::new(&temp_path(&path)).exists(), "no copy left beside it");

        // the same again: nothing to do
        assert!(write(&path, &vals(&[("title", "New Title")]), None).unwrap().is_none());
        // undo puts it back, label and all
        undo(&e).unwrap();
        let back = read(&path).unwrap();
        assert_eq!(back["title"], ["Old Title"]);
        assert!(!back.contains_key("label") && !back.contains_key("year") && !back.contains_key("comment"));
        let (_, frames, _) = id3_frames(split_id3(&std::fs::read(&p).unwrap()).0).unwrap();
        assert!(frames.iter().any(|f| f.id == "GEOB"));
    }

    #[test]
    fn undo_leaves_a_song_changed_since() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("song.mp3");
        mp3(&p);
        let path = p.to_string_lossy().into_owned();
        let e = write(&path, &vals(&[("genre", "Techno")]), None).unwrap().unwrap();
        // another tagger writes to it afterwards
        let mut e2 = e.clone();
        e2.size += 1;
        assert!(undo(&e2).unwrap_err().contains("changed since"));
        assert_eq!(read(&path).unwrap()["genre"], ["Techno"]);
    }

    #[test]
    fn a_wav_gets_an_id3_chunk_and_keeps_its_sound() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("song.wav");
        wav(&p);
        let path = p.to_string_lossy().into_owned();
        let before = std::fs::read(&p).unwrap();
        write(&path, &vals(&[("artist", "Kölsch"), ("track", "3/12")]), None).unwrap().unwrap();
        let after = std::fs::read(&p).unwrap();
        let (a, b) = (riff(&before, Kind::Wav).unwrap(), riff(&after, Kind::Wav).unwrap());
        let ids = |r: &Riff<'_>| r.chunks.iter().map(|c| (c.id.to_vec(), c.body.len())).collect::<Vec<_>>();
        assert_eq!(&ids(&b)[..2], &ids(&a)[..], "fmt and data as they were, then the tag");
        assert_eq!(b.chunks[2].id, b"id3 ");
        assert_eq!(b.chunks[1].body, a.chunks[1].body);
        let now = read(&path).unwrap();
        assert_eq!((now["artist"][0].as_str(), now["track"][0].as_str()), ("Kölsch", "3/12"));
    }

    /// a FLAC with a stream header, the comments given, some padding and stand-in sound
    fn flac_file(path: &std::path::Path, comments: &[&str]) {
        let mut info = vec![0x10, 0, 0x10, 0, 0, 0, 0, 0, 0, 0];
        info.extend(((44100u64 << 44) | (1 << 41) | (15 << 36)).to_be_bytes());
        info.extend([0; 16]);
        let mut vc = Vec::new();
        vc.extend(4u32.to_le_bytes());
        vc.extend(b"test");
        vc.extend((comments.len() as u32).to_le_bytes());
        for c in comments {
            vc.extend((c.len() as u32).to_le_bytes());
            vc.extend(c.as_bytes());
        }
        let mut f = b"fLaC".to_vec();
        for (t, body, last) in [(0u8, info, false), (4, vc, false), (1, vec![0; 64], true)] {
            f.push(t | if last { 0x80 } else { 0 });
            f.extend([(body.len() >> 16) as u8, (body.len() >> 8) as u8, body.len() as u8]);
            f.extend(body);
        }
        f.extend([0xFF, 0xF8, 0x69, 0x08].repeat(100));
        std::fs::write(path, f).unwrap();
    }

    #[test]
    fn a_flac_keeps_a_fields_other_names_and_its_sound() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("song.flac");
        flac_file(&p, &["TITLE=Old", "COMMENT=hype 9", "DESCRIPTION=liner notes", "SERATO_MARKERS_V2=AQIDBA==", "organization=Lab"]);
        let path = p.to_string_lossy().into_owned();
        let before = std::fs::read(&p).unwrap();
        let e = write(&path, &vals(&[("comment", "hype 10"), ("label", "New Label"), ("title", "New")]), None).unwrap().unwrap();
        let after = std::fs::read(&p).unwrap();
        let (fa, fb) = (flac(&before).unwrap(), flac(&after).unwrap());
        assert_eq!(fa.audio, fb.audio, "the sound is the same bytes");
        assert_eq!(before.len(), after.len(), "the padding took up the difference");
        let (_, entries) = vorbis_raw(fb.blocks[1].1).unwrap();
        let entries: Vec<String> = entries.iter().map(|e| String::from_utf8_lossy(e).into_owned()).collect();
        assert_eq!(entries, ["TITLE=New", "COMMENT=hype 10", "DESCRIPTION=liner notes", "SERATO_MARKERS_V2=AQIDBA==", "organization=New Label"], "in place, under the names they had");
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), before, "put back byte for byte");
    }

    #[test]
    fn an_old_mp3s_date_and_a_records_track_go_back_as_they_were() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("song.mp3");
        let frames = [("TIT2", "x"), ("TYER", "2019"), ("TDAT", "0305"), ("TRCK", "A1")];
        let mut body = Vec::new();
        for (id, v) in frames {
            body.extend(id3_frame(3, id, &[&[0u8][..], v.as_bytes()].concat()));
        }
        body.extend([0; 100]);
        let n = body.len() as u32;
        let tag = [&b"ID3"[..], &[3, 0, 0], &[(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F], &body].concat();
        std::fs::write(&p, [tag, [0xFF, 0xFB, 0x90, 0x64].repeat(300)].concat()).unwrap();
        let path = p.to_string_lossy().into_owned();
        let before = std::fs::read(&p).unwrap();
        assert_eq!(read(&path).unwrap()["year"], ["2019-05-03"], "read as one date");
        let e = write(&path, &vals(&[("year", "2020-12-24"), ("track", "1")]), None).unwrap().unwrap();
        let (_, f, _) = id3_frames(split_id3(&std::fs::read(&p).unwrap()).0).unwrap();
        let words = |id: &str| f.iter().find(|x| x.id == id).map(|x| x.part.clone());
        assert_eq!(words("TYER"), Some(Part::Words(vec!["2020".into()])));
        assert_eq!(words("TDAT"), Some(Part::Words(vec!["2412".into()])));
        assert_eq!(read(&path).unwrap()["year"], ["2020-12-24"]);
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), before, "the date and the track \"A1\" put back as they were");
    }

    #[test]
    fn values_are_checked_before_writing() {
        assert!(check_value("year", "2019").is_ok());
        assert!(check_value("year", "2019-05-03").is_ok());
        assert!(check_value("year", "nineteen").is_err());
        assert!(check_value("track", "7/12").is_ok());
        assert!(check_value("track", "seven").is_err());
        assert!(check_value("track", "A1").is_ok(), "a record's side and track");
        assert!(check_value("bpm", "150").is_err(), "BPM and key are left to the DJ apps and puppi3's analyzer");
        assert!(check_value("genre", "").is_ok(), "empty: the field goes");
        assert!(check_value("title", "a\0b").is_err(), "an MP3 splits a field at a null");
        assert!(check_value("comment", "two\nlines").is_ok());
        assert!(!can_edit("x.ogg") && can_edit("x.FLAC") && can_edit("x.m4a"));
    }

    #[test]
    fn id3_words_read_every_encoding_alike() {
        // the same title in Latin-1, UTF-16 (little-endian, with its mark) and UTF-8
        let latin = [0u8, b'K', 0xF6, b'l'];
        let utf16 = [1u8, 0xFF, 0xFE, b'K', 0, 0xF6, 0, b'l', 0];
        let utf8 = [3u8, b'K', 0xC3, 0xB6, b'l'];
        let w = |d: &[u8]| id3_words("TIT2", d);
        assert_eq!(w(&latin), ["Köl"]);
        assert_eq!(w(&utf16), w(&latin));
        assert_eq!(w(&utf8), w(&latin));
        assert_eq!(id3_words("COMM", &[0, b'e', b'n', b'g', 0, b'h', b'i']), ["eng", "", "hi"]);
    }

    fn picture(w: u32, h: u32, shade: u8) -> Arc<Pic> {
        let img = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| image::Rgb([x as u8, y as u8, shade])));
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
        Arc::new(crate::coverart::for_library(out.into_inner()).unwrap())
    }

    #[test]
    fn cover_art_goes_in_and_comes_back_out() {
        let dir = tempfile::tempdir().unwrap();
        crate::coverart::TEST_DIR.with(|d| *d.borrow_mut() = Some(dir.path().join("kept").to_string_lossy().into_owned()));
        let big = picture(900, 900, 60);
        for name in ["song.mp3", "song.wav", "song.flac"] {
            let p = dir.path().join(name);
            match name {
                "song.mp3" => mp3(&p),
                "song.wav" => wav(&p),
                _ => flac_file(&p, &["TITLE=x", "ARTIST=y"]),
            }
            let path = p.to_string_lossy().into_owned();
            let k = kind(&path).unwrap();
            let raw = std::fs::read(&p).unwrap();
            // a cover goes in; the fields, DJ data and sound stay (checked by write itself too)
            let e = write(&path, &Values::new(), Some(&Art::Set(big.clone()))).unwrap().unwrap();
            let now = std::fs::read(&p).unwrap();
            assert_eq!(lofty_covers(k, &now).unwrap(), std::slice::from_ref(&big.data), "{name}");
            assert_eq!(values(&read_tags(k, &now).unwrap()), values(&read_tags(k, &raw).unwrap()), "{name}");
            assert!(write(&path, &Values::new(), Some(&Art::Set(big.clone()))).unwrap().is_none(), "{name}: it already has it");
            // a smaller copy for the decks: one baseline JPEG of 500 px, the rest as it was
            let deck = for_decks(&path, &path, true).unwrap().unwrap();
            let c = lofty_covers(k, &deck).unwrap();
            assert_eq!(c.len(), 1, "{name}");
            assert!(crate::coverart::for_decks(&c[0]).unwrap().is_none(), "{name}: deck-ready");
            same_outside(k, &now, &deck, &[COVER], None).unwrap();
            // undo: no cover again
            undo(&e).unwrap();
            assert!(cover_pics(k, &std::fs::read(&p).unwrap()).unwrap().is_empty(), "{name}");
            assert!(for_decks(&path, &path, true).unwrap().is_none(), "{name}: no cover, nothing to make smaller");
        }
    }

    #[test]
    fn only_the_front_cover_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        crate::coverart::TEST_DIR.with(|d| *d.borrow_mut() = Some(dir.path().join("kept").to_string_lossy().into_owned()));
        let p = dir.path().join("song.mp3");
        mp3(&p);
        let path = p.to_string_lossy().into_owned();
        // a front cover and a back cover
        let pic = |t: u8, x: &Pic| id3_frame(3, "APIC", &[&[0u8][..], b"image/jpeg\0", &[t, 0], &x.data].concat());
        let (front, back) = (pic(3, &picture(300, 300, 10)), pic(4, &picture(200, 200, 200)));
        let raw = std::fs::read(&p).unwrap();
        let (tag, rest) = split_id3(&raw);
        std::fs::write(&p, [id3_splice(tag, &Values::new(), Some(&[front.clone(), back.clone()]), None).unwrap(), rest.to_vec()].concat()).unwrap();
        let has_back = || id3_frames(split_id3(&std::fs::read(&p).unwrap()).0).unwrap().1.iter().any(|f| f.whole == back);
        let e = write(&path, &vals(&[("title", "New")]), Some(&Art::Set(picture(400, 400, 99)))).unwrap().unwrap();
        assert!(has_back());
        assert_eq!(e.after.keys().collect::<Vec<_>>(), ["title"]);
        undo(&e).unwrap();
        assert_eq!(cover_pics(Kind::Mp3, &std::fs::read(&p).unwrap()).unwrap(), std::slice::from_ref(&front), "the old front cover, byte for byte");
        assert!(has_back());
        assert_eq!(read(&path).unwrap()["title"], ["Old Title"]);
        write(&path, &Values::new(), Some(&Art::Remove)).unwrap().unwrap();
        assert!(cover_pics(Kind::Mp3, &std::fs::read(&p).unwrap()).unwrap().is_empty());
        assert!(has_back());
    }

    /// run on copies of real songs: DUBPLATE_TAGTEST=<folder of copies> cargo test real_copies -- --ignored --nocapture
    /// (every song there is changed, then put back; then given a cover, put back, and made ready
    /// for older decks in memory)
    #[test]
    #[ignore]
    fn real_copies() {
        let Ok(dir) = std::env::var("DUBPLATE_TAGTEST") else { return };
        let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path().to_string_lossy().into_owned()).filter(|p| can_edit(p)).collect();
        files.sort();
        let (mut ok, mut refused) = (0, 0);
        for p in &files {
            let before = std::fs::read(p).unwrap();
            let r = write(p, &vals(&[("comment", "dubplate test ✓"), ("label", "Test Label"), ("genre", "Test Genre"), ("track", "7"), ("year", "2021-02-03")]), None);
            match r {
                Ok(Some(e)) => {
                    undo(&e).unwrap_or_else(|x| panic!("{p}: undo: {x}"));
                    // put back: every field as it was
                    let k = kind(p).unwrap();
                    assert_eq!(values(&read_tags(k, &std::fs::read(p).unwrap()).unwrap()), values(&read_tags(k, &before).unwrap()), "{p}");
                    ok += 1;
                }
                Ok(None) => println!("{p}: nothing to change"),
                Err(e) => {
                    refused += 1;
                    println!("{p}: refused: {e}");
                    assert_eq!(std::fs::read(p).unwrap(), before, "{p}: a refused song is untouched");
                }
            }
        }
        println!("{ok} written and put back, {refused} refused, of {}", files.len());
        let app = tempfile::tempdir().unwrap();
        crate::coverart::TEST_DIR.with(|d| *d.borrow_mut() = Some(app.path().to_string_lossy().into_owned()));
        let pic = picture(700, 700, 30);
        let (mut art, mut decks) = (0, 0);
        for p in &files {
            let before = std::fs::read(p).unwrap();
            let k = kind(p).unwrap();
            match write(p, &Values::new(), Some(&Art::Set(pic.clone()))) {
                Ok(Some(e)) => {
                    assert_eq!(lofty_covers(k, &std::fs::read(p).unwrap()).unwrap(), std::slice::from_ref(&pic.data), "{p}");
                    undo(&e).unwrap_or_else(|x| panic!("{p}: cover undo: {x}"));
                    let after = std::fs::read(p).unwrap();
                    assert_eq!(cover_pics(k, &after).unwrap(), cover_pics(k, &before).unwrap(), "{p}: its own cover back");
                    same_outside(k, &before, &after, &[COVER], None).unwrap_or_else(|x| panic!("{p}: {x}"));
                    art += 1;
                }
                Ok(None) => println!("{p}: already has that cover"),
                Err(e) => {
                    println!("{p}: cover refused: {e}");
                    assert_eq!(std::fs::read(p).unwrap(), before, "{p}: a refused song is untouched");
                }
            }
            match for_decks(p, p, true) {
                Ok(Some(b)) => {
                    let c = lofty_covers(k, &b).unwrap();
                    println!("{p}: for decks {} KB -> {} KB, cover {} KB", before.len() >> 10, b.len() >> 10, c[0].len() >> 10);
                    decks += 1;
                }
                Ok(None) => println!("{p}: for decks: as it is"),
                Err(e) => println!("{p}: for decks: {e}"),
            }
        }
        println!("cover set and put back on {art}, made smaller for decks {decks}, of {}", files.len());
    }

    /// an MP3 whose ID3 tag (version `ver`, tag flags `flags`) is these raw frames (name, format
    /// flags, data), then `tail` inside the tag
    fn raw_mp3(path: &std::path::Path, ver: u8, flags: u8, frames: &[(&str, u8, Vec<u8>)], tail: &[u8]) {
        let mut body = Vec::new();
        for (id, fl, data) in frames {
            let mut f = id3_frame(ver, id, data);
            f[9] = *fl;
            body.extend(f);
        }
        body.extend(tail);
        let n = body.len() as u32;
        let size = [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F];
        let mut f = [&b"ID3"[..], &[ver, 0, flags], &size, &body].concat();
        for _ in 0..20 {
            let mut fr = vec![0xFF, 0xFB, 0x90, 0x64];
            fr.resize(417, 0x55);
            f.extend(fr);
        }
        std::fs::write(path, f).unwrap();
    }

    fn latin1(s: &str) -> Vec<u8> {
        [&[0u8][..], s.as_bytes()].concat()
    }

    #[test]
    fn a_tag_with_parts_it_cant_read_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("song.mp3");
        let path = p.to_string_lossy().into_owned();
        let want = vals(&[("title", "New")]);
        // a 2.3 tag holding a frame named the 2.2 way after its title: a write would leave it out
        raw_mp3(&p, 3, 0, &[("TIT2", 0, latin1("Old"))], &[b"PIC\0\0\0\x05\0\0hello".as_slice(), &[0; 64]].concat());
        let before = std::fs::read(&p).unwrap();
        assert!(write(&path, &want, None).is_err());
        assert_eq!(std::fs::read(&p).unwrap(), before);
        // a 2.4 frame whose size isn't in the 7-bit coding (300 read as 172): its picture would be cut
        let mut f = id3_frame(4, "APIC", &[&[0u8][..], b"image/jpeg\0\x03\0", &[0x55; 285]].concat());
        f[4..8].copy_from_slice(&300u32.to_be_bytes());
        let tag = [id3_frame(4, "TIT2", &[&[3u8][..], b"Old"].concat()), f, vec![0; 64]].concat();
        let n = tag.len() as u32;
        let mut file = [&b"ID3\x04\0\0"[..], &[(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F], &tag].concat();
        file.extend(&before[before.len() - 417 * 20..]);
        std::fs::write(&p, &file).unwrap();
        assert!(write(&path, &want, None).is_err());
        assert_eq!(std::fs::read(&p).unwrap(), file);
        // only zeros after the frames: written
        raw_mp3(&p, 3, 0, &[("TIT2", 0, latin1("Old"))], &[0; 64]);
        assert!(write(&path, &want, None).unwrap().is_some());
    }

    #[test]
    fn a_24_tag_unsynchronised_as_a_whole_keeps_its_frames() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("song.mp3");
        let path = p.to_string_lossy().into_owned();
        // the tag says once that every frame is unsynchronised: FF E0 kept as FF 00 E0
        let private = |t: &Tags| match t {
            Tags::Id3(t, _) => t.into_iter().find_map(|f| match f {
                lofty::id3::v2::Frame::Private(p) => Some(p.private_data.to_vec()),
                _ => None,
            }),
            _ => None,
        };
        raw_mp3(&p, 4, 0x80, &[("TIT2", 0, [&[3u8][..], b"Old"].concat()), ("PRIV", 0, b"dj\0\xFF\x00\xE0\x01".to_vec())], &[0; 64]);
        assert_eq!(private(&read_tags(Kind::Mp3, &std::fs::read(&p).unwrap()).unwrap()).unwrap(), b"\xFF\xE0\x01");
        write(&path, &vals(&[("title", "New")]), None).unwrap().unwrap();
        let after = std::fs::read(&p).unwrap();
        assert_eq!(private(&read_tags(Kind::Mp3, &after).unwrap()).unwrap(), b"\xFF\xE0\x01", "the frame still reads as it did");
        assert_eq!(read(&path).unwrap()["title"], ["New"]);
    }

    #[test]
    fn a_wav_whose_size_is_wrong_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("song.wav");
        let path = p.to_string_lossy().into_owned();
        wav(&p);
        // a recorder that stopped before writing the sizes: the sound is past the container's end
        let mut b = std::fs::read(&p).unwrap();
        b[4..8].copy_from_slice(&36u32.to_le_bytes());
        b[40..44].copy_from_slice(&0u32.to_le_bytes());
        std::fs::write(&p, &b).unwrap();
        assert!(write(&path, &vals(&[("title", "New")]), None).is_err());
        assert_eq!(std::fs::read(&p).unwrap(), b);
    }

    #[test]
    fn a_flac_track_number_is_kept_as_typed() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("song.flac");
        let path = p.to_string_lossy().into_owned();
        flac_file(&p, &["TRACKNUMBER=3", "TITLE=Song"]);
        for t in ["7/12", "07", "A1", "7"] {
            write(&path, &vals(&[("track", t)]), None).unwrap_or_else(|e| panic!("{t}: {e}"));
            assert_eq!(read(&path).unwrap()["track"], [t]);
        }
    }

    #[test]
    fn undo_puts_the_song_back_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        let all = vals(&[("year", "2021"), ("comment", "new"), ("title", "New"), ("track", "9")]);
        // a 2.4 date with its time (lofty reads only its year), an iTunes comment of several parts
        let p = dir.path().join("song.mp3");
        let path = p.to_string_lossy().into_owned();
        raw_mp3(&p, 4, 0, &[("TIT2", 0, [&[3u8][..], b"Song"].concat()), ("TDRC", 0, [&[3u8][..], b"2019-01-05 02:00:00"].concat()), ("COMM", 0, b"\x03eng\x000\x00 00000EB3 00000000\x00 00000210".to_vec())], &[0; 256]);
        let before = std::fs::read(&p).unwrap();
        let e = write(&path, &all, None).unwrap().unwrap();
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), before);
        // a 2.3 date as its year, day and time; no tag at all
        raw_mp3(&p, 3, 0, &[("TYER", 0, latin1("2022-12-23")), ("TYER", 0, latin1("2022")), ("TDAT", 0, latin1("2312")), ("TRCK", 0, latin1("01"))], &[0; 256]);
        let before = std::fs::read(&p).unwrap();
        let e = write(&path, &all, None).unwrap().unwrap();
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), before);
        let bare = &before[split_id3(&before).0.len()..];
        std::fs::write(&p, bare).unwrap();
        let e = write(&path, &all, None).unwrap().unwrap();
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), bare, "no tag again");
        // a FLAC: comments of odd case and repeated
        let p = dir.path().join("song.flac");
        let path = p.to_string_lossy().into_owned();
        flac_file(&p, &["title=Song", "Date=2019-01-05 02:00", "COMMENT=a", "COMMENT=b", "TRACKNUMBER=03/10"]);
        let before = std::fs::read(&p).unwrap();
        let e = write(&path, &all, None).unwrap().unwrap();
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), before);
        // a WAV that had no tag: no tag chunk again
        let p = dir.path().join("song.wav");
        let path = p.to_string_lossy().into_owned();
        wav(&p);
        let before = std::fs::read(&p).unwrap();
        let e = write(&path, &all, None).unwrap().unwrap();
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), before);
    }

    #[test]
    fn undo_fills_a_tag_a_change_emptied_and_puts_back_several_values() {
        let dir = tempfile::tempdir().unwrap();
        crate::coverart::TEST_DIR.with(|d| *d.borrow_mut() = Some(dir.path().join("kept").to_string_lossy().into_owned()));
        let p = dir.path().join("song.mp3");
        let path = p.to_string_lossy().into_owned();
        let ver = |b: &[u8]| split_id3(b).0.get(3).copied();
        // a 2.4 tag holding only its cover: taking it out leaves an empty 2.4 tag, and Undo puts
        // the cover back in it
        let pic = picture(300, 300, 9);
        let apic = [&b"\x00image/jpeg\x00\x03\x00"[..], &pic.data].concat();
        raw_mp3(&p, 4, 0, &[("APIC", 0, apic)], &[0; 128]);
        let before = std::fs::read(&p).unwrap();
        let e = write(&path, &Values::new(), Some(&Art::Remove)).unwrap().unwrap();
        let now = std::fs::read(&p).unwrap();
        assert_eq!(ver(&now), Some(4), "the emptied tag stays, as 2.4");
        assert!(cover_pics(Kind::Mp3, &now).unwrap().is_empty());
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), before);
        // a 2.4 tag holding only a title, taken out and put back
        raw_mp3(&p, 4, 0, &[("TIT2", 0, [&[3u8][..], b"Song"].concat())], &[0; 64]);
        let before = std::fs::read(&p).unwrap();
        let e = write(&path, &vals(&[("title", "")]), None).unwrap().unwrap();
        assert_eq!(ver(&std::fs::read(&p).unwrap()), Some(4));
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), before);
        // a 2.3 artist of two values (as Mp3tag writes them): changed, then put back as it was
        raw_mp3(&p, 3, 0, &[("TIT2", 0, latin1("Song")), ("TPE1", 0, latin1("A\0B"))], &[0; 64]);
        let before = std::fs::read(&p).unwrap();
        assert_eq!(read(&path).unwrap()["artist"], ["A", "B"]);
        let e = write(&path, &vals(&[("artist", "C")]), None).unwrap().unwrap();
        assert_eq!(read(&path).unwrap()["artist"], ["C"]);
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), before);
        // a tag with no room to spare: the change makes it bigger, Undo makes it its size again
        for ver in [3, 4] {
            raw_mp3(&p, ver, 0, &[("TIT2", 0, latin1("Song")), ("TPE1", 0, latin1("Artist"))], &[]);
            let before = std::fs::read(&p).unwrap();
            let e = write(&path, &vals(&[("title", "A much longer title than the tag has room for"), ("album", "New")]), None).unwrap().unwrap();
            assert!(std::fs::read(&p).unwrap().len() > before.len());
            undo(&e).unwrap();
            assert_eq!(std::fs::read(&p).unwrap(), before, "2.{ver}");
        }
        // an M4A field's values each stay their own
        let mut t = Ilst::default();
        mp4_set(&mut t, "label", &["A".into(), "B".into()]).unwrap();
        mp4_set(&mut t, "genre", &["Techno".into(), "Acid".into()]).unwrap();
        let v = values(&Tags::Ilst(t));
        assert_eq!(v["label"], ["A", "B"]);
        assert_eq!(v["genre"], ["Techno", "Acid"], "every genre, not only the first");
    }

    #[test]
    fn undo_after_clearing_everything_puts_every_frame_back_where_it_was() {
        let dir = tempfile::tempdir().unwrap();
        crate::coverart::TEST_DIR.with(|d| *d.borrow_mut() = Some(dir.path().join("kept").to_string_lossy().into_owned()));
        let none: Values = FIELDS.iter().map(|f| (f.to_string(), vec![])).collect();
        let pic = picture(200, 200, 5);
        // an MP3: the fields among other frames, the cover between them, and an empty comment in
        // another language that the cleared one hid (an undo must leave it be)
        let p = dir.path().join("song.mp3");
        let path = p.to_string_lossy().into_owned();
        let utf8 = |t: &str| [&[3u8][..], t.as_bytes()].concat();
        let apic = [&b"\x00image/jpeg\x00\x03\x00"[..], &pic.data].concat();
        raw_mp3(&p, 4, 0, &[("TIT2", 0, utf8("Song")), ("TXXX", 0, utf8("DJ\0data")), ("APIC", 0, apic), ("TPE1", 0, utf8("Artist")), ("COMM", 0, b"\x03eng\x00a comment".to_vec()), ("PRIV", 0, b"x\0y".to_vec()), ("COMM", 0, b"\x03ita\x00".to_vec()), ("TDRC", 0, utf8("2019"))], &[0; 128]);
        let before = std::fs::read(&p).unwrap();
        let e = write(&path, &none, Some(&Art::Remove)).unwrap().unwrap();
        assert!(read(&path).unwrap().is_empty());
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), before);
        // a FLAC: a cover before the comments and one after a back cover, and a label under two
        // names, the second one empty
        let p = dir.path().join("song.flac");
        let path = p.to_string_lossy().into_owned();
        flac_file(&p, &["TITLE=Song", "SERATO_MARKERS=x", "ARTIST=A", "ORGANIZATION=Lab", "PUBLISHER=", "DATE=2019"]);
        let f = std::fs::read(&p).unwrap();
        let picture_block = |kind: u32| {
            let mut b = kind.to_be_bytes().to_vec();
            b.extend(10u32.to_be_bytes());
            b.extend(b"image/jpeg");
            for n in [0, 200, 200, 24, 0, pic.data.len() as u32] {
                b.extend(n.to_be_bytes());
            }
            b.extend(&pic.data);
            b
        };
        let fl = flac(&f).unwrap();
        let mut blocks: Vec<(u8, Vec<u8>)> = fl.blocks.iter().map(|(t, b)| (*t, b.to_vec())).collect();
        blocks.insert(1, (6, picture_block(3)));
        blocks.insert(3, (6, picture_block(4)));
        blocks.insert(4, (6, picture_block(0)));
        let mut out = b"fLaC".to_vec();
        let last = blocks.len() - 1;
        for (i, (t, b)) in blocks.iter().enumerate() {
            out.push(t | if i == last { 0x80 } else { 0 });
            out.extend([(b.len() >> 16) as u8, (b.len() >> 8) as u8, b.len() as u8]);
            out.extend(b);
        }
        out.extend(fl.audio);
        std::fs::write(&p, &out).unwrap();
        let e = write(&path, &none, Some(&Art::Remove)).unwrap().unwrap();
        assert_eq!(cover_pics(Kind::Flac, &std::fs::read(&p).unwrap()).unwrap().len(), 0, "the back cover stays, the covers go");
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), out);
    }

    #[test]
    fn undo_puts_back_an_empty_field_that_hid_another() {
        let dir = tempfile::tempdir().unwrap();
        // an MP3: an empty comment, and one in another language it hides
        let p = dir.path().join("song.mp3");
        let path = p.to_string_lossy().into_owned();
        raw_mp3(&p, 3, 0, &[("TIT2", 0, latin1("Song")), ("COMM", 0, b"\0eng\0".to_vec()), ("COMM", 0, b"\0XXX\0hidden".to_vec())], &[0; 64]);
        let frames = |b: &[u8]| id3_frames(split_id3(b).0).unwrap().1.into_iter().map(|f| (f.id, f.part)).collect::<Vec<_>>();
        let before = std::fs::read(&p).unwrap();
        assert_eq!(read(&path).unwrap().get("comment"), None);
        let e = write(&path, &vals(&[("comment", "new")]), None).unwrap().unwrap();
        assert_eq!(read(&path).unwrap()["comment"], ["new"]);
        undo(&e).unwrap();
        assert_eq!(read(&path).unwrap().get("comment"), None);
        assert_eq!(frames(&std::fs::read(&p).unwrap()), frames(&before));
        // a FLAC: an empty COMMENT, and a DESCRIPTION it hides
        let p = dir.path().join("song.flac");
        let path = p.to_string_lossy().into_owned();
        flac_file(&p, &["TITLE=Song", "COMMENT=", "DESCRIPTION=hidden"]);
        let e = write(&path, &vals(&[("comment", "new")]), None).unwrap().unwrap();
        undo(&e).unwrap();
        assert_eq!(read(&path).unwrap().get("comment"), None);
        let b = std::fs::read(&p).unwrap();
        let block = flac(&b).unwrap().blocks.into_iter().find(|(t, _)| *t == 4).unwrap().1.to_vec();
        assert_eq!(vorbis_raw(&block).unwrap().1, [&b"TITLE=Song"[..], b"COMMENT=", b"DESCRIPTION=hidden"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_shortcut_to_a_song_stays_a_shortcut() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("real")).unwrap();
        let real = dir.path().join("real/song.mp3");
        mp3(&real);
        let link = dir.path().join("link.mp3");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let e = write(&link.to_string_lossy(), &vals(&[("title", "New")]), None).unwrap().unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(read(&real.to_string_lossy()).unwrap()["title"], ["New"]);
        undo(&e).unwrap();
        assert!(std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(read(&real.to_string_lossy()).unwrap()["title"], ["Old Title"]);
        assert_eq!(std::fs::read_dir(dir.path().join("real")).unwrap().count(), 1, "no copy left beside it");
    }

    /// (bug-pass harness) DUBPLATE_DIFF=<file listing copies>: each gets every field changed
    /// (and, with DUBPLATE_DIFF_ART=1, a new cover); the written file is kept as <copy>.w, then
    /// the change is undone; one JSON line a song, for an outside reader to check
    #[test]
    #[ignore]
    fn differential() {
        let Ok(list) = std::env::var("DUBPLATE_DIFF") else { return };
        let app = tempfile::tempdir().unwrap();
        crate::coverart::TEST_DIR.with(|d| *d.borrow_mut() = Some(app.path().to_string_lossy().into_owned()));
        let pic = picture(640, 640, 77);
        let art = std::env::var("DUBPLATE_DIFF_ART").is_ok().then(|| Art::Set(pic.clone()));
        let want = vals(&[
            ("title", "Différent Title ✓"),
            ("artist", "Test Artist ü"),
            ("album", "Test Album"),
            ("albumartist", "Test Album Artist"),
            ("genre", "Test Genre"),
            ("year", "2021-02-03"),
            ("track", "7/12"),
            ("comment", "dubplate test ✓"),
            ("label", "Test Label"),
        ]);
        for p in std::fs::read_to_string(list).unwrap().lines().filter(|l| !l.is_empty()) {
            let before = std::fs::read(p).unwrap();
            let r = std::panic::catch_unwind(|| write(p, &want, art.as_ref()));
            let line = match r {
                Err(_) => serde_json::json!({"p": p, "r": "PANIC"}),
                Ok(Ok(Some(e))) => {
                    std::fs::copy(p, format!("{p}.w")).unwrap();
                    let u = std::panic::catch_unwind(|| undo(&e));
                    let undo = match u {
                        Err(_) => "PANIC".to_string(),
                        Ok(Ok(_)) => "ok".to_string(),
                        Ok(Err(x)) => x,
                    };
                    serde_json::json!({"p": p, "r": "ok", "undo": undo, "same_bytes": std::fs::read(p).unwrap() == before})
                }
                Ok(Ok(None)) => serde_json::json!({"p": p, "r": "same"}),
                Ok(Err(x)) => serde_json::json!({"p": p, "r": "refused", "why": x, "untouched": std::fs::read(p).unwrap() == before}),
            };
            println!("DIFF {line}");
        }
    }

    fn flac_entries(p: &std::path::Path) -> Vec<String> {
        let b = std::fs::read(p).unwrap();
        let block = flac(&b).unwrap().blocks.into_iter().find(|(t, _)| *t == 4).unwrap().1.to_vec();
        vorbis_raw(&block).unwrap().1.iter().map(|e| String::from_utf8_lossy(e).into_owned()).collect()
    }

    #[test]
    fn a_flacs_year_and_album_artist_change_under_every_name() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("song.flac");
        let path = p.to_string_lossy().into_owned();
        flac_file(&p, &["TITLE=Song", "DATE=2023-03-14", "AlbumArtist=Sam Smith", "YEAR=2023", "ALBUM ARTIST=VA", "LABEL=Nude Club", "ORGANIZATION=ASCAP"]);
        let before = std::fs::read(&p).unwrap();
        let e = write(&path, &vals(&[("year", "2024-01-02"), ("albumartist", "Various"), ("label", "New")]), None).unwrap().unwrap();
        // in place, under the names they had; YEAR the year only; a rights society under
        // ORGANIZATION isn't the label
        assert_eq!(flac_entries(&p), ["TITLE=Song", "DATE=2024-01-02", "AlbumArtist=Various", "YEAR=2024", "ALBUM ARTIST=Various", "LABEL=New", "ORGANIZATION=ASCAP"]);
        assert_eq!(e.raw.as_ref().unwrap()[KEYS], "albumartist=ALBUMARTIST+ALBUM ARTIST,label=LABEL,year=DATE+YEAR");
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), before, "put back byte for byte");
        // cleared: under every name
        let e = write(&path, &vals(&[("year", ""), ("albumartist", "")]), None).unwrap().unwrap();
        assert_eq!(flac_entries(&p), ["TITLE=Song", "LABEL=Nude Club", "ORGANIZATION=ASCAP"]);
        let now = read(&path).unwrap();
        assert!(!now.contains_key("year") && !now.contains_key("albumartist"));
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), before, "put back byte for byte");
        // a song with one of the names: that one only, as before
        flac_file(&p, &["YEAR=1999", "TITLE=Song"]);
        let e = write(&path, &vals(&[("year", "2001-05-06")]), None).unwrap().unwrap();
        assert_eq!(flac_entries(&p), ["YEAR=2001-05-06", "TITLE=Song"]);
        undo(&e).unwrap();
        assert_eq!(flac_entries(&p), ["YEAR=1999", "TITLE=Song"]);
    }

    #[test]
    fn a_label_kept_under_another_name_isnt_cleared_and_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("song.flac");
        let path = p.to_string_lossy().into_owned();
        flac_file(&p, &["LABEL=[no label]", "PUBLISHER=Chappell Roan PS/ Island"]);
        let before = std::fs::read(&p).unwrap();
        let why = write(&path, &vals(&[("label", "")]), None).unwrap_err();
        assert!(why.contains("also kept under another name") && why.contains("Chappell Roan PS/ Island"), "{why}");
        assert_eq!(std::fs::read(&p).unwrap(), before);
        assert!(!std::path::Path::new(&temp_path(&path)).exists(), "no copy left beside it");
    }

    #[test]
    fn a_change_recorded_under_one_name_still_undoes() {
        // as dubplate recorded a FLAC year change before it wrote every name: DATE only
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("song.flac");
        let path = p.to_string_lossy().into_owned();
        flac_file(&p, &["DATE=2020", "YEAR=2019"]);
        let mut packed = Vec::new();
        pack(&mut packed, b"DATE=2019");
        let raw = Raw::from([("year".to_string(), hex(&packed)), (LAYOUT.into(), "year@0".into()), (KEYS.into(), "year=DATE".into()), (BLOCKS.into(), String::new())]);
        let m = crate::changes::made(&path).unwrap();
        let e = Edit { path: path.clone(), before: vals(&[("year", "2019")]), after: vals(&[("year", "2020")]), size: m.size, mtime: m.mtime, raw: Some(raw), ..Default::default() };
        undo(&e).unwrap();
        assert_eq!(flac_entries(&p), ["DATE=2019", "YEAR=2019"]);
    }

    /// an MP3 with an ID3v2.2 tag of these frames
    fn v22_mp3(path: &std::path::Path, frames: &[(&str, Vec<u8>)], pad: usize) {
        let mut body = Vec::new();
        for (id, data) in frames {
            body.extend(id.as_bytes());
            body.extend(&(data.len() as u32).to_be_bytes()[1..]);
            body.extend(data);
        }
        body.extend(vec![0; pad]);
        let n = body.len() as u32;
        let size = [(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F];
        let mut f = [&b"ID3"[..], &[2, 0, 0], &size, &body].concat();
        for _ in 0..20 {
            let mut fr = vec![0xFF, 0xFB, 0x90, 0x64];
            fr.resize(417, 0x55);
            f.extend(fr);
        }
        std::fs::write(path, f).unwrap();
    }

    #[test]
    fn an_old_format_tag_is_made_over_and_its_undo_puts_it_back() {
        let dir = tempfile::tempdir().unwrap();
        crate::coverart::TEST_DIR.with(|d| *d.borrow_mut() = Some(dir.path().join("kept").to_string_lossy().into_owned()));
        let p = dir.path().join("song.mp3");
        let path = p.to_string_lossy().into_owned();
        let utf16 = |s: &str| [&[1u8, 0xFF, 0xFE][..], &s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>()].concat();
        let art = picture(64, 64, 30).data.clone();
        let frames = [
            ("TT2", latin1("Old")),
            ("TP1", utf16("Ärtist")),
            ("TDA", latin1("0305")),
            ("COM", b"\0eng\0hype 9".to_vec()),
            ("TXX", b"\0SERATO\0x".to_vec()),
            ("UFI", b"http://musicbrainz.org\0abc".to_vec()),
            ("PIC", [&b"\0JPG\x03\0"[..], &art].concat()),
            ("TPB", latin1("Label")),
        ];
        v22_mp3(&p, &frames, 100);
        let before = std::fs::read(&p).unwrap();
        assert_eq!(read(&path).unwrap()["title"], ["Old"]);
        let e = write(&path, &vals(&[("title", "New"), ("year", "2019")]), None).unwrap().unwrap();
        let after = std::fs::read(&p).unwrap();
        assert_eq!(after[3], 3, "now ID3v2.3");
        assert_eq!(split_id3(&after).1, split_id3(&before).1, "the sound is the same bytes");
        let (_, got, _) = id3_frames(split_id3(&after).0).unwrap();
        let ids: Vec<&str> = got.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["TIT2", "TPE1", "TYER", "COMM", "TXXX", "UFID", "APIC", "TPUB"], "in their order, the year where its TDAT was");
        for (old, new) in [("TP1", "TPE1"), ("COM", "COMM"), ("TXX", "TXXX"), ("UFI", "UFID"), ("TPB", "TPUB")] {
            let data = &frames.iter().find(|f| f.0 == old).unwrap().1;
            assert_eq!(&got.iter().find(|f| f.id == new).unwrap().whole[10..], &data[..], "{old} inside as it was");
        }
        assert_eq!(&got[6].whole[10..], &[&b"\0image/jpeg\0\x03\0"[..], &art].concat()[..]);
        let now = read(&path).unwrap();
        assert_eq!((now["title"].as_slice(), now["artist"].as_slice(), now["comment"].as_slice(), now["label"].as_slice(), now["year"].as_slice()), (&["New".to_string()][..], &["Ärtist".to_string()][..], &["hype 9".to_string()][..], &["Label".to_string()][..], &["2019".to_string()][..]));
        assert_eq!(cover_pics(Kind::Mp3, &after).unwrap().len(), 1);
        let name = e.raw.as_ref().unwrap()[V22].clone();
        assert!(e.kept().contains(&name));
        // a second change (the tag is 2.3 now): an ordinary one
        let e2 = write(&path, &vals(&[("title", "Newer")]), None).unwrap().unwrap();
        assert!(!e2.raw.as_ref().unwrap().contains_key(V22));
        undo(&e2).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), after);
        // the undo: the old tag back, byte for byte
        undo(&e).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), before);
        // its old tag gone from the kept ones: the song is left as it is
        v22_mp3(&p, &frames, 100);
        let e = write(&path, &vals(&[("title", "New")]), None).unwrap().unwrap();
        let after = std::fs::read(&p).unwrap();
        std::fs::remove_dir_all(dir.path().join("kept")).unwrap();
        assert!(undo(&e).unwrap_err().contains("isn't kept any more"));
        assert_eq!(std::fs::read(&p).unwrap(), after);
    }

    #[test]
    fn an_old_format_tag_with_a_frame_the_new_one_cant_hold_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        crate::coverart::TEST_DIR.with(|d| *d.borrow_mut() = Some(dir.path().join("kept").to_string_lossy().into_owned()));
        let p = dir.path().join("song.mp3");
        let path = p.to_string_lossy().into_owned();
        for frames in [vec![("TT2", latin1("Old")), ("CRM", b"x\0y".to_vec())], vec![("TT2", latin1("Old")), ("PIC", b"\0-->\x03\0http://x".to_vec())]] {
            v22_mp3(&p, &frames, 10);
            let before = std::fs::read(&p).unwrap();
            let why = write(&path, &vals(&[("title", "New")]), None).unwrap_err();
            assert!(why.contains("old format (2.2)"), "{why}");
            assert_eq!(std::fs::read(&p).unwrap(), before);
        }
    }
}
