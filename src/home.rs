// dubplate - copy a list of songs out of a music library
// Copyright (C) 2026 vesper-null
// SPDX-License-Identifier: AGPL-3.0-or-later
// This program is free software under the GNU Affero General Public License v3 or later; see LICENSE.

//! One memory, reachable from anywhere (docs/settings.html#home-and-guests). One dubplate is the **home** (usually the
//! one in Docker on the music server): it keeps the sets, picks, notes, BPM fixes, deck settings,
//! saved Library views, Recent changes and the settings that aren't about one computer. The others are its **guests**:
//! they read and save those through the home, over the user's Cloudflare tunnel.
//!
//! Who gets in at the home: the computer it runs on; a browser logged in with the home's password
//! (set on that computer); a guest program with the key it got when it was paired (with a code
//! the home shows for 10 minutes). Cloudflare Access stands in front of the tunnel too (the
//! user's own login, and a service token for guests), but dubplate doesn't count on it: through
//! the tunnel, nothing but the login answers until one of those is shown.
//!
//! Songs travel as their place in the music folder ("dubplate-music:/Artist/Song.flac"), so
//! `D:\Music\…` on a Windows guest and `/home/you/Music/…` at the home are the same song.

use crate::paths;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// the files of the one memory: a guest reads and saves these through the home
pub const SHARED: &[&str] = &["settings.json", "my-sets.json", "sets.json", "picks.json", "changes.json", "notes.json", "deck-settings.json", "bpm-fixes.json", "views.json"];
/// the home's login, guests and logins (in the data folder, never sent to a guest)
pub const ACCESS_FILE: &str = "home-access.json";
/// how a song in the music folder travels between home and guest
const TOKEN: &str = "dubplate-music:/";
/// the guest's copy of the home's files (in its data folder)
const MIRROR: &str = "from-home";

/// settings that belong to one computer: its folders, DJ apps, Soulseek, updates, the home it
/// uses or the address it's reached at. Everything else is shared.
pub fn local_key(k: &str) -> bool {
    const LOCAL: &[&str] = &[
        "music", "extra_folders", "server", "share_music", "dj_music", "move_downloads", "slskd_url", "slskd_key", "traktor_folder", "serato_folder", "rekordbox_folder", "mixxx_folder", "virtualdj_folder", "engine_folder", "analysis_auto", "outside_on", "public_address",
    ];
    LOCAL.contains(&k) || k.starts_with("update_") || k.starts_with("home_")
}

/// the library this dubplate serves (its music folder, and the songs to match a path's case)
static LIB: OnceLock<Arc<crate::library::Library>> = OnceLock::new();

/// at start: the library, and the guest's background work (fetching the home's changes every
/// 20 seconds, sending the Traktor collection when it changes)
pub fn start(lib: Arc<crate::library::Library>) {
    let _ = LIB.set(lib);
    std::thread::spawn(|| {
        let mut n = 0u32;
        loop {
            if guest().is_some() {
                let _ = sync();
                if n % 15 == 0 {
                    let _ = send_collection(false);
                }
                n = n.wrapping_add(1);
            }
            std::thread::sleep(Duration::from_secs(20));
        }
    });
}

/// the library this dubplate serves, once the server has started
pub fn library() -> Option<&'static Arc<crate::library::Library>> {
    LIB.get()
}

/// the music folder (from Settings when the server isn't running: dubplate in a terminal)
fn music_root() -> String {
    LIB.get().map(|l| l.root()).or_else(|| crate::discover::setting_str("music").map(|m| paths::abspath(&paths::expanduser(&m)))).unwrap_or_default()
}

fn now() -> i64 {
    crate::changes::now()
}

// ------------------------------------------------------------------------------- secrets

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).expect("the system's random numbers");
    b
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    (s.len() % 2 == 0).then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect::<Option<Vec<u8>>>())?
}

/// what's kept of a key or login: its SHA-256 (the key itself is 32 random bytes)
fn digest(s: &str) -> String {
    hex(&Sha256::digest(s.as_bytes()))
}

fn hmac(key: &[u8], msg: &[&[u8]]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut i = Sha256::new();
    i.update(k.map(|b| b ^ 0x36));
    for m in msg {
        i.update(m);
    }
    let inner = i.finalize();
    let mut o = Sha256::new();
    o.update(k.map(|b| b ^ 0x5c));
    o.update(inner);
    o.finalize().into()
}

/// PBKDF2-HMAC-SHA256, one block: the password's hash
fn pbkdf2(pw: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let mut u = hmac(pw, &[salt, &1u32.to_be_bytes()]);
    let mut t = u;
    for _ in 1..rounds {
        u = hmac(pw, &[&u]);
        for (a, b) in t.iter_mut().zip(u) {
            *a ^= b;
        }
    }
    t
}

const ROUNDS: u32 = if cfg!(test) { 1000 } else { 200_000 };

// --------------------------------------------------------------------- the home's access

