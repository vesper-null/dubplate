//! Settings → Your data: everything dubplate keeps that you rely on (`paths::DATA_FILES`: your
//! settings, sets, picks, notes, the decks' MY SETTINGS, what was copied where, Recent changes), saved
//! to one file and put back from one. What dubplate can make again (the library list, the analysis, waveforms) isn't in it.

use crate::paths::{self, join};
use serde_json::{json, Map, Value};

/// what a dubplate data file says it is (and the version of its layout)
const KIND: &str = "dubplate data";
const LAYOUT: u64 = 1;

/// everything in the data folder now, as one JSON value. A file that isn't readable JSON is left
/// out and named in `unreadable` (never saved half).
pub fn bundle() -> Value {
    let (mut files, mut unreadable) = (Map::new(), Vec::new());
    for name in paths::DATA_FILES {
        let Ok(b) = std::fs::read(paths::longp(&paths::data_file(name))) else { continue };
        match serde_json::from_slice::<Value>(&b) {
            Ok(v) => {
                files.insert((*name).to_string(), v);
            }
            Err(_) => unreadable.push(*name),
        }
    }
    json!({
        "kind": KIND, "layout": LAYOUT, "version": crate::update::VERSION,
        "saved": chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        "files": files, "unreadable": unreadable,
    })
}

/// a name for the saved file: dubplate-data-2026-12-18.json
pub fn file_name() -> String {
    format!("dubplate-data-{}.json", chrono::Local::now().format("%Y-%m-%d"))
}

