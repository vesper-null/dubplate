//! The user's choices: which file is the song a list asks for. Remembered in dubplate's own folder
//! (picks.json), so a choice outlives reading the library again, loading the list again and
//! restarting, and carries over to other lists with the same song. Made in the page ("That's the
//! one", a suggestion or another version chosen) or by a Soulseek download finishing for the song;
//! every match uses them, the terminal's too. A pick whose file is gone is simply not used.

use crate::paths;
use crate::text::norm;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Pick {
    pub path: String,
    /// "pick" (chosen in the page) or "download" (downloaded from Soulseek for this song)
    #[serde(default)]
    pub how: String,
}

pub type Picks = HashMap<String, Pick>;

fn file() -> String {
    paths::join(&paths::app_dir(), "picks.json")
}

/// the song a pick is for: artist and title as read from the list, in any case or spelling of
/// punctuation. Not the album, so the choice carries over to other lists. None without both: a
/// bare title ("Intro", "Track 01") would hand the same file to every list that has one.
pub fn key(artist: &str, title: &str) -> Option<String> {
    let (a, t) = (norm(artist), norm(title));
    (!a.is_empty() && !t.is_empty()).then(|| format!("{a}|{t}"))
}

/// every pick; none when there's no file yet. An error when it can't be read (never treated as
/// empty when saving, or one bad read would lose every choice)
fn read() -> Result<Picks, String> {
    match std::fs::read(paths::longp(&file())) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{} isn't readable ({e})", file())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Picks::new()),
        Err(e) => Err(format!("Couldn't read {} ({e})", file())),
    }
}

/// for matching: a file that can't be read only means no picks are used this time
pub fn load() -> Picks {
    read().unwrap_or_default()
}

/// what was picked for this song, if anything
pub fn get(artist: &str, title: &str) -> Option<Pick> {
    load().remove(&key(artist, title)?)
}

/// read, changed and written back as a whole: one change at a time
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// remember (Some) or forget (None) the file for a song
pub fn set(artist: &str, title: &str, pick: Option<Pick>) -> Result<(), String> {
    let k = key(artist, title).ok_or("That row has no artist and title to remember the choice by.")?;
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = read()?;
    let changed = match pick {
        Some(p) => all.insert(k, p.clone()).as_ref() != Some(&p),
        None => all.remove(&k).is_some(),
    };
    if !changed {
        return Ok(());
    }
    let j = serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?;
    let _ = std::fs::create_dir_all(paths::longp(&paths::app_dir()));
    paths::write_atomic(&file(), &j).map_err(|e| format!("Couldn't save the choice ({e})."))
}
