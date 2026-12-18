//! What a rekordbox stick tells a Pioneer deck about itself (Settings → Sticks → My decks):
//!
//! - the display settings in `PIONEER/DEVSETTING.DAT`: waveform colour, keys as Camelot-style
//!   numbers ("alphanumeric", 8A) or as notes (Am), the overview waveform, where the play marker
//!   sits. Chosen here, written into every rekordbox stick dubplate updates; a setting left at
//!   "as the stick has it" stays as it is on each stick.
//! - the decks' MY SETTINGS (`MYSETTING.DAT`, `MYSETTING2.DAT`, `DJMMYSETTING.DAT`): what you
//!   save on a deck to a stick (jog mode, quantize, auto cue, the mixer's settings…). dubplate
//!   keeps the newest it finds on a stick it writes to (in deck-settings.json, data folder) and
//!   puts them on sticks that have none, as rekordbox does with its own. A stick with its own
//!   keeps them.
//!
//! `DEVSETTING.DAT`'s layout and the MY SETTINGS checks are from rbxport (rbl-devices
//! settings.rs, src-tauri usb_import.rs; GPL-2.0-or-later), checked there byte for byte against
//! rekordbox 7 exports: 0x60 (LE) · "PIONEER DJ", "rekordbox", the version, 32 bytes each ·
//! 32 (LE) · a 32-byte body · CRC-16/XMODEM of the body (LE) · 2 zero bytes. Body bytes 9, 10,
//! 12 and 13 are the overview waveform, the waveform colour, the key display and the play
//! marker; every other byte of a stick's own file is kept as it is.

use crate::paths;
use serde_json::{json, Value};
use std::path::Path;

// ---------------------------------------------------------------------------- DEVSETTING.DAT

const STRINGS_LEN: usize = 0x60;
const BODY_LEN: usize = 32;
const BODY_AT: usize = 4 + STRINGS_LEN + 4;
const FILE_LEN: usize = BODY_AT + BODY_LEN + 4;
/// the version rekordbox 7.2.11 writes there, for a file dubplate makes
const VERSION: &str = "7.2.11";
/// a new file's body: rekordbox's defaults (Half, Blue, Classic, Centre) and the two bytes whose
/// meaning isn't known as rekordbox writes them
const DEFAULT_BODY: [u8; BODY_LEN] = [
    0x78, 0x56, 0x34, 0x12, 0x01, 0x00, 0x00, 0x00, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0,
];

/// the four settings: (settings key, body byte, [(value, byte)])
const FIELDS: [(&str, usize, &[(&str, u8)]); 4] = [
    ("overview", 9, &[("half", 1), ("full", 2)]),
    ("color", 10, &[("blue", 1), ("rgb", 3), ("3band", 4)]),
    ("keys", 12, &[("classic", 1), ("camelot", 2)]),
    ("position", 13, &[("center", 1), ("left", 2)]),
];

/// CRC-16/XMODEM: polynomial 0x1021, no reflection, starting at 0
fn crc16(bytes: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in bytes {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 == 0 { crc << 1 } else { (crc << 1) ^ 0x1021 };
        }
    }
    crc
}

/// a DEVSETTING.DAT dubplate can read faithfully: its body and version, else None (the wrong
/// length or layout, or a checksum that doesn't match)
fn parse_dev(b: &[u8]) -> Option<([u8; BODY_LEN], String)> {
    if b.len() != FILE_LEN || b[0..4] != [0x60, 0, 0, 0] || b[4 + STRINGS_LEN..BODY_AT] != [0x20, 0, 0, 0] {
        return None;
    }
    let body: [u8; BODY_LEN] = b[BODY_AT..BODY_AT + BODY_LEN].try_into().ok()?;
    if u16::from_le_bytes([b[BODY_AT + BODY_LEN], b[BODY_AT + BODY_LEN + 1]]) != crc16(&body) {
        return None;
    }
    let v = &b[0x44..0x64];
    let end = v.iter().position(|&c| c == 0).unwrap_or(v.len());
    Some((body, String::from_utf8_lossy(&v[..end]).into_owned()))
}