/// put back what a saved file holds: each of its files replaces the one dubplate has (files it
/// doesn't hold are left as they are). What's there now is kept first, in the data folder as
/// before-restore-<date>.json, so a wrong file can be undone by restoring that one (and a file
/// that couldn't be read is kept as it is, as <name>.before-restore-<date>).
/// -> the files put back
pub fn restore(saved: &Value) -> Result<Vec<String>, String> {
    if saved.get("kind").and_then(Value::as_str) != Some(KIND) {
        return Err("That file isn't one dubplate saved (Settings → Your data → Save everything to a file).".into());
    }
    if saved.get("layout").and_then(Value::as_u64).is_none_or(|l| l > LAYOUT) {
        return Err("That file was saved by a newer dubplate. Update dubplate, then restore it.".into());
    }
    let files = saved.get("files").and_then(Value::as_object).ok_or("That file holds nothing to restore.")?;
    let todo: Vec<(&str, &Value)> = paths::DATA_FILES.iter().filter_map(|n| files.get(*n).map(|v| (*n, v))).collect();
    if todo.is_empty() {
        return Err("That file holds nothing to restore.".into());
    }
    // every file is checked before any is written
    for (name, v) in &todo {
        let fine = match *name {
            "settings.json" | "picks.json" | "copied.json" => v.is_object(),
            _ => v.is_object() || v.is_array(),
        };
        if !fine {
            return Err(format!("Its {name} isn't what dubplate expects there, so nothing was restored."));
        }
    }
    let dir = paths::data_dir();
    let now = bundle();
    let date = chrono::Local::now().format("%Y-%m-%d-%H%M%S").to_string();
    let keep = join(&dir, &format!("before-restore-{date}.json"));
    let not_kept = |e: std::io::Error| format!("dubplate couldn't keep what you have now first ({e}), so nothing was restored.");
    // (private: the settings can hold keys)
    paths::write_private(&keep, now.to_string().as_bytes()).map_err(not_kept)?;
    for name in now["unreadable"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if todo.iter().any(|(n, _)| *n == name) {
            let raw = std::fs::read(paths::longp(&paths::data_file(name))).map_err(not_kept)?;
            paths::write_private(&join(&dir, &format!("{name}.before-restore-{date}")), &raw).map_err(not_kept)?;
        }
    }
    let mut done = Vec::new();
    for (name, v) in todo {
        let bytes = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
        let path = join(&dir, name);
        let r = if name == "settings.json" { paths::write_private(&path, &bytes) } else { paths::write_atomic(&path, &bytes) };
        r.map_err(|e| {
            let so_far = if done.is_empty() { String::new() } else { format!(" ({} were put back already)", done.join(", ")) };
            format!("dubplate couldn't write {name} ({e}){so_far}. What you had is in {keep}.")
        })?;
        done.push(name.to_string());
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::TEST_ENV;
    const MOVED_MARK_FOR_TESTS: &str = "moved-to-data-folder";

    #[test]
    fn saved_and_put_back_with_what_was_there_kept() {
        let _g = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path().join("app"));
        crate::discover::save_setting("music", json!("/music/a"));
        let dir = paths::data_dir();
        std::fs::write(join(&dir, "picks.json"), br#"{"a|b": {"path": "x", "how": "pick"}}"#).unwrap();
        std::fs::write(join(&dir, "my-sets.json"), b"{broken").unwrap();
        let saved = bundle();
        assert_eq!(saved["files"]["settings.json"]["music"], "/music/a");
        assert_eq!(saved["unreadable"], json!(["my-sets.json"]));
        // a round trip through text, as the page does
        let saved: Value = serde_json::from_str(&saved.to_string()).unwrap();

        crate::discover::save_setting("music", json!("/music/b"));
        std::fs::write(join(&dir, "picks.json"), b"{}").unwrap();
        let done = restore(&saved).unwrap();
        assert_eq!(done, vec!["settings.json", "picks.json"]);
        assert_eq!(crate::discover::setting_str("music").as_deref(), Some("/music/a"));
        assert!(std::fs::read_to_string(join(&dir, "picks.json")).unwrap().contains("a|b"));
        assert_eq!(std::fs::read(join(&dir, "my-sets.json")).unwrap(), b"{broken", "not in the file: left as it was");
        // what was there is kept
        let kept: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("before-restore-")).collect();
        assert_eq!(kept.len(), 1);
        let k: Value = serde_json::from_slice(&std::fs::read(kept[0].path()).unwrap()).unwrap();
        assert_eq!(k["files"]["settings.json"]["music"], "/music/b");

        // files that aren't dubplate's are refused, and nothing is written
        assert!(restore(&json!({"files": {"settings.json": {}}})).is_err());
        assert!(restore(&json!({"kind": KIND, "layout": 9, "files": {"settings.json": {}}})).unwrap_err().contains("newer"));
        assert!(restore(&json!({"kind": KIND, "layout": 1, "files": {"settings.json": {"music": "/c"}, "picks.json": [1]}})).is_err());
        assert_eq!(crate::discover::setting_str("music").as_deref(), Some("/music/a"));
        // a file that can't be read, replaced: kept as it was, beside it
        restore(&json!({"kind": KIND, "layout": 1, "files": {"my-sets.json": []}})).unwrap();
        assert_eq!(std::fs::read(join(&dir, "my-sets.json")).unwrap(), b"[]");
        let raw: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("my-sets.json.before-restore-")).collect();
        assert_eq!(raw.len(), 1);
        assert_eq!(std::fs::read(raw[0].path()).unwrap(), b"{broken");
    }

    #[test]
    fn moved_out_of_the_cache_folder_on_first_start() {
        let _g = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("app");
        std::env::set_var("LOCALAPPDATA", &base);
        let cache = join(&base.to_string_lossy(), "dubplate");
        std::fs::create_dir_all(join(&cache, "stick-backups/ABCD")).unwrap();
        std::fs::write(join(&cache, "stick-backups/ABCD/export.pdb"), b"db").unwrap();
        std::fs::write(join(&cache, "settings.json"), br#"{"music": "/m"}"#).unwrap();
        std::fs::write(join(&cache, "copied.json"), b"{}").unwrap();
        std::fs::write(join(&cache, "library-facts.json"), b"{}").unwrap();
        let data = join(&join(&base.to_string_lossy(), "data"), "dubplate");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(join(&data, "copied.json"), br#"{"/d": {}}"#).unwrap(); // already moved once
        assert_eq!(paths::data_dir(), data);
        assert_eq!(crate::discover::setting_str("music").as_deref(), Some("/m"));
        assert_eq!(paths::data_file("settings.json"), join(&data, "settings.json"));
        assert!(paths::exists(&join(&cache, "settings.json")), "the cache keeps its copy, for an older dubplate");
        assert_eq!(std::fs::read(join(&data, "stick-backups/ABCD/export.pdb")).unwrap(), b"db");
        assert_eq!(std::fs::read(join(&data, "copied.json")).unwrap(), br#"{"/d": {}}"#, "never replaced");
        assert!(!paths::exists(&join(&data, "library-facts.json")), "what can be made again stays in the cache");
        assert!(paths::exists(&join(&cache, MOVED_MARK_FOR_TESTS)));
        // a file deleted from the data folder on purpose doesn't come back from the cache
        std::fs::remove_file(join(&data, "settings.json")).unwrap();
        assert_eq!(crate::discover::setting_str("music"), None);
    }

    #[test]
    #[cfg(unix)]
    fn a_file_that_cant_be_moved_is_used_where_it_is() {
        use std::os::unix::fs::PermissionsExt;
        let _g = TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("app");
        std::env::set_var("LOCALAPPDATA", &base);
        let cache = join(&base.to_string_lossy(), "dubplate");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(join(&cache, "settings.json"), br#"{"music": "/m"}"#).unwrap();
        let data = join(&join(&base.to_string_lossy(), "data"), "dubplate");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o500)).unwrap(); // can't be written
        if std::fs::write(join(&data, "probe"), b"").is_ok() {
            return; // (run as root: everything can be written)
        }
        assert_eq!(crate::discover::setting_str("music").as_deref(), Some("/m"), "read from the cache");
        assert_eq!(paths::data_file("settings.json"), join(&cache, "settings.json"));
        assert!(!paths::exists(&join(&cache, MOVED_MARK_FOR_TESTS)), "tried again next time");
        std::fs::set_permissions(&data, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
}
