//! Cue points and loops saved on Pioneer decks stay on the stick.
//!
//! A deck keeps the hot cues, memory cues and loops you save on it in the song's analysis files
//! on the stick (`ANLZ0000.DAT`: memory cues and hot cues A-C; `ANLZ0000.EXT`: all of them, with
//! colours and comments). rbxport's export makes the computer's cues win and writes over them
//! (#439, #522: "bringing player edits back is Import's job"), so without this the next export
//! wiped them. dubplate notes what it gave each song (`.dubplate/rekordbox-cues.json` on the
//! stick: the DJ apps' cue list, and where the song's analysis is), and before the next export
//! puts the two sides together, cue by cue:
//!
//! - a cue or loop on the stick that dubplate didn't give (a deck added or changed it) stays;
//! - one dubplate gave that's gone from the stick (a deck deleted it) stays gone, unless the DJ
//!   app has changed it since;
//! - the DJ apps' cues go on as they are now, except where a deck's takes their place (the same
//!   hot cue slot; a memory cue or loop starting within 0.1 s): the deck's win there, they're
//!   what was set up for playing;
//! - a song dubplate has no note of (a stick written before 1.0) gets the DJ apps' cues and the
//!   stick's that take no DJ app cue's place, so cues saved on a deck before this aren't lost.

use rbl_anlz::cues::ExportCue;
use rbl_anlz::{Anlz, CueEntry};
use rbl_export::SourceTrack;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// what dubplate wrote for one song (by its id on the stick)
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
struct Written {
    /// the cue lists in the stick's DAT and EXT right after the export ("" = no file): which of
    /// the two a deck changed since, when they say different things
    dat: String,
    ext: String,
    /// the DJ apps' cue list the song was given
    #[serde(default)]
    base: Vec<ExportCue>,
    /// the song's analysis folder on the stick: rbxport forgets the song's id while an export
    /// leaves it out (another playlist), and the song is still there
    #[serde(default)]
    dir: String,
}

type Record = BTreeMap<String, Written>;

fn record_file(stick: &str) -> PathBuf {
    Path::new(stick).join(".dubplate").join("rekordbox-cues.json")
}

