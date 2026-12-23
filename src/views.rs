// dubplate - copy a list of songs out of a music library
// Copyright (C) 2026 vesper-null
// SPDX-License-Identifier: AGPL-3.0-or-later
// This program is free software under the GNU Affero General Public License v3 or later; see LICENSE.

//! Saved Library views: a search, its filters, the browsing and the sort, under a name (the
//! Library's "☆ Save view", also in Ctrl+K). Kept in dubplate's data folder (views.json, a list
//! of {name, …} as the page saved them), so they're backed up, and a guest sees the home's.
//! dubplate only checks a view's name and size: what's in it is the page's.

use serde_json::{json, Value};

const FILE: &str = "views.json";
/// the longest name, the most views, the most a view holds (a search with its filters is far less)
pub const MAX_NAME: usize = 60;
const MAX_VIEWS: usize = 200;
const MAX_BYTES: usize = 4096;

fn read() -> Result<Vec<Value>, String> {
    match crate::home::read(FILE) {
        Ok(b) => serde_json::from_slice::<Vec<Value>>(&b).map_err(|e| format!("{} isn't readable ({e})", crate::paths::data_file(FILE))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("Couldn't read {} ({e})", crate::paths::data_file(FILE))),
    }
}

/// every saved view, in the order they were saved; none when the file can't be read
pub fn load() -> Vec<Value> {
    read().unwrap_or_default()
}

fn name_of(v: &Value) -> &str {
    v.get("name").and_then(Value::as_str).unwrap_or("")
}

/// a view as kept: an object with a name of one line, trimmed
fn clean(v: &Value) -> Result<Value, String> {
    let mut v = v.as_object().cloned().ok_or("That isn't a view.")?;
    let name: String = v.get("name").and_then(Value::as_str).unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err("Give the view a name.".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("A view's name can be {MAX_NAME} characters at most."));
    }
    v.insert("name".into(), json!(name));
    let v = Value::Object(v);
    if serde_json::to_vec(&v).map_or(usize::MAX, |b| b.len()) > MAX_BYTES {
        return Err("That view holds too much to keep.".into());
    }
    Ok(v)
}

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `{save: view}` keeps a view (one with its name, in any case, is replaced where it was),
/// `{forget: name}` forgets one, `{add: [views]}` keeps the ones whose names aren't taken (the
/// views this browser kept before they were kept here) -> every view
pub fn change(b: &Value) -> Result<Vec<Value>, String> {
    let _g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut all = read()?;
    let before = all.clone();
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    if let Some(v) = b.get("save") {
        let v = clean(v)?;
        match all.iter().position(|x| same(name_of(x), name_of(&v))) {
            Some(i) => all[i] = v,
            None => all.push(v),
        }
    } else if let Some(n) = b.get("forget").and_then(Value::as_str) {
        all.retain(|x| !same(name_of(x), n.trim()));
    } else if let Some(list) = b.get("add").and_then(Value::as_array) {
        for v in list.iter().filter_map(|v| clean(v).ok()) {
            if !all.iter().any(|x| same(name_of(x), name_of(&v))) {
                all.push(v);
            }
        }
    } else {
        return Err("Nothing to change.".into());
    }
    if all.len() > MAX_VIEWS {
        return Err(format!("dubplate keeps {MAX_VIEWS} views at most: forget one first."));
    }
    if all != before {
        let j = serde_json::to_vec_pretty(&all).map_err(|e| e.to_string())?;
        crate::home::write(FILE, &j).map_err(|e| {
            // (a guest whose home is a dubplate from before views were kept)
            if e.to_string().contains("isn't one of the files a guest saves") {
                "Your home runs an older dubplate, which doesn't keep saved views: update it first.".to_string()
            } else {
                format!("Couldn't save the view ({e}).")
            }
        })?;
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn views_are_kept_by_name_and_old_ones_come_in_once() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path());
        let names = |v: &[Value]| v.iter().map(|x| name_of(x).to_string()).collect::<Vec<_>>();
        assert!(load().is_empty());
        change(&json!({"save": {"name": "  Peak   time ", "q": "", "sort": "bpm"}})).unwrap();
        let all = change(&json!({"save": {"name": "Warm up", "sort": "title"}})).unwrap();
        assert_eq!(names(&all), ["Peak time", "Warm up"]);
        // the same name in another case: replaced where it was
        let all = change(&json!({"save": {"name": "peak TIME", "sort": "key"}})).unwrap();
        assert_eq!((names(&all), all[0]["sort"].as_str()), (vec!["peak TIME".to_string(), "Warm up".into()], Some("key")));
        // the browser's own views: only the names not taken
        let all = change(&json!({"add": [{"name": "Warm up", "sort": "lufs"}, {"name": "Closing"}, {"q": "no name"}]})).unwrap();
        assert_eq!((names(&all), all[1]["sort"].as_str()), (vec!["peak TIME".to_string(), "Warm up".into(), "Closing".into()], Some("title")));
        let all = change(&json!({"forget": "warm up"})).unwrap();
        assert_eq!(names(&all), ["peak TIME", "Closing"]);
        assert_eq!(names(&load()), ["peak TIME", "Closing"], "kept in the data folder");
        assert!(change(&json!({"save": {"name": " "}})).is_err());
        assert!(change(&json!({"save": {"name": "x".repeat(MAX_NAME + 1)}})).is_err());
        assert!(change(&json!({"save": {"name": "Big", "q": "x".repeat(MAX_BYTES)}})).is_err());
        std::env::remove_var("LOCALAPPDATA");
    }
}
