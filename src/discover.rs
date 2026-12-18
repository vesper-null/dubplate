//! Settings: dubplate's own settings file (folders, slskd, DJ apps, analysis).

use crate::paths;
use serde_json::{Map, Value};

pub fn settings_file() -> String {
    paths::data_file("settings.json")
}

/// the settings: on a computer that uses a home (a guest), its own folders, DJ apps, Soulseek
/// and updates with the home's other settings
pub fn load_settings() -> Map<String, Value> {
    let mut s = load_local();
    if let Some(shared) = crate::home::shared_settings_of(&s) {
        s.retain(|k, _| crate::home::local_key(k));
        s.extend(shared.into_iter().filter(|(k, _)| !crate::home::local_key(k)));
    }
    s
}

/// this computer's own settings file
pub fn load_local() -> Map<String, Value> {
    std::fs::read_to_string(settings_file())
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// settings are read, changed and written back as a whole: one change at a time
static SETTINGS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn save_setting(key: &str, value: Value) {
    if !crate::home::local_key(key) && crate::home::guest().is_some() {
        // saved at the home (a failure shows in Settings → Home and guests)
        let _ = crate::home::change_shared_setting(key, Some(value));
        return;
    }
    let _g = SETTINGS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = load_local();
    s.insert(key.to_string(), value);
    if let Ok(j) = serde_json::to_vec_pretty(&Value::Object(s)) {
        let _ = paths::write_private(&settings_file(), &j);
    }
}

/// a list of strings from the settings (e.g. "extra_folders")
pub fn setting_list(key: &str) -> Vec<String> {
    load_settings()
        .get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// remove a setting
pub fn remove_setting(key: &str) {
    if !crate::home::local_key(key) && crate::home::guest().is_some() {
        let _ = crate::home::change_shared_setting(key, None);
        return;
    }
    let _g = SETTINGS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = load_local();
    if s.remove(key).is_some() {
        if let Ok(j) = serde_json::to_vec_pretty(&Value::Object(s)) {
            let _ = paths::write_private(&settings_file(), &j);
        }
    }
}

pub fn setting_str(key: &str) -> Option<String> {
    load_settings()
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .filter(|s| !s.is_empty())
}

/// Versions before 1.0.0-alpha.4 looked for a music server on Windows (scanning the network and
/// asking for its address) and kept it as "server" and "share_music". dubplate no longer does
/// that: where it found the music becomes the main music folder setting, once, so that setup
/// keeps working, and the old settings go.
pub fn migrate_old_server() {
    let Some(host) = setting_str("server") else { return };
    if setting_str("music").is_none() {
        save_setting("music", Value::from(old_share(&host, setting_str("share_music").as_deref())));
    }
    remove_setting("server");
    remove_setting("share_music");
}

/// \\host\share as those versions built it ("home\Music" when no share was set)
fn old_share(host: &str, share: Option<&str>) -> String {
    let share = share.unwrap_or("home\\Music");
    format!("\\\\{}\\{}", host.trim_matches(['\\', '/', ' ']), share.trim_matches(['\\', '/']).replace('/', "\\"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_music_server_becomes_the_music_folder() {
        let _g = crate::paths::TEST_ENV
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path());
        assert_eq!(old_share("x", None), "\\\\x\\home\\Music");
        assert_eq!(old_share("\\\\x\\", Some("music/")), "\\\\x\\music");
        assert_eq!(old_share("x", Some("data/Media/Music")), "\\\\x\\data\\Media\\Music");
        migrate_old_server(); // nothing saved: nothing happens
        assert_eq!(setting_str("music"), None);
        save_setting("server", Value::from("myserver.local"));
        save_setting("share_music", Value::from("music"));
        migrate_old_server();
        assert_eq!(setting_str("music").as_deref(), Some("\\\\myserver.local\\music"));
        assert_eq!((setting_str("server"), setting_str("share_music")), (None, None));
        // a music folder chosen in Settings wins; the old settings just go
        save_setting("server", Value::from("other"));
        migrate_old_server();
        assert_eq!(setting_str("music").as_deref(), Some("\\\\myserver.local\\music"));
        assert_eq!(setting_str("server"), None);
    }
}