fn read_record(stick: &str) -> Record {
    std::fs::read(record_file(stick)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn short_hash(b: &[u8]) -> String {
    sha1_smol::Sha1::from(b).digest().bytes()[..8].iter().map(|x| format!("{x:02x}")).collect()
}

/// a file's cue lists, as one hash ("" when there's no file)
fn lists_hash(a: Option<&Anlz>) -> String {
    let Some(a) = a else { return String::new() };
    let mut b = Vec::new();
    for s in a.sections.iter().filter(|s| s.is_cue_list()) {
        b.extend_from_slice(&s.tag.0);
        b.extend_from_slice(&(s.header.len() as u64).to_le_bytes());
        b.extend_from_slice(&s.header);
        b.extend_from_slice(&(s.payload.len() as u64).to_le_bytes());
        b.extend_from_slice(&s.payload);
    }
    short_hash(&b)
}

/// each song's analysis folder on the stick (from its top), by its id: rbxport's record of the
/// export, else dubplate's own note
fn analysis_dirs(stick: &str, rec: &Record) -> HashMap<u64, String> {
    let mut out: HashMap<u64, String> = rec
        .iter()
        .filter(|(_, w)| !w.dir.is_empty() && Path::new(stick).join(&w.dir).is_dir())
        .filter_map(|(k, w)| Some((k.parse().ok()?, w.dir.clone())))
        .collect();
    if let Some(m) = rbl_export::Manifest::load(Path::new(stick)) {
        out.extend(m.tracks.iter().filter(|t| t.library_id != 0 && !t.anlz_dir.is_empty()).map(|t| (t.library_id, t.anlz_dir.trim_start_matches('/').to_string())));
    }
    out
}

/// a song's DAT and EXT on the stick, read (None for a file that isn't there or can't be read)
fn read_files(stick: &str, dir: &str) -> (Option<Anlz>, Option<Anlz>) {
    let dir = Path::new(stick).join(dir);
    let read = |ext: &str| std::fs::read(dir.join(format!("ANLZ0000.{ext}"))).ok().and_then(|b| rbl_anlz::parse(&b).ok());
    (read("DAT"), read("EXT"))
}

/// a cue the deck saved, as the export writes one
fn export_cue(e: &CueEntry) -> Option<ExportCue> {
    if !matches!(e.kind, 1 | 2) {
        return None;
    }
    let kind = u8::try_from(e.library_kind()).ok().filter(|k| *k <= 17)?;
    Some(ExportCue {
        kind,
        time_ms: e.time_ms,
        loop_time_ms: (e.kind == 2 && e.loop_time_ms != u32::MAX).then_some(e.loop_time_ms),
        color_id: if e.hot_cue == 0 { e.color_id } else { 0 },
        color_code: e.library_color_table_index(),
        comment: e.comment.clone().unwrap_or_default(),
        active_loop: e.active_loop,
        ..Default::default()
    })
}

fn has_modern(a: &Anlz) -> bool {
    a.sections.iter().any(|s| s.tag.0 == *b"PCO2")
}

/// the EXT's list: its extended entries (colours, comments, every slot), with the active-loop
/// mark only the older lists carry (the DAT's, for memory loops); an EXT without extended
/// lists, its older ones
fn from_ext(ext: &Anlz, dat: Option<&Anlz>) -> Vec<ExportCue> {
    if !has_modern(ext) {
        return ext.legacy_cue_entries().iter().filter_map(export_cue).collect();
    }
    let older = ext.legacy_cue_entries().into_iter().chain(dat.map(Anlz::legacy_cue_entries).unwrap_or_default());
    let active: Vec<u32> = older.filter(|e| e.hot_cue == 0 && e.active_loop).map(|e| e.time_ms).collect();
    ext.cue_entries()
        .iter()
        .filter_map(|e| {
            let mut c = export_cue(e)?;
            if c.kind == 0 && c.loop_time_ms.is_some() && active.contains(&c.time_ms) {
                c.kind = 4;
                c.active_loop = true;
            }
            Some(c)
        })
        .collect()
}

/// the DAT's list (memory cues and hot cues A-C, changed on a deck that writes only the DAT),
/// with the colours and comments the EXT has for the same cues, and the EXT's hot cues D-P
fn from_dat(dat: &Anlz, ext: Option<&Anlz>) -> Vec<ExportCue> {
    let modern: Vec<ExportCue> = ext.filter(|e| has_modern(e)).map(|e| from_ext(e, Some(dat))).unwrap_or_default();
    let mut out: Vec<ExportCue> = dat
        .legacy_cue_entries()
        .iter()
        .filter_map(export_cue)
        .map(|c| match modern.iter().find(|m| m.kind == c.kind && m.time_ms == c.time_ms && m.loop_time_ms == c.loop_time_ms) {
            Some(m) => ExportCue { comment: m.comment.clone(), color_id: m.color_id, color_code: m.color_code, ..c },
            None => c,
        })
        .collect();
    out.extend(modern.into_iter().filter(|m| m.kind >= 5));
    out
}

/// a cue as the deck shows it: its slot (an active loop is a memory loop), where it starts and
/// a loop ends, its comment and colours
type Key = (u8, u32, Option<u32>, String, u8, u8);

fn key(c: &ExportCue) -> Key {
    (if c.kind == 4 { 0 } else { c.kind }, c.time_ms, c.loop_time_ms, c.comment.clone(), c.color_code, c.color_id)
}

fn has(list: &[ExportCue], c: &ExportCue) -> bool {
    list.iter().any(|x| key(x) == key(c))
}

fn same(a: &[ExportCue], b: &[ExportCue]) -> bool {
    let keys = |l: &[ExportCue]| {
        let mut v: Vec<Key> = l.iter().map(key).collect();
        v.sort();
        v
    };
    keys(a) == keys(b)
}

/// a DJ app's cue `n` in the place of the deck's `c`: the same hot cue slot; a memory cue or loop
/// starting within 0.1 s (an MP3 an older dubplate put a frame off, a cue nudged on the deck)
fn in_place_of(n: &ExportCue, c: &ExportCue) -> bool {
    match (n.is_memory(), c.is_memory()) {
        (false, false) => n.kind == c.kind,
        (true, true) => n.time_ms.abs_diff(c.time_ms) <= 100,
        _ => false,
    }
}

/// the stick's list for a song (which file, when the DAT and EXT say different things: the one
/// a deck changed since dubplate wrote them; else the EXT, which has every cue)
fn stick_list(dat: Option<&Anlz>, ext: Option<&Anlz>, was: Option<&Written>) -> Vec<ExportCue> {
    let (Some(d), Some(e)) = (dat, ext) else {
        return ext.map(|e| from_ext(e, None)).or_else(|| dat.map(|d| from_dat(d, None))).unwrap_or_default();
    };
    let (by_ext, by_dat) = (from_ext(e, Some(d)), from_dat(d, Some(e)));
    let dat_only = match was {
        Some(w) => lists_hash(dat) != w.dat && lists_hash(ext) == w.ext,
        // (on a stick from before, the DAT disagreeing with the EXT means a deck changed it)
        None => !same(&by_dat, &by_ext),
    };
    if dat_only {
        by_dat
    } else {
        by_ext
    }
}

/// the DJ apps' cues `new` and the stick's `on` put together (see the top of this file); `base`:
/// what dubplate gave the song last time, None when it has no note of it
fn merge(on: &[ExportCue], new: &[ExportCue], base: Option<&[ExportCue]>) -> Vec<ExportCue> {
    let (added, removed): (Vec<&ExportCue>, Vec<&ExportCue>) = match base {
        Some(b) => (on.iter().filter(|c| !has(b, c)).collect(), b.iter().filter(|c| !has(on, c)).collect()),
        None => (on.iter().filter(|c| !new.iter().any(|n| in_place_of(n, c))).collect(), Vec::new()),
    };
    let mut out: Vec<ExportCue> =
        new.iter().filter(|n| !removed.iter().any(|r| key(r) == key(n)) && !added.iter().any(|a| in_place_of(n, a))).cloned().collect();
    out.extend(added.into_iter().cloned());
    out
}

/// the cue list a song gets in place of the DJ apps', when the stick has cues a deck set
fn decide(dat: Option<&Anlz>, ext: Option<&Anlz>, was: Option<&Written>, new: &[ExportCue]) -> Option<Vec<ExportCue>> {
    if dat.is_none() && ext.is_none() {
        return None;
    }
    let out = merge(&stick_list(dat, ext, was), new, was.map(|w| w.base.as_slice()));
    (!same(&out, new)).then_some(out)
}

/// what `before` found: for each song dubplate is putting on the stick, the DJ apps' cue list;
/// how many have cues a deck set, and how many got dubplate's own
pub struct Before {
    given: HashMap<u64, Vec<ExportCue>>,
    pub kept: usize,
    pub made: usize,
}

/// whether a deck cued a song first: cues on the stick, where dubplate gave it none
fn deck_cued_first(dat: Option<&Anlz>, ext: Option<&Anlz>, was: Option<&Written>) -> bool {
    was.is_none_or(|w| w.base.is_empty()) && !stick_list(dat, ext, was).is_empty()
}

/// Before an export to a stick dubplate has locked and settled: each song already on it gets the
/// cue points and loops a deck set there along with the DJ apps'. `made` (by track) are cues
/// dubplate made for songs no DJ app has cued (crate::songmap's memory cues): they count as the
/// DJ apps' from then on, but a song a deck cued first doesn't get them. Reading only: a stick
/// whose note or analysis can't be read just gets the DJ apps' cues.
pub fn before(stick: &str, tracks: &mut [SourceTrack], made: &[Option<Vec<ExportCue>>]) -> Before {
    let rec = read_record(stick);
    let dirs = analysis_dirs(stick, &rec);
    let mut given = HashMap::new();
    let (mut kept, mut made_on) = (0, 0);
    for (i, t) in tracks.iter_mut().enumerate() {
        let files = dirs.get(&t.id).map(|dir| read_files(stick, dir));
        let (dat, ext) = files.as_ref().map_or((None, None), |(d, e)| (d.as_ref(), e.as_ref()));
        let was = rec.get(&t.id.to_string());
        if let Some(m) = made.get(i).and_then(Option::as_ref) {
            if !deck_cued_first(dat, ext, was) {
                t.cues.get_or_insert_with(Vec::new).extend(m.iter().cloned());
                made_on += 1;
            }
        }
        let new = t.cues.clone().unwrap_or_default();
        if files.is_some() {
            if let Some(on) = decide(dat, ext, was, &new) {
                t.cues = Some(on);
                kept += 1;
            }
        }
        given.insert(t.id, new);
    }
    Before { given, kept, made: made_on }
}

/// After the export: the note of what each song was given and how its cue lists now read on the
/// stick, for the next one. A note that can't be written only means the next export reads the
/// stick as one written before 1.0 (the decks' cues are still kept).
pub fn after(stick: &str, b: &Before) -> std::io::Result<()> {
    let mut rec = read_record(stick);
    // (the songs of this export by rbxport's record only: a folder from before may be gone)
    let mut dirs = analysis_dirs(stick, &Record::new());
    for (id, base) in &b.given {
        let k = id.to_string();
        match dirs.get(id) {
            Some(dir) => {
                let (dat, ext) = read_files(stick, dir);
                rec.insert(k, Written { dat: lists_hash(dat.as_ref()), ext: lists_hash(ext.as_ref()), base: base.clone(), dir: dir.clone() });
            }
            None => {
                rec.remove(&k);
            }
        }
    }
    // songs no longer on the stick go from the note too
    dirs = analysis_dirs(stick, &rec);
    rec.retain(|k, _| k.parse::<u64>().is_ok_and(|id| dirs.contains_key(&id)));
    let json = serde_json::to_vec(&rec).map_err(std::io::Error::other)?;
    rbl_core::durable::write(&record_file(stick), &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hot(slot: u8, ms: u32) -> ExportCue {
        ExportCue { kind: if slot <= 3 { slot } else { slot + 1 }, time_ms: ms, ..Default::default() }
    }
    fn memory_loop(ms: u32, end: u32) -> ExportCue {
        ExportCue { kind: 0, time_ms: ms, loop_time_ms: Some(end), comment: "drop".into(), color_id: 3, ..Default::default() }
    }
    /// a DAT and an EXT with these cue lists, as rbxport (and a deck saving them) writes them
    fn files(cues: &[ExportCue]) -> (Anlz, Anlz) {
        let make = |ext: bool| Anlz { header_extra: Vec::new(), sections: rbl_anlz::cues::sections(cues, ext) };
        (make(false), make(true))
    }
    /// dubplate's note after giving `base` and writing `on`
    fn written(on: &[ExportCue], base: &[ExportCue]) -> Written {
        let (d, e) = files(on);
        Written { dat: lists_hash(Some(&d)), ext: lists_hash(Some(&e)), base: base.to_vec(), dir: String::new() }
    }
    fn got(on: (&Anlz, &Anlz), was: Option<&Written>, new: &[ExportCue]) -> Option<Vec<ExportCue>> {
        decide(Some(on.0), Some(on.1), was, new)
    }

    #[test]
    fn a_cue_list_reads_back_as_it_was_written() {
        let cues = vec![hot(1, 1000), hot(5, 9000), memory_loop(4000, 6000), ExportCue { kind: 4, time_ms: 500, loop_time_ms: Some(700), active_loop: true, ..Default::default() }];
        let (dat, ext) = files(&cues);
        assert!(same(&from_ext(&ext, Some(&dat)), &cues), "{:?}", from_ext(&ext, Some(&dat)));
        // the DAT holds memory cues and A-C; the EXT's E comes along
        assert!(same(&from_dat(&dat, Some(&ext)), &cues), "{:?}", from_dat(&dat, Some(&ext)));
        assert!(same(&from_dat(&dat, None), &[hot(1, 1000), ExportCue { comment: String::new(), color_id: 0, ..memory_loop(4000, 6000) }, cues[3].clone()]));
    }

    #[test]
    fn deck_and_dj_app_changes_both_stay() {
        let traktor = vec![hot(1, 1000)];
        let deck = vec![hot(1, 1000), hot(2, 2000), memory_loop(4000, 6000)];
        let (d, e) = files(&traktor);
        let w = written(&traktor, &traktor);
        // nothing changed since: Traktor's go on (nothing to keep)
        assert_eq!(got((&d, &e), Some(&w), &traktor), None);
        // a deck added a hot cue and a loop: they stay
        let (d2, e2) = files(&deck);
        assert!(same(&got((&d2, &e2), Some(&w), &traktor).unwrap(), &deck));
        // ... with Traktor's own change beside them
        let traktor2 = vec![hot(1, 1500), hot(3, 3000)];
        let both = got((&d2, &e2), Some(&w), &traktor2).unwrap();
        assert!(same(&both, &[hot(1, 1500), hot(3, 3000), hot(2, 2000), memory_loop(4000, 6000)]), "{both:?}");
        // the next time (the stick as written then): the same again, and Traktor's next change goes on too
        let w2 = written(&both, &traktor2);
        let (d3, e3) = files(&both);
        assert!(same(&got((&d3, &e3), Some(&w2), &traktor2).unwrap(), &both));
        let traktor3 = vec![hot(1, 1700), hot(3, 3000)];
        assert!(same(&got((&d3, &e3), Some(&w2), &traktor3).unwrap(), &[hot(1, 1700), hot(3, 3000), hot(2, 2000), memory_loop(4000, 6000)]));
        // a hot cue moved on the deck and in Traktor: the deck's
        let (d4, e4) = files(&[hot(1, 1100)]);
        assert!(same(&got((&d4, &e4), Some(&w), &[hot(1, 1500)]).unwrap(), &[hot(1, 1100)]));
        // one deleted on the deck stays deleted while Traktor's is as it was
        let (d5, e5) = files(&[]);
        assert_eq!(got((&d5, &e5), Some(&w), &traktor), Some(Vec::new()));
        // a deck that writes only the DAT: its change is read there
        let (d6, _) = files(&[hot(1, 1000), hot(3, 3000)]);
        assert!(same(&got((&d6, &e), Some(&w), &traktor).unwrap(), &[hot(1, 1000), hot(3, 3000)]));
    }

    #[test]
    fn a_song_a_deck_cued_first_gets_no_cues_from_dubplate() {
        let (d, e) = files(&[hot(1, 1000)]);
        assert!(deck_cued_first(Some(&d), Some(&e), None));
        assert!(deck_cued_first(Some(&d), Some(&e), Some(&written(&[hot(1, 1000)], &[]))));
        // dubplate gave it cues before: the deck's go beside them
        assert!(!deck_cued_first(Some(&d), Some(&e), Some(&written(&[hot(1, 1000)], &[hot(2, 3000)]))));
        let (d0, e0) = files(&[]);
        assert!(!deck_cued_first(Some(&d0), Some(&e0), None));
        assert!(!deck_cued_first(None, None, None));
    }

    #[test]
    fn a_stick_from_before_keeps_cues_the_dj_apps_dont_have() {
        let traktor = vec![hot(1, 1000), hot(2, 2000)];
        // as dubplate wrote it (or fewer): Traktor's go on
        let (d, e) = files(&[hot(1, 1000)]);
        assert_eq!(got((&d, &e), None, &traktor), None);
        // a hot cue since moved in Traktor: Traktor's
        let (d1, e1) = files(&[hot(1, 900)]);
        assert_eq!(got((&d1, &e1), None, &traktor), None);
        // a memory cue a frame off (an MP3 an older dubplate wrote): Traktor's
        let (d2, e2) = files(&[ExportCue { time_ms: 1026, ..Default::default() }]);
        assert_eq!(got((&d2, &e2), None, &[ExportCue { time_ms: 1000, ..Default::default() }]), None);
        // a loop Traktor doesn't have: it stays, beside Traktor's
        let (d3, e3) = files(&[hot(1, 1000), memory_loop(4000, 6000)]);
        assert!(same(&got((&d3, &e3), None, &traktor).unwrap(), &[hot(1, 1000), hot(2, 2000), memory_loop(4000, 6000)]));
        // a deck that wrote only the DAT, before
        let (d4, _) = files(&[hot(1, 1000), hot(3, 3000)]);
        assert!(same(&got((&d4, &e), None, &traktor).unwrap(), &[hot(1, 1000), hot(2, 2000), hot(3, 3000)]));
        // no analysis on the stick: nothing to keep
        assert_eq!(decide(None, None, None, &traktor), None);
    }
}