#[derive(Serialize, Deserialize, Default, Clone)]
struct Access {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    password: Option<Password>,
    #[serde(default)]
    guests: Vec<Guest>,
    #[serde(default)]
    logins: Vec<Login>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Password {
    salt: String,
    hash: String,
    rounds: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Guest {
    pub id: String,
    pub name: String,
    key: String,
    pub paired: i64,
    #[serde(default)]
    pub seen: i64,
    /// when it last sent its Traktor collection, and how many songs were in it
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<(i64, usize)>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Login {
    key: String,
    made: i64,
    seen: i64,
}

/// a login is forgotten after a month unused
const LOGIN_DAYS: i64 = 30;

static ACCESS_LOCK: Mutex<()> = Mutex::new(());

fn access_file() -> String {
    paths::data_file(ACCESS_FILE)
}

fn load() -> Access {
    std::fs::read(paths::longp(&access_file())).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save(a: &Access) -> Result<(), String> {
    let _ = std::fs::create_dir_all(paths::longp(&paths::data_dir()));
    let j = serde_json::to_vec_pretty(a).map_err(|e| e.to_string())?;
    paths::write_private(&access_file(), &j).map_err(|e| format!("Couldn't save it ({e})."))
}

/// wrong passwords and pairing codes: after 5 in 10 minutes, no more tries for a while
static WRONG: Mutex<Vec<(&'static str, Instant)>> = Mutex::new(Vec::new());
const WRONG_MAX: usize = 5;
const WRONG_WINDOW: Duration = Duration::from_secs(600);

fn too_many(kind: &'static str) -> Result<(), String> {
    let mut w = WRONG.lock().unwrap_or_else(PoisonError::into_inner);
    w.retain(|(_, t)| t.elapsed() < WRONG_WINDOW);
    let mine: Vec<&Instant> = w.iter().filter(|(k, _)| *k == kind).map(|(_, t)| t).collect();
    if mine.len() >= WRONG_MAX {
        let left = WRONG_WINDOW.saturating_sub(mine[0].elapsed()).as_secs() / 60 + 1;
        return Err(format!("Too many wrong tries: try again in {left} minute{}.", if left == 1 { "" } else { "s" }));
    }
    Ok(())
}

fn wrong(kind: &'static str) {
    WRONG.lock().unwrap_or_else(PoisonError::into_inner).push((kind, Instant::now()));
}

pub fn has_password() -> bool {
    load().password.is_some()
}

/// a new password (8 characters at least): every browser logged in so far is logged out
pub fn set_password(pw: &str) -> Result<(), String> {
    if pw.chars().count() < 8 {
        return Err("Use 8 characters at least.".into());
    }
    let salt = random::<16>();
    let _g = ACCESS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut a = load();
    a.password = Some(Password { salt: hex(&salt), hash: hex(&pbkdf2(pw.as_bytes(), &salt, ROUNDS)), rounds: ROUNDS });
    a.logins.clear();
    save(&a)
}

/// no more logging in from elsewhere: the password and every login go
pub fn remove_password() -> Result<(), String> {
    let _g = ACCESS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut a = load();
    a.password = None;
    a.logins.clear();
    save(&a)
}

/// log in: the new login's key, for the browser's cookie
pub fn login(pw: &str) -> Result<String, String> {
    // (counted under the lock: tries sent all at once wait their turn, so 5 is 5)
    let _g = ACCESS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    too_many("login")?;
    let mut a = load();
    let Some(p) = a.password.clone() else {
        return Err("No password is set: set one in Settings → Home and guests, on the computer dubplate runs on.".into());
    };
    let salt = unhex(&p.salt).unwrap_or_default();
    if hex(&pbkdf2(pw.as_bytes(), &salt, p.rounds.max(1))) != p.hash {
        wrong("login");
        return Err("That isn't the password.".into());
    }
    let key = hex(&random::<32>());
    let t = now();
    a.logins.retain(|l| t - l.seen < LOGIN_DAYS * 86400);
    a.logins.push(Login { key: digest(&key), made: t, seen: t });
    if a.logins.len() > 20 {
        a.logins.remove(0);
    }
    save(&a)?;
    Ok(key)
}

/// a browser's login key, still good
pub fn logged_in(key: &str) -> bool {
    if key.len() != 64 {
        return false;
    }
    let d = digest(key);
    let t = now();
    let a = load();
    let Some(l) = a.logins.iter().find(|l| l.key == d) else { return false };
    if t - l.seen >= LOGIN_DAYS * 86400 {
        return false;
    }
    if t - l.seen > 3600 {
        // used again: the month starts over (written at most once an hour)
        let _g = ACCESS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let mut a = load();
        if let Some(l) = a.logins.iter_mut().find(|l| l.key == d) {
            l.seen = t;
        }
        let _ = save(&a);
    }
    true
}

pub fn logout(key: &str) {
    let d = digest(key);
    let _g = ACCESS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut a = load();
    let n = a.logins.len();
    a.logins.retain(|l| l.key != d);
    if a.logins.len() != n {
        let _ = save(&a);
    }
}

/// the pairing code on show, when it was made and whether it's been used
static CODE: Mutex<Option<(String, Instant)>> = Mutex::new(None);
const CODE_LIFE: Duration = Duration::from_secs(600);
/// letters and digits that can't be mistaken for one another (no 0/O, 1/I/L)
const CODE_CHARS: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";

/// a new pairing code, shown at the home for 10 minutes and good for one guest
pub fn new_code() -> Result<String, String> {
    if guest().is_some() {
        return Err("This computer uses another home: pair guests there.".into());
    }
    let mut code = String::new();
    while code.len() < 8 {
        for b in random::<16>() {
            // (248 = 8 × 31: every character as likely)
            if b < 248 && code.len() < 8 {
                code.push(CODE_CHARS[b as usize % CODE_CHARS.len()] as char);
            }
        }
    }
    *CODE.lock().unwrap_or_else(PoisonError::into_inner) = Some((code.clone(), Instant::now()));
    Ok(format!("{}-{}", &code[..4], &code[4..]))
}

/// the code on show and the seconds it has left
fn code_shown() -> Option<(String, u64)> {
    let c = CODE.lock().unwrap_or_else(PoisonError::into_inner);
    c.as_ref().filter(|(_, t)| t.elapsed() < CODE_LIFE).map(|(c, t)| (format!("{}-{}", &c[..4], &c[4..]), (CODE_LIFE - t.elapsed()).as_secs()))
}

fn clean_name(n: &str) -> String {
    let n: String = n.chars().filter(|c| !c.is_control()).take(40).collect();
    let n = n.trim();
    if n.is_empty() {
        "A computer".into()
    } else {
        n.to_string()
    }
}

/// a guest pairs with the code on show: its key (only the guest ever has it)
pub fn pair(code: &str, name: &str) -> Result<String, String> {
    if guest().is_some() {
        return Err("That dubplate uses another home itself: pair with that one.".into());
    }
    let typed: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect();
    {
        let mut c = CODE.lock().unwrap_or_else(PoisonError::into_inner);
        too_many("pair")?;
        let ok = c.as_ref().is_some_and(|(want, t)| t.elapsed() < CODE_LIFE && digest(want) == digest(&typed));
        if !ok {
            wrong("pair");
            return Err("That pairing code isn't the one the home shows (or it ran out: codes last 10 minutes). Show a new one at the home: Settings → Home and guests.".into());
        }
        *c = None; // one guest per code
    }
    let key = hex(&random::<32>());
    let _g = ACCESS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut a = load();
    let t = now();
    a.guests.push(Guest { id: hex(&random::<4>()), name: clean_name(name), key: digest(&key), paired: t, seen: t, collection: None });
    save(&a)?;
    Ok(key)
}

/// the paired guest with this key
pub fn guest_by_key(key: &str) -> Option<Guest> {
    if key.len() != 64 {
        return None;
    }
    let d = digest(key);
    let g = load().guests.into_iter().find(|g| g.key == d)?;
    let t = now();
    if t - g.seen > 300 {
        let _g = ACCESS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
        let mut a = load();
        if let Some(x) = a.guests.iter_mut().find(|x| x.key == d) {
            x.seen = t;
        }
        let _ = save(&a);
    }
    Some(g)
}

/// unpaired: its key opens nothing any more, and the Traktor collection it sent goes
pub fn unpair(id: &str) -> Result<(), String> {
    let _g = ACCESS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut a = load();
    let n = a.guests.len();
    a.guests.retain(|g| g.id != id);
    if a.guests.len() == n {
        return Err("There's no such guest (already unpaired?).".into());
    }
    save(&a)?;
    let _ = std::fs::remove_file(paths::longp(&collection_path(id)));
    Ok(())
}

/// the address the home is reached at from outside (Settings), as a host name: it's let in
pub fn public_host() -> Option<String> {
    let a = crate::discover::setting_str("public_address")?;
    let a = a.trim();
    let rest = a.split_once("://").map_or(a, |x| x.1);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map_or(host, |x| x.0);
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// "https://dubplate.example.com" from what was typed ("" takes it away)
pub fn clean_address(a: &str) -> Result<Option<String>, String> {
    let a = a.trim().trim_end_matches('/');
    if a.is_empty() {
        return Ok(None);
    }
    let a = if a.contains("://") { a.to_string() } else { format!("https://{a}") };
    let rest = a.split_once("://").map(|x| x.1).unwrap_or("");
    if !(a.starts_with("https://") || a.starts_with("http://")) || rest.is_empty() || rest.contains(char::is_whitespace) {
        return Err(format!("{a} isn't a web address (like https://dubplate.example.com)."));
    }
    Ok(Some(a))
}

/// Settings → Home and guests, at the home
pub fn view() -> Value {
    let a = load();
    let t = now();
    json!({
        "password": a.password.is_some(),
        "logins": a.logins.iter().filter(|l| t - l.seen < LOGIN_DAYS * 86400).count(),
        "guests": a.guests.iter().map(|g| json!({"id": g.id, "name": g.name, "paired": g.paired, "seen": g.seen, "collection": g.collection})).collect::<Vec<_>>(),
        "code": code_shown().map(|(c, left)| json!({"code": c, "left": left})),
        "public_address": crate::discover::setting_str("public_address"),
    })
}

// ------------------------------------------------- the home's side of the one memory

/// what the home has of one shared file, as it's sent (settings: only the shared ones), and its
/// version ("" when there's none)
fn content(name: &str) -> (Option<Value>, String) {
    let Ok(b) = std::fs::read(paths::longp(&paths::data_file(name))) else { return (None, String::new()) };
    let Ok(mut v) = serde_json::from_slice::<Value>(&b) else { return (None, String::new()) };
    if name == "settings.json" {
        if let Some(m) = v.as_object_mut() {
            m.retain(|k, _| !local_key(k));
        }
    }
    let ver = hex(&Sha256::digest(serde_json::to_vec(&v).unwrap_or_default()))[..16].to_string();
    (Some(v), ver)
}

/// one memory at a time: a guest's change is checked against the version it had and written
static STORE: Mutex<()> = Mutex::new(());

/// the shared files a guest doesn't have yet (`have` = "name:version,…")
pub fn serve_data(have: &str) -> Value {
    let have: HashMap<&str, &str> = have.split(',').filter_map(|p| p.split_once(':')).collect();
    let root = music_root();
    let mut files = Map::new();
    for name in SHARED {
        let (v, ver) = content(name);
        if have.get(name).copied() != Some(ver.as_str()) {
            let mut v = v.unwrap_or(Value::Null);
            to_rel(&mut v, &root);
            files.insert((*name).to_string(), json!({"ver": ver, "data": v}));
        }
    }
    // where the home's songs are: a stick made there before keeps its songs' ids by those paths
    json!({"files": files, "root": root})
}

/// a guest saves one shared file: written when the home's copy is still the one the guest had
/// (`base`); otherwise the home's copy goes back to it and nothing is written
pub fn store(name: &str, base: &str, mut data: Value) -> Value {
    if !SHARED.contains(&name) {
        return json!({"error": format!("{name} isn't one of the files a guest saves.")});
    }
    if !(data.is_object() || data.is_array()) {
        return json!({"error": "That isn't something dubplate saved."});
    }
    let root = music_root();
    let _g = STORE.lock().unwrap_or_else(PoisonError::into_inner);
    let (cur, ver) = content(name);
    if ver != base {
        let mut c = cur.unwrap_or(Value::Null);
        to_rel(&mut c, &root);
        return json!({"error": "changed meanwhile", "conflict": true, "ver": ver, "data": c});
    }
    let mut case = home_case();
    from_rel(&mut data, &root, &mut |p, _| case(p));
    let f = paths::data_file(name);
    let r = if name == "settings.json" {
        // the home's own folders, Soulseek and updates stay as they are
        let mut s = crate::discover::load_local();
        s.retain(|k, _| local_key(k));
        for (k, v) in data.as_object().cloned().unwrap_or_default() {
            if !local_key(&k) {
                s.insert(k, v);
            }
        }
        paths::write_private(&f, &serde_json::to_vec_pretty(&Value::Object(s)).unwrap_or_default())
    } else {
        let _ = std::fs::create_dir_all(paths::longp(&paths::data_dir()));
        paths::write_atomic(&f, &serde_json::to_vec(&data).unwrap_or_default())
    };
    if let Err(e) = r {
        return json!({"error": format!("The home couldn't save it ({e}).")});
    }
    json!({"ver": content(name).1})
}

/// at the home, a song path from a guest in the case the home has it: a Windows guest keeps
/// some paths in lower case ("d:\music\artist\song.flac" is how it looks songs up)
fn home_case() -> impl FnMut(String) -> String {
    let mut by_lower: Option<HashMap<String, String>> = None;
    move |p: String| {
        if paths::exists(&p) {
            return p;
        }
        let m = by_lower.get_or_insert_with(|| {
            let mut m = HashMap::new();
            if let Some(l) = LIB.get() {
                l.each(|t| {
                    m.insert(t.path.to_lowercase(), t.path.clone());
                });
            }
            m
        });
        m.get(&p.to_lowercase()).cloned().unwrap_or(p)
    }
}

/// where a guest's Traktor collection is kept at the home
fn collection_path(id: &str) -> String {
    paths::join(&paths::join(&paths::data_dir(), "guest-collections"), &format!("{id}.nml"))
}

/// a guest sends its Traktor collection: the home reads its cues, grids and playlists from it
/// (when the home has no Traktor of its own). Songs are matched by name and size, as always.
pub fn take_collection(g: &Guest, body: &[u8]) -> Value {
    let head = String::from_utf8_lossy(&body[..body.len().min(4096)]).to_string();
    if !head.contains("<NML") {
        return json!({"error": "That isn't a Traktor collection (collection.nml)."});
    }
    let f = collection_path(&g.id);
    let tmp = format!("{f}.new");
    let _ = std::fs::create_dir_all(paths::longp(&paths::join(&paths::data_dir(), "guest-collections")));
    if let Err(e) = paths::write_atomic(&tmp, body) {
        return json!({"error": format!("The home couldn't keep it ({e}).")});
    }
    let n = match crate::traktor::Collection::load(&tmp) {
        Ok(c) => c.len(),
        Err(e) => {
            let _ = std::fs::remove_file(paths::longp(&tmp));
            return json!({"error": format!("The home couldn't read it: {e}")});
        }
    };
    if let Err(e) = std::fs::rename(paths::longp(&tmp), paths::longp(&f)) {
        return json!({"error": format!("The home couldn't keep it ({e}).")});
    }
    let _g = ACCESS_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut a = load();
    if let Some(x) = a.guests.iter_mut().find(|x| x.id == g.id) {
        x.collection = Some((now(), n));
    }
    let _ = save(&a);
    json!({"songs": n})
}

/// the Traktor collection a guest sent most recently, for a home without Traktor
pub fn guest_collection() -> Option<String> {
    let mut sent: Vec<(i64, String)> = load().guests.iter().filter_map(|g| g.collection.map(|c| (c.0, collection_path(&g.id)))).filter(|(_, f)| paths::isfile(f)).collect();
    sent.sort();
    sent.pop().map(|x| x.1)
}

// ------------------------------------------------------- songs relative to the music folder

/// `s` inside `root` ("D:\Music\A\b.flac" in "D:\Music"): "A/b.flac"
fn rel_of(s: &str, root: &str) -> Option<String> {
    let root = root.trim_end_matches(['/', '\\']);
    if root.is_empty() || s.len() <= root.len() + 1 || !s.is_char_boundary(root.len()) {
        return None;
    }
    let (head, rest) = s.split_at(root.len());
    if paths::normcase(head) != paths::normcase(root) || !rest.starts_with(['/', '\\']) {
        return None;
    }
    Some(rest[1..].replace('\\', "/"))
}

/// every path inside `root`, in the file's strings and keys, as its place in the music folder
pub fn to_rel(v: &mut Value, root: &str) {
    walk(v, &mut |s, _| rel_of(s, root).map(|r| format!("{TOKEN}{r}")));
}

/// every place in the music folder as a path inside `root`; `fix` turns the joined path into the
/// one to keep (a key or not)
fn from_rel(v: &mut Value, root: &str, fix: &mut dyn FnMut(String, bool) -> String) {
    let root = root.trim_end_matches(['/', '\\']);
    if root.is_empty() {
        return;
    }
    walk(v, &mut |s, key| {
        let rel = clean_rel(s.strip_prefix(TOKEN)?)?;
        let p = paths::join(root, &rel.replace('/', &paths::SEP.to_string()));
        // (still inside it: "dubplate-music://etc/x" or "dubplate-music:/C:/x" would join as a
        // path of its own)
        rel_of(&p, root)?;
        Some(fix(p, key))
    });
}

/// a place in the music folder as it travels ("A/b.flac"), when it stays inside the folder:
/// no "..", and not a path of its own ("/etc/x", "C:/x", "//server/x")
fn clean_rel(rel: &str) -> Option<String> {
    let rel = rel.replace('\\', "/");
    let b = rel.as_bytes();
    let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && b.get(2).is_none_or(|c| *c == b'/');
    (!rel.is_empty() && !rel.starts_with('/') && !drive && !rel.split('/').any(|p| p == "..")).then_some(rel)
}

fn walk(v: &mut Value, f: &mut dyn FnMut(&str, bool) -> Option<String>) {
    match v {
        Value::String(s) => {
            if let Some(n) = f(s, false) {
                *s = n;
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| walk(x, f)),
        Value::Object(m) => {
            for (k, mut x) in std::mem::take(m) {
                walk(&mut x, f);
                let k = f(&k, true).unwrap_or(k);
                m.insert(k, x);
            }
        }
        _ => {}
    }
}

/// a song as every computer knows it: its place in the music folder ("dubplate-music:/A/b.flac"),
/// when it's in it (a guest without the song may have only that)
pub fn song_token(path: &str) -> Option<String> {
    if let Some(rel) = path.strip_prefix(TOKEN) {
        return clean_rel(rel).map(|rel| format!("{TOKEN}{rel}"));
    }
    rel_of(path, &music_root()).map(|r| format!("{TOKEN}{r}"))
}

/// what a stick knows a song by (its id comes from it): its place in the music folder, the same
/// on every computer; a song outside the music folder by its path
pub fn song_key(path: &str) -> String {
    song_token(path).unwrap_or_else(|| path.to_string())
}

/// what a stick made before knew the song by (`song_key`): its path at the home, where it was made
pub fn older_keys(key: &str) -> Vec<String> {
    let Some(rel) = key.strip_prefix(TOKEN) else { return Vec::new() };
    let mut roots = vec![music_root()];
    roots.extend(versions().get(HOME_ROOT).cloned());
    let mut v: Vec<String> = Vec::new();
    for r in roots.iter().filter(|r| !r.is_empty()) {
        let sep = if r.contains('\\') && !r.contains('/') { "\\" } else { "/" };
        v.push(format!("{}{sep}{}", r.trim_end_matches(['/', '\\']), rel.replace('/', sep)));
    }
    v
}

/// at the home: the file a song's place in the music folder names, as the home has it
pub fn home_path(token: &str) -> Option<String> {
    token.strip_prefix(TOKEN)?;
    let mut v = Value::String(token.to_string());
    let mut case = home_case();
    from_rel(&mut v, &music_root(), &mut |p, _| case(p));
    v.as_str().filter(|p| !p.starts_with(TOKEN)).map(String::from)
}

// --------------------------------------------------------------------------- the guest

/// in the guest's versions.json: the home's music folder (not a file)
const HOME_ROOT: &str = "home-music-folder";

/// the home this computer uses (Settings → Home and guests)
#[derive(Clone)]
pub struct Home {
    pub url: String,
    id: String,
    secret: String,
    key: String,
}

fn guest_in(s: &Map<String, Value>) -> Option<Home> {
    let g = |k: &str| s.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let h = Home { url: g("home_url"), id: g("home_access_id"), secret: g("home_access_secret"), key: g("home_key") };
    (!h.url.is_empty() && !h.key.is_empty()).then_some(h)
}

/// the home, when this computer is a guest
pub fn guest() -> Option<Home> {
    guest_in(&crate::discover::load_local())
}

fn mirror_file(name: &str) -> String {
    paths::join(&paths::join(&paths::data_dir(), MIRROR), name)
}

fn versions() -> HashMap<String, String> {
    std::fs::read(paths::longp(&mirror_file("versions.json"))).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_versions(v: &HashMap<String, String>) {
    let _ = paths::write_atomic(&mirror_file("versions.json"), &serde_json::to_vec(v).unwrap_or_default());
}

/// one of dubplate's own files: on a guest, the home's (its last copy of it)
pub fn read(name: &str) -> std::io::Result<Vec<u8>> {
    let f = if SHARED.contains(&name) && guest().is_some() { mirror_file(name) } else { paths::data_file(name) };
    std::fs::read(paths::longp(&f))
}

pub fn read_string(name: &str) -> std::io::Result<String> {
    String::from_utf8(read(name)?).map_err(std::io::Error::other)
}

/// save one of dubplate's own files: on a guest, at the home; while the home can't be reached,
/// here, and at the home when it's back (see `flush`)
pub fn write(name: &str, data: &[u8]) -> std::io::Result<()> {
    if SHARED.contains(&name) {
        if let Some(h) = guest() {
            return save_shared(&h, name, data);
        }
    }
    let _ = std::fs::create_dir_all(paths::longp(&paths::data_dir()));
    let f = paths::data_file(name);
    if name == "settings.json" {
        paths::write_private(&f, data)
    } else {
        paths::write_atomic(&f, data)
    }
}

/// on a guest: the shared settings (the home's)
pub fn shared_settings() -> Option<Map<String, Value>> {
    shared_settings_of(&crate::discover::load_local())
}

/// the same, with this computer's own settings already read
pub fn shared_settings_of(local: &Map<String, Value>) -> Option<Map<String, Value>> {
    guest_in(local)?;
    Some(std::fs::read(paths::longp(&mirror_file("settings.json"))).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).and_then(|v| v.as_object().cloned()).unwrap_or_default())
}

/// the guest's mirror: one change or fetch at a time
static MIRROR_LOCK: Mutex<()> = Mutex::new(());

/// what the guest last heard from the home: when, and what went wrong since
#[derive(Default, Clone)]
struct Status {
    reached: i64,
    error: Option<String>,
    sent: Option<(i64, usize)>,
    /// since when the home can't be reached (0: it can): changes are kept here meanwhile
    away: i64,
    /// what was done with changes made while it was away that the home had changed too
    merged: Vec<(i64, String)>,
}

static STATUS: Mutex<Status> = Mutex::new(Status { reached: 0, error: None, sent: None, away: 0, merged: Vec::new() });

fn status() -> std::sync::MutexGuard<'static, Status> {
    STATUS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn status_after<T>(r: &Result<T, String>) {
    let mut s = status();
    match r {
        Ok(_) => {
            s.reached = now();
            s.error = None;
            s.away = 0;
        }
        Err(e) => s.error = Some(e.clone()),
    }
}

fn reached() {
    let mut s = status();
    s.reached = now();
    s.away = 0;
}

fn went_away(why: &str) {
    let mut s = status();
    s.error = Some(why.to_string());
    if s.away == 0 {
        s.away = now();
    }
}

/// the home can't be reached right now (it couldn't be, the last time it was asked)
pub fn away() -> bool {
    status().away != 0
}

/// `timeout` 0: no limit on the whole request (a song coming from the home), only on each wait
fn agent(timeout: u64) -> ureq::Agent {
    let b = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).redirects(0);
    if timeout == 0 { b.timeout_read(Duration::from_secs(120)) } else { b.timeout(Duration::from_secs(timeout)) }.build()
}

/// why the home couldn't be asked; `away`: it can't be reached at all (not running, the tunnel
/// or the network down), as opposed to answering something dubplate can't use
pub struct Fail {
    pub msg: String,
    pub away: bool,
}

/// ask the home: its answer (dubplate's own errors included), or why it couldn't be asked
fn call(h: &Home, method: &str, path: &str, body: Option<Body>) -> Result<Value, String> {
    ask(h, method, path, body).map_err(|f| f.msg)
}

/// a request to the home, with the guest's credentials
pub(crate) fn request(h: &Home, method: &str, path: &str, timeout: u64) -> ureq::Request {
    let mut r = agent(timeout).request(method, &format!("{}{path}", h.url)).set("User-Agent", &format!("dubplate/{}", crate::update::VERSION));
    if !h.id.is_empty() {
        r = r.set("CF-Access-Client-Id", &h.id).set("CF-Access-Client-Secret", &h.secret);
    }
    if !h.key.is_empty() {
        r = r.set("X-Dubplate-Key", &h.key);
    }
    r
}

/// what went wrong with a request to the home, said as the guest says it (`Ok`: one of
/// dubplate's own errors, which the home answers as JSON)
pub(crate) fn failed(e: ureq::Error) -> Result<Value, Fail> {
    match e {
        ureq::Error::Status(code, x) => {
            if (300..400).contains(&code) {
                return Err(Fail { msg: "Cloudflare Access turned dubplate away: check the service token's ID and secret, and that the Access application lets it in (a Service Auth rule).".into(), away: false });
            }
            match x.into_json::<Value>() {
                Ok(v) if v.get("error").is_some() => Ok(v),
                // Cloudflare's "the origin is down" pages: the home isn't running, or the tunnel
                // (524: it answers, but took longer than Cloudflare waits)
                _ if code == 524 => Err(Fail { msg: format!("{SLOW} (Cloudflare stopped waiting)"), away: false }),
                _ => Err(Fail { msg: format!("the home's address answered {code}{}", if code == 502 || code == 530 { " (is the home running, and the tunnel up?)" } else { "" }), away: matches!(code, 502..=504 | 520..=530) }),
            }
        }
        // reached, but its answer took too long (a song being analysed there)
        ureq::Error::Transport(t) if t.kind() == ureq::ErrorKind::Io && t.to_string().contains("timed out") => Err(Fail { msg: SLOW.into(), away: false }),
        e => Err(Fail { msg: format!("the home's address can't be reached ({})", e.to_string().split(": ").last().unwrap_or("no answer")), away: true }),
    }
}

/// (never the address itself in a message: it ends up in problem reports)
const NOT_DUBPLATE: &str = "the home's address answered with something that isn't dubplate (a Cloudflare page? check the address and the service token)";

/// a request the home took, that took longer than the guest waits
pub(crate) const SLOW: &str = "the home took too long to answer";

fn ask(h: &Home, method: &str, path: &str, body: Option<Body>) -> Result<Value, Fail> {
    let r = request(h, method, path, if matches!(body, Some(Body::Raw(_))) { 600 } else { 60 });
    let res = match body {
        None => r.call(),
        Some(Body::Json(v)) => r.send_json(v),
        Some(Body::Raw(b)) => r.set("Content-Type", "application/xml").send_bytes(&b),
    };
    let resp = match res {
        Ok(x) => x,
        Err(e) => return failed(e),
    };
    resp.into_json::<Value>().map_err(|_| Fail { msg: NOT_DUBPLATE.into(), away: false })
}

/// ask the home (JSON in, JSON out), dubplate's own errors as errors; `timeout` 0: wait as
/// long as the home keeps sending
pub(crate) fn ask_json(h: &Home, path: &str, body: Value, timeout: u64) -> Result<Value, Fail> {
    let v = match request(h, "POST", path, timeout).send_json(body) {
        Ok(r) => r.into_json::<Value>().map_err(|_| Fail { msg: NOT_DUBPLATE.into(), away: false }),
        Err(e) => failed(e),
    };
    let v = v.and_then(|v| match home_error(&v) {
        Some(msg) => Err(Fail { msg, away: false }),
        None => Ok(v),
    });
    match &v {
        Ok(_) => reached(),
        Err(f) if f.away => went_away(&f.msg),
        Err(_) => {}
    }
    v
}

enum Body {
    Json(Value),
    Raw(Vec<u8>),
}

/// dubplate's errors from the home, said as the guest says them
pub(crate) fn home_error(v: &Value) -> Option<String> {
    let e = v.get("error")?.as_str().unwrap_or("it went wrong");
    Some(if v.get("unpaired").is_some() { "The home doesn't know this computer any more (it was unpaired there): pair it again.".into() } else { format!("The home says: {e}") })
}

/// keep the home's copy of each file it sent
fn apply(files: &Map<String, Value>, vers: &mut HashMap<String, String>) -> Result<usize, String> {
    let root = music_root();
    let _ = std::fs::create_dir_all(paths::longp(&paths::join(&paths::data_dir(), MIRROR)));
    let mut n = 0;
    for (name, f) in files {
        if !SHARED.contains(&name.as_str()) {
            continue;
        }
        let ver = f.get("ver").and_then(Value::as_str).unwrap_or("").to_string();
        let mut data = f.get("data").cloned().unwrap_or(Value::Null);
        let file = mirror_file(name);
        if data.is_null() {
            let _ = std::fs::remove_file(paths::longp(&file));
        } else {
            // a key is how the guest looks a song up (in lower case on Windows)
            guest_form(&mut data, &root);
            paths::write_private(&file, &serde_json::to_vec(&data).unwrap_or_default()).map_err(|e| format!("Couldn't keep the home's {name} ({e})."))?;
        }
        vers.insert(name.clone(), ver);
        n += 1;
    }
    Ok(n)
}

/// send what was changed here while the home was away, then fetch what changed at the home
/// since the last time: how many files came
pub fn sync() -> Result<usize, String> {
    let Some(h) = guest() else { return Ok(0) };
    let _g = MIRROR_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut vers = versions();
    let mut errors = Vec::new();
    let r = flush(&h, &mut vers, &mut errors).and_then(|()| {
        let have: Vec<String> = SHARED.iter().map(|n| format!("{n}:{}", vers.get(*n).map_or("", String::as_str))).collect();
        let v = ask(&h, "GET", &format!("/api/home/data?have={}", have.join(",")), None)?;
        if let Some(msg) = home_error(&v) {
            return Err(Fail { msg, away: false });
        }
        // a file with changes that didn't reach the home yet keeps them
        let waiting = pending();
        let mut files = v.get("files").and_then(Value::as_object).cloned().unwrap_or_default();
        files.retain(|k, _| !waiting.contains_key(k));
        if let Some(r) = v.get("root").and_then(Value::as_str).filter(|r| !r.is_empty()) {
            vers.insert(HOME_ROOT.into(), r.to_string());
        }
        apply(&files, &mut vers).map_err(|msg| Fail { msg, away: false })
    });
    if r.is_ok() {
        save_versions(&vers);
    }
    match &r {
        Ok(_) if !errors.is_empty() => {
            reached();
            status().error = Some(format!("Changes made while the home was away weren't taken: {}", errors.join("; ")));
        }
        Ok(_) => status_after(&Ok::<(), String>(())),
        Err(f) if f.away => went_away(&f.msg),
        Err(f) => status().error = Some(f.msg.clone()),
    }
    r.map_err(|f| f.msg)
}

/// a guest saves a shared file: at the home, or here while the home can't be reached
fn save_shared(h: &Home, name: &str, data: &[u8]) -> std::io::Result<()> {
    let v: Value = serde_json::from_slice(data).map_err(std::io::Error::other)?;
    // a file with changes still waiting for the home is changed here too (they go together)
    if !away() && !pending().contains_key(name) {
        match put(h, name, &v) {
            Ok(()) => return Ok(()),
            Err(f) if !f.away => return Err(std::io::Error::other(format!("not saved at the home: {}", f.msg))),
            Err(_) => {}
        }
    }
    keep_here(name, data)?;
    if !away() {
        // the home answers again: send it now rather than at the next fetch
        std::thread::spawn(|| {
            let _ = sync();
        });
    }
    Ok(())
}

fn put(h: &Home, name: &str, v: &Value) -> Result<(), Fail> {
    let _g = MIRROR_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut vers = versions();
    let base_ver = vers.get(name).cloned().unwrap_or_default();
    let r = send(h, name, v, &base_ver, &mirror_value(name), &mut vers, false);
    match &r {
        Ok(()) => status_after(&Ok::<(), String>(())),
        Err(f) if f.away => went_away(&f.msg),
        Err(f) => status().error = Some(f.msg.clone()),
    }
    r
}

/// what the guest keeps of one of the home's files (null: nothing)
fn mirror_value(name: &str) -> Value {
    std::fs::read(paths::longp(&mirror_file(name))).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

/// a file from the home as the guest keeps it: songs inside its own music folder, and a song's
/// key as the guest looks it up (in lower case on Windows)
fn guest_form(v: &mut Value, root: &str) {
    from_rel(v, root, &mut |p, key| if key { paths::normcase(&p) } else { p });
}

/// Send a file changed here to the home. `base_ver` and `base` are the home's copy it was
/// changed from. When the home's copy changed meanwhile too, both changes are kept (`merge`) and
/// that is sent instead. What the guest keeps afterwards is what the home has.
fn send(h: &Home, name: &str, ours: &Value, base_ver: &str, base: &Value, vers: &mut HashMap<String, String>, away_change: bool) -> Result<(), Fail> {
    let root = music_root();
    let post = |data: &Value, base: &str| -> Result<Value, Fail> {
        let mut sent = data.clone();
        to_rel(&mut sent, &root);
        let a = ask(h, "POST", "/api/home/data", Some(Body::Json(json!({"name": name, "base": base, "data": sent}))))?;
        match home_error(&a) {
            Some(e) if a.get("conflict").is_none() => Err(Fail { msg: e, away: false }),
            _ => Ok(a),
        }
    };
    let mut a = post(ours, base_ver)?;
    let mut kept = ours.clone();
    if a.get("conflict").is_some() {
        let mut theirs = a.get("data").cloned().unwrap_or(Value::Null);
        guest_form(&mut theirs, &root);
        let (merged, said) = merge(name, base, ours, &theirs, &my_name());
        let ver = a.get("ver").and_then(Value::as_str).unwrap_or("").to_string();
        // a save made now that crosses a change of the same thing on another computer: the
        // home's is kept, and you do it again (only changes made while the home was away are
        // kept twice)
        if !away_change && !said.is_empty() {
            let _ = paths::write_private(&mirror_file(name), &serde_json::to_vec(&theirs).unwrap_or_default());
            vers.insert(name.to_string(), ver);
            save_versions(vers);
            return Err(Fail { msg: "the home had a newer copy (changed on another computer meanwhile). dubplate has that one now: do it again".into(), away: false });
        }
        a = if merged == theirs { json!({ "ver": ver }) } else { post(&merged, &ver)? };
        if a.get("conflict").is_some() {
            return Err(Fail { msg: "the home's copy changed again while dubplate was sending this; it tries again in a moment".into(), away: false });
        }
        kept = merged;
        let mut s = status();
        s.merged.extend(said.into_iter().map(|m| (now(), m)));
        let n = s.merged.len();
        s.merged.drain(..n.saturating_sub(10));
    }
    let _ = std::fs::create_dir_all(paths::longp(&paths::join(&paths::data_dir(), MIRROR)));
    paths::write_private(&mirror_file(name), &serde_json::to_vec(&kept).unwrap_or_default()).map_err(|e| Fail { msg: e.to_string(), away: false })?;
    vers.insert(name.to_string(), a.get("ver").and_then(Value::as_str).unwrap_or("").to_string());
    save_versions(vers);
    Ok(())
}

// ------------------------------------------------ changes made while the home was away

/// files changed here while the home couldn't be reached: {name: the version of the home's copy
/// they were changed from}. That copy is kept beside them (`base_file`) until they're sent.
fn pending() -> HashMap<String, String> {
    std::fs::read(paths::longp(&mirror_file("waiting.json"))).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn save_pending(p: &HashMap<String, String>) -> std::io::Result<()> {
    paths::write_atomic(&mirror_file("waiting.json"), &serde_json::to_vec(p).unwrap_or_default())
}

fn base_file(name: &str) -> String {
    mirror_file(&format!("before-{name}"))
}

/// keep a change here, for the home when it's back
fn keep_here(name: &str, data: &[u8]) -> std::io::Result<()> {
    let _g = MIRROR_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    std::fs::create_dir_all(paths::longp(&paths::join(&paths::data_dir(), MIRROR)))?;
    let mut p = pending();
    if !p.contains_key(name) {
        // the home's copy this is a change of: what changed where is told from it later
        let before = std::fs::read(paths::longp(&mirror_file(name))).unwrap_or_else(|_| b"null".to_vec());
        paths::write_private(&base_file(name), &before)?;
        p.insert(name.to_string(), versions().get(name).cloned().unwrap_or_default());
        save_pending(&p)?;
    }
    paths::write_private(&mirror_file(name), data)
}

/// send the changes made while the home was away (with MIRROR_LOCK held). Stops at the first
/// that finds it still away; what the home turned down stays here, said in `errors`.
fn flush(h: &Home, vers: &mut HashMap<String, String>, errors: &mut Vec<String>) -> Result<(), Fail> {
    let mut p = pending();
    let names: Vec<String> = p.keys().cloned().collect();
    for name in names {
        let base: Value = std::fs::read(paths::longp(&base_file(&name))).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        let ours = mirror_value(&name);
        match send(h, &name, &ours, &p[&name], &base, vers, true) {
            Ok(()) => {}
            Err(f) if f.away => return Err(f),
            // the home's copy changed again meanwhile: the next fetch tries again
            Err(f) if f.msg.contains("changed again") => continue,
            // turned down: kept aside, and this computer takes the home's copy again
            Err(f) => {
                let aside = paths::join(&paths::data_dir(), &format!("not-taken-{}-{}", now(), name));
                let _ = paths::write_private(&aside, &serde_json::to_vec(&ours).unwrap_or_default());
                errors.push(format!("{}: {} (what was changed here is kept in {aside})", what_file(&name), f.msg));
                vers.remove(&name);
                save_versions(vers);
            }
        }
        p.remove(&name);
        save_pending(&p).map_err(|e| Fail { msg: e.to_string(), away: false })?;
        let _ = std::fs::remove_file(paths::longp(&base_file(&name)));
    }
    Ok(())
}

/// a shared file as the user knows it
fn what_file(name: &str) -> &'static str {
    match name {
        "my-sets.json" => "Your sets",
        "sets.json" => "sets copied",
        "picks.json" => "picks",
        "changes.json" => "Recent changes",
        "notes.json" => "notes on songs",
        "deck-settings.json" => "deck settings",
        "bpm-fixes.json" => "BPM fixes",
        "views.json" => "saved views",
        _ => "settings",
    }
}

/// The changes made here and the changes made at the home to one file, both kept. `base` is
/// the home's copy both started from. A part changed on one side takes that side's change. A
/// set built in Set changed on both sides is kept twice, this computer's under a name that says
/// so; anything else changed on both sides keeps the home's, and that is said too. Never merged
/// silently: what's said comes back with it.
pub(crate) fn merge(name: &str, base: &Value, ours: &Value, theirs: &Value, here: &str) -> (Value, Vec<String>) {
    let field = match name {
        "my-sets.json" | "changes.json" => Some("id"),
        "sets.json" => Some("dest"),
        "views.json" => Some("name"),
        _ => None,
    };
    let mut said = Vec::new();
    let mut lost = 0usize;
    let out = if let Some(field) = field {
        // the parts are a list's items, told apart by their id (a copied set by where it went);
        // when they were saved isn't a change by itself
        let list = |v: &Value| -> Vec<(String, Value)> { v.as_array().map(|a| a.iter().filter_map(|x| Some((x.get(field)?.as_str()?.to_string(), x.clone()))).collect()).unwrap_or_default() };
        let (b, o, t) = (list(base), list(ours), list(theirs));
        let find = |l: &[(String, Value)], k: &str| l.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone());
        let bare = |v: &Option<Value>| {
            v.clone().map(|mut v| {
                if let Some(m) = v.as_object_mut() {
                    m.remove("at");
                }
                v
            })
        };
        let mut keys: Vec<String> = t.iter().map(|(k, _)| k.clone()).collect();
        keys.extend(o.iter().map(|(k, _)| k.clone()).filter(|k| !t.iter().any(|(x, _)| x == k)));
        let mut out = Vec::new();
        let set_name = |v: &Value| v.get("name").and_then(Value::as_str).unwrap_or("A set").to_string();
        for k in keys {
            let (bv, ov, tv) = (find(&b, &k), find(&o, &k), find(&t, &k));
            let (bb, ob, tb) = (bare(&bv), bare(&ov), bare(&tv));
            if ob == tb || ob == bb {
                out.extend(tv);
                continue;
            }
            if tb == bb {
                out.extend(ov);
                continue;
            }
            match (ov, tv) {
                (Some(o), Some(t)) if name == "my-sets.json" => {
                    let copy = format!("{} (changed on {here})", set_name(&o));
                    said.push(format!("“{}” was changed here and at the home while the home was away: both are kept, this computer's as “{copy}”.", set_name(&o)));
                    let mut c = o;
                    c["id"] = json!(format!("{k}-{:x}", now()));
                    c["name"] = json!(copy);
                    out.push(t);
                    out.push(c);
                }
                (Some(o), Some(t)) if name == "sets.json" => {
                    let at = |v: &Value| v.get("at").and_then(Value::as_u64).unwrap_or(0);
                    out.push(if at(&o) > at(&t) { o } else { t });
                }
                (Some(_), Some(t)) => {
                    lost += 1;
                    out.push(t);
                }
                // deleted on one side, changed on the other: kept, changed
                (Some(o), None) => {
                    if name == "my-sets.json" {
                        said.push(format!("“{}” was deleted at the home and changed here: it's kept.", set_name(&o)));
                    }
                    out.push(o);
                }
                (None, Some(t)) => {
                    if name == "my-sets.json" {
                        said.push(format!("“{}” was deleted here and changed at the home: it's kept.", set_name(&t)));
                    }
                    out.push(t);
                }
                (None, None) => {}
            }
        }
        if name == "changes.json" {
            out.sort_by_key(|c| std::cmp::Reverse(c.get("at").and_then(Value::as_i64).unwrap_or(0)));
        }
        Value::Array(out)
    } else {
        match (ours.as_object(), theirs.as_object()) {
            (Some(o), Some(t)) => {
                let empty = Map::new();
                let b = base.as_object().unwrap_or(&empty);
                let mut out = Map::new();
                for k in t.keys().chain(o.keys().filter(|k| !t.contains_key(*k))) {
                    let (bv, ov, tv) = (b.get(k), o.get(k), t.get(k));
                    let v = if ov == tv || ov == bv {
                        tv
                    } else if tv == bv {
                        ov
                    } else {
                        lost += 1;
                        tv.or(ov)
                    };
                    if let Some(v) = v {
                        out.insert(k.clone(), v.clone());
                    }
                }
                Value::Object(out)
            }
            // the home has none: this computer's
            (Some(_), None) if theirs.is_null() => ours.clone(),
            _ => {
                lost += 1;
                theirs.clone()
            }
        }
    };
    if lost > 0 {
        said.push(format!(
            "{} to {} {} made here and at the home while it was away: the home's {} kept.",
            if lost == 1 { "A change".to_string() } else { format!("{lost} changes") },
            what_file(name),
            if lost == 1 { "was" } else { "were" },
            if lost == 1 { "is" } else { "are" }
        ));
    }
    (out, said)
}

/// the last shared setting that couldn't be saved at the home (taken: asked again, it's gone)
static SETTING_ERR: Mutex<Option<String>> = Mutex::new(None);

pub fn setting_error() -> Option<String> {
    SETTING_ERR.lock().unwrap_or_else(PoisonError::into_inner).take()
}

/// on a guest, a shared setting changed (`None` takes it away): saved at the home
pub fn change_shared_setting(key: &str, value: Option<Value>) -> std::io::Result<()> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _g = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let r = change_shared(key, value);
    if let Err(e) = &r {
        *SETTING_ERR.lock().unwrap_or_else(PoisonError::into_inner) = Some(e.to_string());
    }
    r
}

fn change_shared(key: &str, value: Option<Value>) -> std::io::Result<()> {
    let mut s = shared_settings().unwrap_or_default();
    let changed = match value {
        Some(v) => s.insert(key.to_string(), v.clone()).as_ref() != Some(&v),
        None => s.remove(key).is_some(),
    };
    if !changed {
        return Ok(());
    }
    write("settings.json", &serde_json::to_vec_pretty(&Value::Object(s)).unwrap_or_default())
}

/// this computer's name, as the home lists it
fn my_name() -> String {
    crate::server::machine_name().unwrap_or_else(|| if crate::paths::WINDOWS { "A Windows computer".into() } else { "A computer".into() })
}

/// pair with a home: its address, Cloudflare's service token (none on the home's own network)
/// and the code the home shows. The home's files are fetched straight away.
pub fn join(url: &str, id: &str, secret: &str, code: &str) -> Result<usize, String> {
    let Some(url) = clean_address(url)? else { return Err("Type the home's address (like https://dubplate.example.com).".into()) };
    if !has_no_guests() {
        return Err("This computer is a home with guests: it can't use another home too.".into());
    }
    let h = Home { url: url.clone(), id: id.trim().to_string(), secret: secret.trim().to_string(), key: String::new() };
    let a = call(&h, "POST", "/api/home/pair", Some(Body::Json(json!({"code": code, "name": my_name()}))))?;
    match a.get("error").and_then(Value::as_str) {
        Some("forbidden") => return Err("The home turned this address away: at the home, put it in Settings → Home and guests → Address from outside.".into()),
        Some(e) => return Err(e.to_string()),
        None => {}
    }
    let key = a.get("key").and_then(Value::as_str).filter(|k| k.len() == 64).ok_or("The home didn't answer as dubplate does.")?;
    for (k, v) in [("home_url", url.as_str()), ("home_access_id", h.id.as_str()), ("home_access_secret", h.secret.as_str()), ("home_key", key)] {
        crate::discover::save_setting(k, Value::from(v));
    }
    let _ = std::fs::remove_dir_all(paths::longp(&paths::join(&paths::data_dir(), MIRROR)));
    let n = sync();
    let _ = send_collection(true);
    n
}

fn has_no_guests() -> bool {
    load().guests.is_empty()
}

/// stop using the home: this computer's own files are used again (the ones it had before)
pub fn leave() {
    if let Some(h) = guest() {
        let _ = call(&h, "POST", "/api/home/bye", Some(Body::Json(json!({}))));
    }
    for k in ["home_url", "home_access_id", "home_access_secret", "home_key", "home_sent_nml"] {
        crate::discover::remove_setting(k);
    }
    let _g = MIRROR_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let _ = std::fs::remove_dir_all(paths::longp(&paths::join(&paths::data_dir(), MIRROR)));
    *status() = Status::default();
}

/// send this computer's Traktor collection to the home, when it changed since it was last sent
/// (or always): how many songs it has
pub fn send_collection(always: bool) -> Result<usize, String> {
    let Some(h) = guest() else { return Err("This computer doesn't use a home.".into()) };
    let Some(f) = crate::traktor::collection_file()? else { return Err("There's no Traktor collection on this computer (Settings → DJ apps).".into()) };
    let md = std::fs::metadata(paths::longp(&f)).map_err(|e| e.to_string())?;
    let stamp = format!("{}:{}", md.len(), md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs()));
    if !always && crate::discover::setting_str("home_sent_nml").as_deref() == Some(stamp.as_str()) {
        return Ok(0);
    }
    let body = std::fs::read(paths::longp(&f)).map_err(|e| format!("Couldn't read {f} ({e})."))?;
    let r = call(&h, "POST", "/api/home/collection", Some(Body::Raw(body))).and_then(|v| match home_error(&v) {
        Some(e) => Err(e),
        None => Ok(v.get("songs").and_then(Value::as_u64).unwrap_or(0) as usize),
    });
    if let Ok(n) = r {
        crate::discover::save_setting("home_sent_nml", Value::from(stamp));
        status().sent = Some((now(), n));
    }
    status_after(&r);
    r
}

/// Settings → Home and guests, on a guest
pub fn guest_view() -> Option<Value> {
    let h = guest()?;
    let s = status().clone();
    let mut waiting: Vec<&str> = pending().keys().map(|n| what_file(n)).collect();
    waiting.sort_unstable();
    let vers = versions();
    let files = SHARED.iter().filter(|n| vers.get(**n).is_some_and(|x| !x.is_empty())).count();
    Some(json!({
        "url": h.url, "token": !h.id.is_empty(), "reached": s.reached, "error": s.error, "sent": s.sent,
        "files": files,
        "away": s.away, "waiting": waiting, "merged": s.merged,
        "songs": crate::homesongs::guest_view(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_and_pbkdf2_match_the_rfcs() {
        // RFC 4231 test case 2, RFC 7914 section 11 (the first 32 bytes)
        assert_eq!(hex(&hmac(b"Jefe", &[b"what do ya want for nothing?"])), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        assert_eq!(hex(&pbkdf2(b"passwd", b"salt", 1)), "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc");
    }

    #[test]
    fn songs_travel_as_their_place_in_the_music_folder() {
        let home = if paths::WINDOWS { "C:\\Users\\me\\Music" } else { "/home/me/Music" };
        let p = paths::join(home, &format!("Artist{}Song.flac", paths::SEP));
        let mut v = json!({"songs": [{"path": p, "dest": "/media/me/STICK/x.mp3"}], (p.clone()): 150.0, "other": "/home/me/Musical/x.flac"});
        to_rel(&mut v, home);
        assert_eq!(v["songs"][0]["path"], "dubplate-music:/Artist/Song.flac");
        assert_eq!(v["songs"][0]["dest"], "/media/me/STICK/x.mp3"); // outside the music folder: as it is
        assert_eq!(v["dubplate-music:/Artist/Song.flac"], 150.0);
        assert_eq!(v["other"], "/home/me/Musical/x.flac"); // only inside the folder itself
        let guest = if paths::WINDOWS { "D:\\Music" } else { "/srv/music" };
        from_rel(&mut v, guest, &mut |p, key| if key { format!("KEY {p}") } else { p });
        let want = paths::join(guest, &format!("Artist{}Song.flac", paths::SEP));
        assert_eq!(v["songs"][0]["path"], json!(want));
        assert_eq!(v[format!("KEY {want}")], 150.0);
        // never out of the music folder
        let mut bad = json!(["dubplate-music:/../etc/passwd", "dubplate-music://etc/passwd", "dubplate-music:/C:/Windows/x.mp3", "dubplate-music:/\\\\server\\x.mp3", "dubplate-music:/A/../../x.mp3"]);
        let was = bad.clone();
        from_rel(&mut bad, guest, &mut |p, _| p);
        assert_eq!(bad, was);
        for t in was.as_array().unwrap() {
            assert_eq!(song_token(t.as_str().unwrap()), None, "{t}");
        }
        assert_eq!(song_token("dubplate-music:/A\\b.flac").as_deref(), Some("dubplate-music:/A/b.flac"));
        // a Windows path in another case, and with forward slashes, is still in the folder
        assert_eq!(rel_of("/home/me/Music/A/b.flac", "/home/me/Music/"), Some("A/b.flac".into()));
        assert_eq!(rel_of("/home/me/Music", "/home/me/Music"), None);
        if paths::WINDOWS {
            assert_eq!(rel_of("d:\\music\\a\\b.flac", "D:\\Music"), Some("a/b.flac".into()));
        }
    }

    #[test]
    fn local_settings_stay_on_each_computer() {
        for k in ["music", "traktor_folder", "slskd_key", "update_auto", "home_key", "public_address", "extra_folders"] {
            assert!(local_key(k), "{k}");
        }
        for k in ["analysis_range", "deck_settings", "acoustid_key", "buy", "downbeat_cue", "map_cues"] {
            assert!(!local_key(k), "{k}");
        }
    }

    #[test]
    fn a_guest_pairs_once_and_a_browser_logs_in() {
        let _g = paths::TEST_ENV.lock().unwrap_or_else(PoisonError::into_inner);
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path());
        // only the code on show pairs, once, typed in any case
        assert!(pair("ABCD-EFGH", "x").is_err());
        let code = new_code().unwrap();
        let key = pair(&code.to_lowercase(), "Studio PC").unwrap();
        assert!(pair(&code, "again").is_err());
        let g = guest_by_key(&key).unwrap();
        assert_eq!(g.name, "Studio PC");
        assert!(guest_by_key(&"0".repeat(64)).is_none());
        unpair(&g.id).unwrap();
        assert!(guest_by_key(&key).is_none());
        // the password: set at the home, a new one logs every browser out
        assert!(login("anything").is_err());
        assert!(set_password("short").is_err());
        set_password("correct horse").unwrap();
        assert!(login("wrong one").is_err());
        let k = login("correct horse").unwrap();
        assert!(logged_in(&k));
        set_password("another one").unwrap();
        assert!(!logged_in(&k));
        let k = login("another one").unwrap();
        logout(&k);
        assert!(!logged_in(&k));
        // what's kept never holds a key or the password itself
        let f = std::fs::read_to_string(access_file()).unwrap();
        assert!(!f.contains(&key) && !f.contains(&k) && !f.contains("another one"));
        // five wrong tries, then a wait
        for _ in 0..4 {
            let _ = login("nope");
        }
        assert!(login("another one").unwrap_err().starts_with("Too many"));
        WRONG.lock().unwrap().clear();
        // tries sent all at once (a thread each, as the server answers them) are still five
        let wrong_ones = std::thread::scope(|sc| {
            let tries: Vec<_> = (0..20).map(|_| sc.spawn(|| login("nope"))).collect();
            tries.into_iter().map(|t| t.join().unwrap().unwrap_err()).filter(|e| e == "That isn't the password.").count()
        });
        assert_eq!(wrong_ones, WRONG_MAX);
        WRONG.lock().unwrap().clear();
        std::env::remove_var("LOCALAPPDATA");
    }

    #[test]
    fn a_guest_saves_only_over_the_copy_it_had() {
        let _g = paths::TEST_ENV.lock().unwrap_or_else(PoisonError::into_inner);
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path());
        std::fs::create_dir_all(paths::data_dir()).unwrap();
        std::fs::write(paths::data_file("settings.json"), r#"{"music": "/home/me/Music", "analysis_range": "100-200"}"#).unwrap();
        // the home sends its shared settings, not its own folders
        let nothing: Vec<String> = SHARED.iter().map(|n| format!("{n}:")).collect();
        let all = serve_data(&nothing.join(","));
        let s = &all["files"]["settings.json"];
        assert_eq!(s["data"], json!({"analysis_range": "100-200"}));
        assert!(all["files"].get("picks.json").is_none()); // none at the home, none at the guest
        let ver = s["ver"].as_str().unwrap().to_string();
        // a change on top of that copy is saved; the home's own folders stay
        let r = store("settings.json", &ver, json!({"analysis_range": "90-180", "music": "D:\\Music"}));
        let new = r["ver"].as_str().unwrap().to_string();
        assert_ne!(new, ver);
        let kept = crate::discover::load_local();
        assert_eq!(kept["music"], "/home/me/Music");
        assert_eq!(kept["analysis_range"], "90-180");
        // another guest still on the old copy: nothing written, it gets the new one
        let r = store("settings.json", &ver, json!({"analysis_range": "110-220"}));
        assert_eq!(r["conflict"], true);
        assert_eq!(r["data"]["analysis_range"], "90-180");
        assert_eq!(crate::discover::load_local()["analysis_range"], "90-180");
        // nothing new for a guest that has it; never the access file
        assert!(serve_data(&format!("settings.json:{new}"))["files"].get("settings.json").is_none());
        assert!(store(ACCESS_FILE, "", json!({})).get("error").is_some());
        assert!(serve_data("")["files"].get(ACCESS_FILE).is_none());
        std::env::remove_var("LOCALAPPDATA");
    }

    #[test]
    fn changes_made_on_both_sides_are_both_kept() {
        let set = |id: &str, name: &str, songs: &[&str], at: u64| json!({"id": id, "name": name, "at": at, "songs": songs.iter().map(|p| json!({"path": p})).collect::<Vec<_>>()});
        let base = json!([set("a", "Friday", &["x"], 1), set("b", "Saturday", &["y"], 1), set("c", "Old", &["z"], 1), set("d", "Gone", &["w"], 1)]);
        // here (away from the home): Friday changed, Old deleted, a new set; Saturday saved
        // again unchanged (only its time differs)
        let ours = json!([set("a", "Friday", &["x", "x2"], 5), set("b", "Saturday", &["y"], 6), set("d", "Gone", &["w"], 1), set("e", "New here", &[], 5)]);
        // at the home meanwhile: Friday changed too, Saturday changed, Gone deleted
        let theirs = json!([set("a", "Friday", &["x", "x3"], 4), set("b", "Saturday", &["y", "y2"], 4), set("c", "Old", &["z"], 1)]);
        let (m, said) = merge("my-sets.json", &base, &ours, &theirs, "LAPTOP");
        let names: Vec<&str> = m.as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Friday", "Friday (changed on LAPTOP)", "Saturday", "New here"], "{m}");
        let a = m.as_array().unwrap();
        assert_eq!(a[0]["songs"].as_array().unwrap().len(), 2);
        assert_eq!(a[0]["songs"][1]["path"], "x3"); // the home's Friday
        assert_eq!(a[1]["songs"][1]["path"], "x2"); // and this computer's, beside it
        assert_ne!(a[1]["id"], "a");
        assert_eq!(a[2]["songs"][1]["path"], "y2"); // changed at the home only: the home's
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("both are kept"));
        // anything else: each side's own changes, the home's where both changed the same thing
        let base = json!({"k1": 1, "k2": 2, "k3": 3, "k4": 4});
        let ours = json!({"k1": 10, "k2": 2, "k3": 30, "k5": 5});
        let theirs = json!({"k1": 1, "k2": 20, "k3": 31, "k4": 4, "k6": 6});
        let (m, said) = merge("notes.json", &base, &ours, &theirs, "LAPTOP");
        assert_eq!(m, json!({"k1": 10, "k2": 20, "k3": 31, "k5": 5, "k6": 6}));
        assert_eq!(said, ["A change to notes on songs was made here and at the home while it was away: the home's is kept."]);
        // a file the home doesn't have: this computer's
        assert_eq!(merge("picks.json", &Value::Null, &json!({"p": 1}), &Value::Null, "L").0, json!({"p": 1}));
        // Recent changes: both sides' entries, newest first
        let (m, _) = merge("changes.json", &json!([{"id": "1", "at": 1}]), &json!([{"id": "3", "at": 3}, {"id": "1", "at": 1}]), &json!([{"id": "2", "at": 2}, {"id": "1", "at": 1}]), "L");
        assert_eq!(m, json!([{"id": "3", "at": 3}, {"id": "2", "at": 2}, {"id": "1", "at": 1}]));
    }

    #[test]
    fn songs_are_known_by_their_place() {
        assert_eq!(song_token("dubplate-music:/A\\b.flac").as_deref(), Some("dubplate-music:/A/b.flac"));
        assert_eq!(song_token("dubplate-music:/../x"), None);
        assert_eq!(song_key("dubplate-music:/A/B.flac"), "dubplate-music:/A/B.flac");
        assert_eq!(song_key("/not/in/the/music/folder.flac"), "/not/in/the/music/folder.flac");
    }

    #[test]
    fn addresses() {
        assert_eq!(clean_address("dubplate.example.com/").unwrap().as_deref(), Some("https://dubplate.example.com"));
        assert_eq!(clean_address(" http://192.168.1.5:8765 ").unwrap().as_deref(), Some("http://192.168.1.5:8765"));
        assert!(clean_address("ftp://x").is_err());
        assert_eq!(clean_address("").unwrap(), None);
    }
}