fn encode_dev(body: &[u8; BODY_LEN], version: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(FILE_LEN);
    out.extend_from_slice(&[0x60, 0, 0, 0]);
    for text in ["PIONEER DJ", "rekordbox", version] {
        let mut field = [0u8; 32];
        let t = text.as_bytes();
        let n = t.len().min(31);
        field[..n].copy_from_slice(&t[..n]);
        out.extend_from_slice(&field);
    }
    out.extend_from_slice(&[0x20, 0, 0, 0]);
    out.extend_from_slice(body);
    out.extend_from_slice(&crc16(body).to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out
}

/// the stick's DEVSETTING.DAT with the chosen settings in it: None when nothing is chosen or the
/// stick's already says so. A stick's file dubplate can't read is made again from the defaults.
pub fn dev_file(stick_file: Option<&[u8]>, chosen: &serde_json::Map<String, Value>) -> Option<Vec<u8>> {
    let wanted: Vec<(usize, u8)> = FIELDS
        .iter()
        .filter_map(|(key, at, values)| {
            let v = chosen.get(*key)?.as_str()?;
            values.iter().find(|(name, _)| *name == v).map(|(_, b)| (*at, *b))
        })
        .collect();
    if wanted.is_empty() {
        return None;
    }
    let (mut body, version) = stick_file.and_then(parse_dev).unwrap_or((DEFAULT_BODY, VERSION.to_string()));
    for (at, b) in wanted {
        body[at] = b;
    }
    let out = encode_dev(&body, &version);
    (stick_file != Some(out.as_slice())).then_some(out)
}

// ---------------------------------------------------------------------------- the settings

/// the choices (settings.json "deck_settings"): {"color", "keys", "overview", "position": a
/// value of FIELDS, absent = as the stick has it; "my_settings": false = don't carry them}
pub fn chosen() -> serde_json::Map<String, Value> {
    crate::discover::load_settings().get("deck_settings").and_then(Value::as_object).cloned().unwrap_or_default()
}

fn carry() -> bool {
    chosen().get("my_settings").and_then(Value::as_bool) != Some(false)
}

/// check what the Settings panel sent: known keys and values only ("" = as the stick has it)
pub fn check_setting(v: &Value) -> Result<Value, String> {
    let o = v.as_object().ok_or("The deck settings are a set of choices.")?;
    let mut out = serde_json::Map::new();
    for (k, val) in o {
        if k == "my_settings" {
            out.insert(k.clone(), Value::Bool(val.as_bool().ok_or("Carrying MY SETTINGS is on or off.")?));
            continue;
        }
        let (_, _, values) = FIELDS.iter().find(|(key, _, _)| key == k).ok_or_else(|| format!("Unknown deck setting: {k}."))?;
        match val.as_str() {
            Some("") => {}
            Some(s) if values.iter().any(|(name, _)| *name == s) => {
                out.insert(k.clone(), Value::from(s));
            }
            _ => return Err(format!("Unknown value for the deck setting {k}.")),
        }
    }
    Ok(Value::Object(out))
}

// ---------------------------------------------------------------------------- MY SETTINGS

/// the files a deck saves its MY SETTINGS in (rekordbox also copies djprofile.nxs, its own)
pub const MY_SETTINGS: [&str; 3] = ["MYSETTING.DAT", "MYSETTING2.DAT", "DJMMYSETTING.DAT"];

/// a MY SETTINGS file a deck or rekordbox wrote: 0x60 (LE), the strings, its length (LE) at
/// 100, the body, its CRC-16/XMODEM (DJMMYSETTING's covers the header too) and 2 zero bytes
fn my_setting_ok(name: &str, b: &[u8]) -> bool {
    if b.len() < 108 || b.len() > 4096 || b[0..4] != [0x60, 0, 0, 0] {
        return false;
    }
    let size = u32::from_le_bytes([b[100], b[101], b[102], b[103]]) as usize;
    if size + 108 != b.len() {
        return false;
    }
    let end = 104 + size;
    crc16(&b[if name == "DJMMYSETTING.DAT" { 0 } else { 104 }..end]) == u16::from_le_bytes([b[end], b[end + 1]])
}

fn store_file() -> String {
    paths::data_file("deck-settings.json")
}

/// what dubplate keeps (deck-settings.json): {name: {"hex", "from" (the stick), "at" (when it
/// was saved on the stick, seconds), "seen" (when dubplate took it)}, "known": [a hash of every
/// version it has kept]}
fn store() -> serde_json::Map<String, Value> {
    std::fs::read(paths::longp(&store_file()))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    (s.len() % 2 == 0).then_some(())?;
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

fn kept(name: &str, m: &serde_json::Map<String, Value>) -> Option<(Vec<u8>, i64)> {
    let e = m.get(name)?;
    let b = unhex(e.get("hex")?.as_str()?)?;
    my_setting_ok(name, &b).then(|| (b, e.get("at").and_then(Value::as_i64).unwrap_or(0)))
}

fn modified_secs(p: &Path) -> i64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn version_hash(name: &str, b: &[u8]) -> String {
    let mut all = name.as_bytes().to_vec();
    all.extend_from_slice(b);
    sha1_smol::Sha1::from(&all).digest().to_string()[..16].to_string()
}

/// keep the MY SETTINGS a stick has when dubplate has none, or they're a version it has never
/// kept (so not one of its own copies on another stick) saved after the one it keeps -> the names
/// taken. `label`: how the stick is named to the user.
pub fn learn(stick: &str, label: &str) -> Vec<String> {
    let root = rbl_export::export_root(Path::new(stick));
    let _g = LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut m = store();
    let mut known: Vec<Value> = m.get("known").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut took = Vec::new();
    for name in MY_SETTINGS {
        let p = root.join(name);
        let Ok(b) = std::fs::read(&p) else { continue };
        if !my_setting_ok(name, &b) {
            continue;
        }
        let (at, h) = (modified_secs(&p), version_hash(name, &b));
        let newer = match kept(name, &m) {
            None => true,
            Some((old, old_at)) => old != b && at > old_at && !known.iter().any(|k| k.as_str() == Some(h.as_str())),
        };
        if newer {
            m.insert(name.to_string(), json!({"hex": hex(&b), "from": label, "at": at, "seen": chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()}));
            known.push(Value::from(h));
            took.push(name.to_string());
        }
    }
    m.insert("known".into(), Value::Array(known));
    if !took.is_empty() {
        if let Ok(j) = serde_json::to_vec_pretty(&Value::Object(m)) {
            let _ = std::fs::create_dir_all(paths::longp(&paths::data_dir()));
            if paths::write_atomic(&store_file(), &j).is_err() {
                return Vec::new();
            }
        }
    }
    took
}

/// what goes on the stick with the export (rbxport writes them with the library, all or
/// nothing): DEVSETTING.DAT when a setting is chosen and the stick's says otherwise, and the
/// MY SETTINGS dubplate keeps that the stick has none of
pub fn for_stick(stick: &str) -> Vec<(String, Vec<u8>)> {
    let root = rbl_export::export_root(Path::new(stick));
    let mut out = Vec::new();
    let now = std::fs::read(root.join("DEVSETTING.DAT")).ok();
    if let Some(b) = dev_file(now.as_deref(), &chosen()) {
        out.push(("DEVSETTING.DAT".to_string(), b));
    }
    if carry() {
        let m = store();
        for name in MY_SETTINGS {
            if !root.join(name).exists() {
                if let Some((b, _)) = kept(name, &m) {
                    out.push((name.to_string(), b));
                }
            }
        }
    }
    out
}

/// for the Settings panel: the choices, and the MY SETTINGS dubplate keeps (which, from where)
pub fn view() -> Value {
    let m = store();
    let have: Vec<Value> = MY_SETTINGS
        .iter()
        .filter(|n| kept(n, &m).is_some())
        .map(|n| {
            let e = &m[*n];
            json!({"name": n, "from": e.get("from"), "seen": e.get("seen")})
        })
        .collect();
    json!({"chosen": chosen(), "my_settings": have})
}

/// a MY SETTINGS file as a deck writes one (header, length, body, CRC), for tests
#[cfg(test)]
pub(crate) fn sample_my_setting(name: &str, body: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8; 104];
    b[0] = 0x60;
    b[100..104].copy_from_slice(&u32::try_from(body.len()).unwrap_or(0).to_le_bytes());
    b.extend_from_slice(body);
    let crc = crc16(&b[if name == "DJMMYSETTING.DAT" { 0 } else { 104 }..]);
    b.extend_from_slice(&crc.to_le_bytes());
    b.extend_from_slice(&[0, 0]);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choose(pairs: &[(&str, &str)]) -> serde_json::Map<String, Value> {
        pairs.iter().map(|(k, v)| (k.to_string(), Value::from(*v))).collect()
    }

    #[test]
    fn deck_settings_keep_what_the_stick_had() {
        // nothing chosen: the stick's file stays as it is
        assert_eq!(dev_file(None, &choose(&[])), None);
        // a new file: rekordbox's defaults with the choices in
        let made = dev_file(None, &choose(&[("color", "rgb"), ("keys", "camelot")])).unwrap();
        assert_eq!(made.len(), 140);
        let (body, version) = parse_dev(&made).unwrap();
        assert_eq!((body[9], body[10], body[12], body[13], version.as_str()), (1, 3, 2, 1, VERSION));
        // the same choices again: no change to write
        assert_eq!(dev_file(Some(&made), &choose(&[("color", "rgb"), ("keys", "camelot")])), None);
        // a stick's own file: its unknown bytes and version stay, only the choice changes
        let mut own = DEFAULT_BODY;
        own[14] = 7;
        own[15] = 2;
        let stick = encode_dev(&own, "6.8.5");
        let next = dev_file(Some(&stick), &choose(&[("position", "left")])).unwrap();
        let (b, v) = parse_dev(&next).unwrap();
        assert_eq!((b[13], b[14], b[15], b[10], v.as_str()), (2, 7, 2, 1, "6.8.5"));
        // a damaged one (checksum off) is made again
        let mut bad = stick.clone();
        bad[BODY_AT + 20] ^= 1;
        assert!(parse_dev(&bad).is_none());
        assert_eq!(parse_dev(&dev_file(Some(&bad), &choose(&[("overview", "full")])).unwrap()).unwrap().0[9], 2);
    }

    #[test]
    fn settings_from_the_page_are_checked() {
        let ok = check_setting(&json!({"color": "3band", "keys": "", "my_settings": false})).unwrap();
        assert_eq!(ok, json!({"color": "3band", "my_settings": false}));
        assert!(check_setting(&json!({"color": "green"})).is_err());
        assert!(check_setting(&json!({"jog": "vinyl"})).is_err());
    }

    #[test]
    fn my_settings_dubplate_gave_never_come_back_as_newer() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path().join("app"));
        let put = |stick: &str, b: &[u8], secs: u64| {
            let p = tmp.path().join(stick).join("PIONEER/MYSETTING.DAT");
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b).unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)).unwrap();
        };
        let stick = |n: &str| tmp.path().join(n).to_string_lossy().into_owned();
        let (s1, s2) = (sample_my_setting("MYSETTING.DAT", &[1; 20]), sample_my_setting("MYSETTING.DAT", &[2; 20]));
        // Monday: S1 from stick A; a new stick B gets it
        put("a", &s1, 1_000);
        assert_eq!(learn(&stick("a"), "A"), ["MYSETTING.DAT"]);
        std::fs::create_dir_all(tmp.path().join("b")).unwrap();
        assert!(for_stick(&stick("b")).iter().any(|(n, b)| n == "MYSETTING.DAT" && *b == s1));
        // Tuesday: S2 saved on the deck to A; Wednesday B gets its copy of S1 (written later)
        put("a", &s2, 2_000);
        put("b", &s1, 3_000);
        assert_eq!(learn(&stick("a"), "A"), ["MYSETTING.DAT"]);
        // B's S1 is newer on the stick, but it's dubplate's own: S2 stays
        assert!(learn(&stick("b"), "B").is_empty());
        let v = view();
        assert_eq!((v["my_settings"][0]["name"].as_str(), v["my_settings"][0]["from"].as_str()), (Some("MYSETTING.DAT"), Some("A")));
        // and a stick with its own keeps them
        assert!(for_stick(&stick("b")).is_empty());
    }

    #[test]
    fn my_settings_files_are_checked() {
        for name in MY_SETTINGS {
            let f = sample_my_setting(name, &[1, 2, 3, 4, 5, 6, 7, 8]);
            assert!(my_setting_ok(name, &f), "{name}");
            let mut bad = f.clone();
            bad[106] ^= 1;
            assert!(!my_setting_ok(name, &bad), "{name}");
        }
        assert!(!my_setting_ok("MYSETTING.DAT", b"set on a player"));
        assert_eq!(unhex(&hex(&[0, 1, 254, 255])), Some(vec![0, 1, 254, 255]));
    }
}
