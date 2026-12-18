//! Your notes on songs ("out at the second break"): typed in the Library's song panel, kept in
//! dubplate's data folder (notes.json, {song path: note}), and put on rekordbox sticks as the
//! song's comment, so the deck shows them. A copy dubplate made for a set has its original's note.

use crate::paths;
use std::collections::HashMap;

/// the longest note kept: a deck shows a line of it, and the comment field holds a few hundred
/// characters at most
pub const MAX_CHARS: usize = 200;

fn file() -> String {
    paths::data_file("notes.json")
}

fn read() -> Result<HashMap<String, String>, String> {
    match std::fs::read(paths::longp(&file())) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{} isn't readable ({e})", file())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
        Err(e) => Err(format!("Couldn't read {} ({e})", file())),
    }
}

/// every note, by the song's path as `paths::normcase` spells it; none when the file can't be read
pub fn load() -> HashMap<String, String> {
    read().unwrap_or_default()
}

/// a song's note: its own, else (a copy dubplate made for a set) the nearest of its sources'
pub fn of(notes: &HashMap<String, String>, copies: &HashMap<String, String>, path: &str) -> Option<String> {
    if notes.is_empty() {
        return None;
    }
    notes
        .get(&paths::normcase(path))
        .or_else(|| crate::copy::Ledger::sources(copies, path).iter().find_map(|src| notes.get(&paths::normcase(src))))
        .cloned()
}

/// one line, trimmed, at most MAX_CHARS characters
pub fn clean(note: &str) -> String {
    let one: String = note.split_whitespace().collect::<Vec<_>>().join(" ");
    one.chars().take(MAX_CHARS).collect()
}

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// keep (or, empty, forget) a song's note -> the note as kept
pub fn set(path: &str, note: &str) -> Result<String, String> {
    let note = clean(note);
    let _g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut all = read()?;
    let k = paths::normcase(path);
    let changed = if note.is_empty() { all.remove(&k).is_some() } else { all.insert(k, note.clone()).as_ref() != Some(&note) };
    if changed {
        let j = serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?;
        let _ = std::fs::create_dir_all(paths::longp(&paths::data_dir()));
        paths::write_atomic(&file(), &j).map_err(|e| format!("Couldn't save the note ({e})."))?;
    }
    Ok(note)
}

/// what the deck shows as the song's comment: the note first, then the comment it had
pub fn comment(note: Option<&str>, comment: &str) -> String {
    match note.map(str::trim).filter(|n| !n.is_empty()) {
        None => comment.to_string(),
        Some(n) if comment.trim().is_empty() || comment.trim() == n => n.to_string(),
        Some(n) => format!("{n} · {}", comment.trim()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_goes_before_the_comment() {
        assert_eq!(comment(Some("out at the second break"), "peak time · Hype 8"), "out at the second break · peak time · Hype 8");
        assert_eq!(comment(Some("  "), "Hype 8"), "Hype 8");
        assert_eq!(comment(None, ""), "");
        assert_eq!(comment(Some("x"), "x"), "x");
        assert_eq!(clean("  two\nlines  "), "two lines");
        assert_eq!(clean(&"a".repeat(300)).len(), MAX_CHARS);
    }
}
