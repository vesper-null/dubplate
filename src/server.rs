//! The web page and its small JSON API (same API as the Python version, plus updates).

use crate::copy::{self, Item, Ledger, Transfer};
use crate::discover;
use crate::library::{self, Library};
use crate::lists;
use crate::paths::{self, human, is_audio, join, nearest_existing, WINDOWS};
use crate::rekordbox;
use crate::slskd;
use crate::update;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock, Mutex};
use tiny_http::{Header, Method, Response, Server, StatusCode};

const PAGE: &str = include_str!("page.html");
/// the page's type, built in so nothing is fetched from the internet: Vesper Null's Space Grotesk
/// (titles), Inter (text) and IBM Plex Mono (BPM, keys, sizes); SIL Open Font License, see assets/fonts
const FONTS: &[(&str, &[u8])] = &[
    ("SpaceGrotesk-VF.woff2", include_bytes!("../assets/fonts/SpaceGrotesk-VF.woff2")),
    ("Inter-VF.woff2", include_bytes!("../assets/fonts/Inter-VF.woff2")),
    ("IBMPlexMono-Regular.woff2", include_bytes!("../assets/fonts/IBMPlexMono-Regular.woff2")),
    ("IBMPlexMono-Medium.woff2", include_bytes!("../assets/fonts/IBMPlexMono-Medium.woff2")),
    ("IBMPlexMono-SemiBold.woff2", include_bytes!("../assets/fonts/IBMPlexMono-SemiBold.woff2")),
];

pub struct Options {
    pub music: String,
    pub port: u16,
    pub host: String,
    pub no_browser: bool,
    pub dest: Option<String>,
    /// extra names the page may be opened under (reachable from the network only)
    pub allow_hosts: Vec<String>,
    /// the music folder was given with --music (it wins over Settings)
    pub music_from_cli: bool,
}

#[derive(Serialize, Default, Clone)]
struct Job {
    total: usize,
    n: usize,
    copied: usize,
    converted: usize,
    skipped: usize,
    unchecked: usize,
    errors: Vec<copy::CopyError>,
    current: String,
    finished: bool,
    dest: String,
    playlist: Option<String>,
    /// songs the playlist lists at a path only this computer has (Traktor/rekordbox elsewhere
    /// won't find them)
    playlist_away: Vec<String>,
    /// songs copied there on an earlier run that went into the playlist as they are
    kept: usize,
    done_srcs: Vec<String>,
}

static JOBS: LazyLock<Mutex<HashMap<String, Job>>> = LazyLock::new(Default::default);

/// a rekordbox stick being made
#[derive(Serialize, Clone)]
struct RbJob {
    #[serde(skip)]
    started: std::time::Instant,
    /// the stick, and the playlist being made on it (the job bar)
    stick: String,
    name: String,
    progress: rekordbox::Progress,
    /// the songs in the set (for the stages that don't count songs)
    songs: usize,
    finished: bool,
    error: Option<String>,
    report: Option<rekordbox::Report>,
}
static RB_JOBS: LazyLock<Mutex<HashMap<String, RbJob>>> = LazyLock::new(Default::default);
/// one rekordbox export at a time: they're heavy, and two on one stick would fight
/// when this dubplate started (ms since 1970): the page sees a restart by it changing
static STARTED: LazyLock<u64> = LazyLock::new(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64));
static RB_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// dubplate restarts (update / settings) as soon as no stick is being written
static RESTART_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// a stick being formatted (a restart waits for it)
static FORMATTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
const RESTARTING: &str = "dubplate is restarting (for an update or new settings); try again in a moment.";
static FFMPEG_INSTALL: LazyLock<Mutex<(bool, String)>> = LazyLock::new(Default::default);

struct Ctx {
    lib: Arc<Library>,
    dest: Option<String>,
    local_only: bool,
    allow_hosts: Vec<String>,
    music_from_cli: bool,
    /// the port dubplate listens on (the page tells other devices where to open it locally)
    port: u16,
}

fn when(t: Option<chrono::NaiveDateTime>) -> Value {
    match t {
        None => Value::Null,
        Some(t) if t.date() == chrono::Local::now().date_naive() => {
            Value::from(t.format("%H:%M").to_string())
        }
        Some(t) => Value::from(t.format("%d %b %H:%M").to_string()),
    }
}

pub fn open_browser(url: &str) -> bool {
    use std::process::Command;
    if WINDOWS {
        return Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .is_ok();
    }
    if cfg!(target_os = "macos") {
        return Command::new("open").arg(url).spawn().is_ok();
    }
    // never a text browser inside this terminal
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return false;
    }
    if let Ok(b) = std::env::var("BROWSER") {
        let parts: Vec<String> = b.split_whitespace().map(|p| p.replace("%s", url)).collect();
        if let Some((prog, rest)) = parts.split_first() {
            let mut c = Command::new(prog);
            c.args(rest);
            if !b.contains("%s") {
                c.arg(url);
            }
            return c.spawn().is_ok();
        }
    }
    Command::new("xdg-open")
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

pub fn already_running(port: u16) -> bool {
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(1))
        .build();
    agent
        .get(&format!("http://127.0.0.1:{port}/api/info"))
        .call()
        .ok()
        .and_then(|r| r.into_json::<Value>().ok())
        .is_some_and(|v| v.get("root").is_some())
}

pub fn serve(o: Options) {
    let url = format!("http://localhost:{}", o.port);
    let restarting = crate::update::is_restart();
    LazyLock::force(&STARTED);
    if !paths::isdir(&paths::abspath(&paths::expanduser(&o.music))) {
        eprintln!("Can't open the music folder: {}", o.music);
        crate::log::note(&format!("Can't open the music folder: {}", o.music));
        std::process::exit(1);
    }
    let addr = format!("{}:{}", o.host, o.port);
    let mut tries = 0;
    let server = loop {
        match Server::http(&addr) {
            Ok(s) => break s,
            Err(e) => {
                if restarting && tries < 60 {
                    // the old version is still letting go of the port
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    continue;
                }
                if already_running(o.port) {
                    println!("Dubplate is already running - opening {url}");
                    if o.no_browser || !open_browser(&url) {
                        println!("Open {url} in your browser.");
                    }
                    return;
                }
                eprintln!(
                    "Can't start on port {}: {e}\nTry:  dubplate serve --port {}",
                    o.port,
                    o.port + 1
                );
                crate::log::note(&format!("Can't start on port {}: {e}", o.port));
                std::process::exit(1);
            }
        }
    };

    let lib = Arc::new(Library::new(&o.music));
    lib.set_extra(&discover::setting_list("extra_folders")); // "also look in" folders from Settings
    if lib.load_cache() {
        println!(
            "Using saved song list ({} songs); checking for new songs in the background.",
            paths::thousands(lib.len())
        );
    } else {
        println!("Reading your library {} for the first time ...", lib.root());
    }
    lib.start_scan();
    crate::analysis::auto_loop(lib.clone());
    crate::home::start(lib.clone()); // a guest keeps up with its home
    println!("\n  Dubplate {} is running at  {url}", update::VERSION);
    if crate::docker::on() {
        println!("  (in Docker: open it on the server at the port published for it; music folder {})", o.music);
    } else if o.host == "0.0.0.0" {
        println!("  (also reachable from other devices on your network at this computer's IP)");
    }
    if !crate::docker::on() {
        println!("  Leave this window open while you use it. Press Ctrl+C (or close it) to stop.\n");
    }
    if !o.no_browser && !restarting && !open_browser(&url) {
        println!("  Open {url} in your browser.\n");
    }
    let ctx = Arc::new(Ctx {
        lib,
        dest: o.dest,
        local_only: o.host == "127.0.0.1" || o.host == "localhost",
        music_from_cli: o.music_from_cli,
        port: o.port,
        allow_hosts: {
            // this computer's own name, plus any the user allowed
            let mut a: Vec<String> = o
                .allow_hosts
                .iter()
                .map(|h| h.trim().trim_end_matches('.').to_ascii_lowercase())
                .collect();
            a.extend(machine_name());
            a
        },
    });
    for req in server.incoming_requests() {
        let ctx = ctx.clone();
        std::thread::spawn(move || handle(&ctx, req));
    }
}

fn json_response(code: u16, v: &Value) -> Response<std::io::Cursor<Vec<u8>>> {
    // every error the page is given goes in the problem report (not "forbidden" or "log in
    // first": anyone on the internet can make those)
    if let Some(e) = v.get("error").and_then(Value::as_str) {
        if code != 401 && code != 403 {
            crate::log::note(e);
        }
    }
    Response::from_data(v.to_string().into_bytes())
        .with_status_code(StatusCode(code))
        .with_header(Header::from_bytes("Content-Type", "application/json; charset=utf-8").unwrap())
        .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap())
}

fn header<'a>(req: &'a tiny_http::Request, name: &str) -> Option<&'a str> {
    req.headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}

fn query(url: &str) -> HashMap<String, String> {
    let Some((_, q)) = url.split_once('?') else {
        return HashMap::new();
    };
    q.split('&')
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (decode_url(k), decode_url(v))
        })
        .collect()
}

fn decode_url(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16)
                {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn handle(ctx: &Ctx, mut req: tiny_http::Request) {
    let host = header(&req, "Host").unwrap_or("").to_string();
    // a guest program paired with this home (a page elsewhere can't send this header without asking first)
    let key = header(&req, "X-Dubplate-Key").map(str::to_string);
    let guest = key.as_deref().and_then(crate::home::guest_by_key);
    // only answer the page itself: not other websites open in the same browser. The address
    // the home is reached at from outside (Settings → Home and guests) is the page's too.
    let public = crate::home::public_host();
    let mut allowed = ctx.allow_hosts.clone();
    allowed.extend(public.clone());
    if guest.is_none() && !host_allowed(&host, ctx.local_only, &allowed) {
        let _ = req.respond(json_response(403, &json!({"error": "forbidden"})));
        return;
    }
    let url = req.url().to_string();
    let path = url.split('?').next().unwrap_or("").to_string();
    crate::log::asked(&path);
    let method = req.method().clone();
    if key.is_some() {
        return guest_request(req, guest, &path, &url);
    }
    // the owner: at this computer, or logged in with the home's password
    let here = from_this_computer(&req);
    let login = cookie(&req, LOGIN_COOKIE);
    let logged_in = login.as_deref().is_some_and(crate::home::logged_in);
    let owner = here || logged_in;
    // through the tunnel (or any proxy) nothing but the login answers until you've logged in
    let open = path == "/" || path.starts_with("/fonts/") || (method == Method::Post && matches!(path.as_str(), "/api/login" | "/api/home/pair"));
    if !owner && !open && from_internet(&req, &host, public.as_deref()) {
        let _ = req.respond(json_response(401, &json!({"error": "Log in first.", "login": true})));
        return;
    }
    if method == Method::Get {
        if path == "/" {
            let r = Response::from_data(PAGE.as_bytes().to_vec())
                .with_header(
                    Header::from_bytes("Content-Type", "text/html; charset=utf-8").unwrap(),
                )
                .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
            let _ = req.respond(r);
            return;
        }
        if let Some(name) = path.strip_prefix("/fonts/") {
            let r = match FONTS.iter().find(|(n, _)| *n == name) {
                Some((_, d)) => Response::from_data(d.to_vec())
                    .with_header(Header::from_bytes("Content-Type", "font/woff2").unwrap())
                    .with_header(Header::from_bytes("Cache-Control", "private, max-age=86400").unwrap()),
                None => Response::from_data(Vec::new()).with_status_code(StatusCode(404)),
            };
            let _ = req.respond(r);
            return;
        }
        if path == "/api/play" {
            let p = query(&url).remove("path").unwrap_or_default();
            return play(ctx, req, &p);
        }
        if path == "/api/mix/file" {
            // a mix made by /api/mix (crate::mixpreview), by its id
            let id = query(&url).remove("id").unwrap_or_default();
            return match crate::mixpreview::file(&id) {
                Some(p) => send_file(req, &p, "audio/wav"),
                None => {
                    let _ = req.respond(json_response(404, &json!({"error": "not found"})));
                }
            };
        }
        if path == "/api/tags/art" {
            // a release's small cover from the Cover Art Archive, fetched by dubplate (the page
            // asks only dubplate)
            let id = query(&url).remove("release").unwrap_or_default();
            let r = match crate::coverart::thumb(&id) {
                Ok(Some(d)) => Response::from_data(d.as_ref().clone())
                    .with_header(Header::from_bytes("Content-Type", crate::coverart::sniff(&d).unwrap_or("image/jpeg")).unwrap())
                    .with_header(Header::from_bytes("Cache-Control", "private, max-age=3600").unwrap()),
                Ok(None) => Response::from_data(Vec::new()).with_status_code(StatusCode(404)),
                Err(_) => Response::from_data(Vec::new()).with_status_code(StatusCode(502)),
            };
            let _ = req.respond(r);
            return;
        }
        if path == "/api/cover" {
            let mut q = query(&url);
            let p = q.remove("path").unwrap_or_default();
            // own=1: only the picture in the song's tags (the tag editor), not one beside it
            let find = if q.remove("own").is_some() { crate::library::embedded_cover } else { crate::library::cover };
            let r = match library_file(ctx, &p).and_then(|p| find(&p)) {
                Some((mime, data)) => Response::from_data(data)
                    .with_header(Header::from_bytes("Content-Type", mime).unwrap())
                    .with_header(Header::from_bytes("Cache-Control", "private, max-age=600").unwrap()),
                None => Response::from_data(Vec::new()).with_status_code(StatusCode(404)),
            };
            let _ = req.respond(r);
            return;
        }
        let mut v = match path.as_str() {
            "/api/access" | "/api/guest" if !owner => json!({"error": "Log in first, or open dubplate on the computer it runs on."}),
            "/api/access" => crate::home::view(),
            "/api/guest" => json!({"guest": crate::home::guest_view()}),
            _ => get(ctx, &path, &query(&url), owner),
        };
        if path == "/api/info" {
            // "here" is the owner (settings, tags, sticks); "local" the computer itself (updates,
            // ffmpeg, formatting)
            v["local"] = json!(here);
            v["login"] = json!(crate::home::has_password());
            v["logged_in"] = json!(logged_in);
            // (the home's address only to its owner: it's what lets someone knock at the home)
            v["home"] = json!(crate::home::guest().map(|h| if owner { Value::from(h.url) } else { Value::Bool(true) }));
        }
        let _ = req.respond(json_response(
            if v.get("error") == Some(&json!("not found")) {
                404
            } else {
                200
            },
            &v,
        ));
        return;
    }
    if method != Method::Post {
        let _ = req.respond(json_response(405, &json!({"error": "method not allowed"})));
        return;
    }
    // a JSON body can only come from the page itself (other sites can't send it without asking first)
    if !header(&req, "Content-Type").is_some_and(|c| c.starts_with("application/json")) {
        let _ = req.respond(json_response(415, &json!({"error": "expected JSON"})));
        return;
    }
    let mut body = String::new();
    if req
        .as_reader()
        .take(512 << 20)
        .read_to_string(&mut body)
        .is_err()
    {
        let _ = req.respond(json_response(400, &json!({"error": "bad request"})));
        return;
    }
    let b: Value = serde_json::from_str(&body).unwrap_or(json!({}));
    if path == "/api/login" {
        let r = match crate::home::login(s(&b, "password")) {
            Ok(k) => {
                let c = login_cookie(&req, &k, 30 * 86400);
                json_response(200, &json!({"ok": true})).with_header(c)
            }
            Err(e) => json_response(200, &json!({"error": e})),
        };
        let _ = req.respond(r);
        return;
    }
    if path == "/api/logout" {
        if let Some(k) = &login {
            crate::home::logout(k);
        }
        let gone = login_cookie(&req, "", 0);
        let _ = req.respond(json_response(200, &json!({"ok": true})).with_header(gone));
        return;
    }
    // settings can only be changed on the computer dubplate runs on, or after logging in (not
    // just from the network)
    let hint = || if crate::home::has_password() { " Or log in: Settings → Home and guests." } else { "" };
    let (v, then_restart) = if path.starts_with("/api/access") || path.starts_with("/api/guest") {
        (access(&path, &b, here, owner), false)
    } else if path == "/api/home/pair" {
        (match crate::home::pair(s(&b, "code"), s(&b, "name")) {
            Ok(k) => json!({"key": k}),
            Err(e) => json!({"error": e}),
        }, false)
    } else if path == "/api/settings" && !owner {
        (
            json!({"error": format!("Settings can only be changed on the computer dubplate is running on.{}", hint())}),
            false,
        )
    } else if matches!(path.as_str(), "/api/stick/restore" | "/api/stick/unlisted/remove" | "/api/stick/backups/tidy") && !owner {
        (json!({"error": format!("A stick can only be restored or cleaned up on the computer dubplate is running on.{}", hint())}), false)
    } else if path == "/api/stick/format" && !here {
        (json!({"error": "A stick can only be formatted on the computer dubplate is running on."}), false)
    } else if path == "/api/puppi3/install" && !here {
        (json!({"error": "It can only be installed on the computer dubplate is running on."}), false)
    } else if matches!(path.as_str(), "/api/tags/write" | "/api/tags/apply") && !owner {
        // it changes the song files themselves
        (json!({"error": format!("Tags can only be changed on the computer dubplate is running on.{}", hint())}), false)
    } else if matches!(path.as_str(), "/api/tags/lookup" | "/api/tags/lookup/stop") && !owner {
        // it sends the songs' names (and the user's keys) to MusicBrainz, AcoustID or Discogs
        (json!({"error": format!("Songs can only be looked up on the computer dubplate is running on.{}", hint())}), false)
    } else if matches!(path.as_str(), "/api/data/save" | "/api/data/restore") && !owner {
        // the file holds the settings, keys included
        (json!({"error": format!("Your data can only be saved or restored on the computer dubplate is running on.{}", hint())}), false)
    } else if matches!(path.as_str(), "/api/data/save" | "/api/data/restore") && crate::home::guest().is_some() {
        (json!({"error": "This computer uses the home's memory: save or restore it at the home."}), false)
    } else if path == "/api/changes/undo" && !owner {
        // it deletes files, or puts a stick's library back
        (json!({"error": format!("Undo works only on the computer dubplate is running on.{}", hint())}), false)
    } else if path == "/api/mixxx/sets" && !owner {
        (json!({"error": format!("Your sets for Mixxx can only be changed on the computer dubplate is running on.{}", hint())}), false)
    } else if path == "/api/rekordbox" && !owner {
        (json!({"error": format!("Rekordbox sticks can only be made on the computer dubplate is running on.{}", hint())}), false)
    } else if path == "/api/slskd/test" && !owner {
        // it makes this computer contact the address given
        (json!({"error": format!("The Soulseek connection can only be tested on the computer dubplate is running on.{}", hint())}), false)
    } else if path == "/api/install_ffmpeg" && !here {
        (json!({"error": "ffmpeg can only be installed on the computer dubplate is running on."}), false)
    } else if path == "/api/rename" && !owner {
        (json!({"error": format!("Folders can only be renamed on the computer dubplate is running on.{}", hint())}), false)
    } else if matches!(path.as_str(), "/api/update/apply" | "/api/update/rollback" | "/api/update/settings") && !here {
        (json!({"error": "dubplate can only be updated on the computer it's running on."}), false)
    } else {
        post(ctx, &path, &b)
    };
    let _ = req.respond(json_response(200, &v));
    if then_restart {
        // never in the middle of writing a stick: wait for it, and start no new one meanwhile
        RESTART_PENDING.store(true, std::sync::atomic::Ordering::SeqCst);
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(400));
            while RB_BUSY.load(std::sync::atomic::Ordering::SeqCst) || FORMATTING.load(std::sync::atomic::Ordering::SeqCst) || tags_busy() {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            update::restart();
        });
    }
}

/// Is this the page's own address? Always: localhost. When reachable from the network
/// (--host 0.0.0.0) also this machine's own addresses and local names ("myserver",
/// "myserver.local"). Never a website's domain: that's how a page elsewhere could
/// trick the browser into talking to dubplate ("DNS rebinding").
/// the name in a Host header, without the port, in lower case
fn host_name(host: &str) -> String {
    let h = if let Some(rest) = host.strip_prefix('[') {
        rest.split(']').next().unwrap_or("") // [::1]:8765
    } else {
        host.rsplit_once(':').map(|x| x.0).unwrap_or(host)
    };
    h.trim_end_matches('.').to_ascii_lowercase() // "myserver.lan." = "myserver.lan"
}

fn host_allowed(host: &str, local_only: bool, allowed: &[String]) -> bool {
    let h = host_name(host);
    if matches!(h.as_str(), "localhost" | "127.0.0.1" | "::1") {
        return true;
    }
    if local_only || h.is_empty() {
        return false;
    }
    // this machine's name in any form ("dahlias-den.fritz.box") and names the user allowed
    if allowed
        .iter()
        .any(|a| !a.is_empty() && (h == *a || h.starts_with(&format!("{a}."))))
    {
        return true;
    }
    h.parse::<std::net::IpAddr>().is_ok()
        || !h.contains('.')
        || [".local", ".lan", ".home", ".internal", ".home.arpa"]
            .iter()
            .any(|t| h.ends_with(t))
}

/// this computer's network name ("dahlias-den"), lower case
pub(crate) fn machine_name() -> Option<String> {
    let n = if WINDOWS {
        std::env::var("COMPUTERNAME").ok()
    } else {
        std::fs::read_to_string("/proc/sys/kernel/hostname")
            .or_else(|_| std::fs::read_to_string("/etc/hostname"))
            .ok()
            // macOS has neither file
            .or_else(|| std::process::Command::new("hostname").arg("-s").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()))
    }?;
    let n = n.trim().to_ascii_lowercase();
    (!n.is_empty()).then_some(n)
}

/// a song file inside the music library. Judged by the path itself with ".." resolved, so it
/// can't step out of the library - while songs in a library folder that is a shortcut
/// (symlink) to another drive still count.
/// `p` when it is an audio file in the library, as the path to open: made absolute, with "." and ".."
/// taken out. Only that path was checked: the one asked for can leave the library through a symlinked
/// folder ("link/../x.flac" opens a file next to wherever the link points)
fn library_file(ctx: &Ctx, p: &str) -> Option<String> {
    let abs = paths::abspath(p);
    let p_norm = paths::normcase(&abs);
    let inside = |root: &String| {
        let r = paths::normcase(root);
        p_norm.starts_with(&format!("{}{}", r.trim_end_matches(paths::SEP), paths::SEP))
    };
    (ctx.lib.roots().iter().any(inside) && paths::isfile(&abs) && is_audio(&abs)).then_some(abs)
}

/// a request from someone at this computer: not from the network, and not passed on by a
/// reverse proxy running here (which would also arrive from 127.0.0.1). In Docker, the server's
/// own browser arrives through Docker's gateway (the port is published on the server's
/// 127.0.0.1 only); other containers, cloudflared's included, arrive from their own addresses.
fn from_this_computer(req: &tiny_http::Request) -> bool {
    let gateway = crate::docker::host_gateway();
    let peer = req.remote_addr().is_some_and(|a| match a.ip() {
        std::net::IpAddr::V6(v6) => v6.to_canonical().is_loopback() || gateway.is_some_and(|g| g == v6.to_canonical()), // ::ffff:127.0.0.1 too
        ip => ip.is_loopback() || gateway == Some(ip),
    });
    let proxied = [
        "X-Forwarded-For",
        "Forwarded",
        "X-Real-IP",
        "X-Forwarded-Host",
        // Cloudflare's tunnel, wherever cloudflared runs
        "Cf-Connecting-Ip",
        "Cf-Ray",
        "Cf-Access-Jwt-Assertion",
    ]
    .iter()
    .any(|h| header(req, h).is_some());
    let host = header(req, "Host").unwrap_or("");
    peer && !proxied && host_allowed(host, true, &[])
}

/// arrived through Cloudflare's tunnel or another proxy, or at the address the home is reached at
/// from outside: from the internet, as far as dubplate can tell
fn from_internet(req: &tiny_http::Request, host: &str, public: Option<&str>) -> bool {
    ["Cf-Connecting-Ip", "Cf-Ray", "Cf-Access-Jwt-Assertion", "X-Forwarded-For", "Forwarded", "X-Real-IP", "X-Forwarded-Host"].iter().any(|h| header(req, h).is_some())
        || public.is_some_and(|p| host_name(host) == p)
}

/// the browser's login (Settings → Home and guests)
const LOGIN_COOKIE: &str = "dubplate_login";

fn cookie(req: &tiny_http::Request, name: &str) -> Option<String> {
    header(req, "Cookie")?.split(';').find_map(|c| c.trim().strip_prefix(name)?.strip_prefix('=').map(str::to_string)).filter(|v| !v.is_empty())
}

/// the login cookie: only for this site, never readable by the page, only over https when the
/// tunnel brought it
fn login_cookie(req: &tiny_http::Request, value: &str, max_age: i64) -> Header {
    let https = header(req, "X-Forwarded-Proto").is_some_and(|p| p.eq_ignore_ascii_case("https")) || header(req, "Cf-Visitor").is_some_and(|v| v.contains("https"));
    let c = format!("{LOGIN_COOKIE}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{}", if https { "; Secure" } else { "" });
    Header::from_bytes("Set-Cookie", c.as_bytes()).unwrap()
}

/// Settings → Home and guests: the home's login, pairing code and guests; this computer as a guest
fn access(path: &str, b: &Value, here: bool, owner: bool) -> Value {
    let done = |r: Result<(), String>| r.map_or_else(|e| json!({"error": e}), |_| json!({"ok": true}));
    // the first password is set at the computer itself: nobody elsewhere can be the first
    if path == "/api/access/password" && !owner || path == "/api/access/password" && !here && !crate::home::has_password() {
        return json!({"error": "The password is set on the computer dubplate runs on."});
    }
    if !owner {
        return json!({"error": "Log in first, or open dubplate on the computer it runs on."});
    }
    match path {
        "/api/access/password" => done(crate::home::set_password(s(b, "password"))),
        "/api/access/password/remove" => done(crate::home::remove_password()),
        "/api/access/code" => crate::home::new_code().map_or_else(|e| json!({"error": e}), |c| json!({"code": c})),
        "/api/access/unpair" => done(crate::home::unpair(s(b, "id"))),
        "/api/access/address" => done(crate::home::clean_address(s(b, "address")).map(|a| match a {
            Some(a) => discover::save_setting("public_address", Value::from(a)),
            None => discover::remove_setting("public_address"),
        })),
        "/api/guest/join" => crate::home::join(s(b, "url"), s(b, "id"), s(b, "secret"), s(b, "code")).map_or_else(|e| json!({"error": e}), |n| json!({"files": n})),
        "/api/guest/leave" => {
            crate::home::leave();
            json!({"ok": true})
        }
        "/api/guest/sync" => crate::home::sync().map_or_else(|e| json!({"error": e}), |n| json!({"files": n})),
        "/api/guest/send" => crate::home::send_collection(true).map_or_else(|e| json!({"error": e}), |n| json!({"songs": n})),
        // songs this computer doesn't have: as they are at the home, or as MP3 320s
        "/api/guest/songs" => {
            crate::discover::save_setting("home_songs", Value::from(if b.get("mp3").and_then(Value::as_bool) == Some(true) { "mp3" } else { "original" }));
            json!({"ok": true})
        }
        "/api/guest/songs/clear" => done(crate::homesongs::clear()),
        _ => json!({"error": "not found"}),
    }
}

/// a guest program at the home: it reads and saves the one memory, and sends its Traktor
/// collection. Nothing else (its key isn't a login).
fn guest_request(mut req: tiny_http::Request, guest: Option<crate::home::Guest>, path: &str, url: &str) {
    let Some(g) = guest else {
        let _ = req.respond(json_response(401, &json!({"error": "This computer isn't paired with the home (or was unpaired there).", "unpaired": true})));
        return;
    };
    if crate::home::guest().is_some() {
        let _ = req.respond(json_response(200, &json!({"error": "That dubplate uses another home itself."})));
        return;
    }
    let post = *req.method() == Method::Post;
    // a song for a guest's stick (it doesn't have it): the file itself, or as the stick takes it
    if !post && path == "/api/home/song" {
        let q = query(url);
        let get = |k: &str| q.get(k).map_or("", String::as_str);
        let _ = match crate::homesongs::song_file(get("song"), get("form")) {
            Ok(f) => req.respond(Response::from_file(f).with_header(Header::from_bytes("Content-Type", "application/octet-stream").unwrap())),
            Err(e) => req.respond(json_response(404, &json!({ "error": e }))),
        };
        return;
    }
    let mut body = Vec::new();
    if post && req.as_reader().take(512 << 20).read_to_end(&mut body).is_err() {
        let _ = req.respond(json_response(400, &json!({"error": "bad request"})));
        return;
    }
    let v = match (post, path) {
        (false, "/api/home/data") => crate::home::serve_data(query(url).get("have").map_or("", String::as_str)),
        (true, "/api/home/data") => {
            let b: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
            crate::home::store(s(&b, "name"), s(&b, "base"), b.get("data").cloned().unwrap_or(Value::Null))
        }
        (true, "/api/home/collection") => crate::home::take_collection(&g, &body),
        (true, "/api/home/track") => crate::homesongs::serve_track(&serde_json::from_slice(&body).unwrap_or(json!({}))),
        (true, "/api/home/songs") => crate::homesongs::serve_songs(&serde_json::from_slice(&body).unwrap_or(json!({}))),
        (true, "/api/home/bye") => crate::home::unpair(&g.id).map_or_else(|e| json!({"error": e}), |_| json!({"ok": true})),
        _ => {
            let _ = req.respond(json_response(403, &json!({"error": "A guest only reads and saves through the home."})));
            return;
        }
    };
    let _ = req.respond(json_response(200, &v));
}

fn s<'a>(b: &'a Value, k: &str) -> &'a str {
    b.get(k).and_then(Value::as_str).unwrap_or("")
}

fn get(ctx: &Ctx, path: &str, q: &HashMap<String, String>, here: bool) -> Value {
    let lib = &ctx.lib;
    match path {
        "/api/report" => json!({"text": crate::log::report(&crate::discover::load_settings(), lib.len())}),
        "/api/info" => {
            let (ff, fp) = copy::ffmpeg_path();
            let fi = FFMPEG_INSTALL.lock().unwrap().clone();
            let home = paths::home();
            // the music folder chosen in Settings, when it couldn't be opened at start (a shared
            // folder whose computer is off or on another network): the page says so
            let same = |a: &str, b: &str| paths::normcase(a.trim_end_matches(['/', '\\'])) == paths::normcase(b.trim_end_matches(['/', '\\']));
            let music_away = discover::setting_str("music").filter(|m| !ctx.music_from_cli && !same(m, &lib.root()));
            json!({
                "root": lib.root(), "count": lib.len().saturating_sub(lib.own_copies().len()), "ready": lib.is_ready(), "music_away": music_away,
                "scanning": lib.scanning.load(Ordering::SeqCst), "progress": lib.progress.load(Ordering::Relaxed),
                "scanned": when(lib.scanned_at()), "ffmpeg": ff.is_some() && fp.is_some(), "windows": WINDOWS, "mac": cfg!(target_os = "macos"),
                "version": update::VERSION, "appdir": paths::app_dir(), "datadir": paths::data_dir(), "started": *STARTED, "soulseek": slskd::configured(), "outside": crate::outside::on(), "dj_music": discover::setting_str("dj_music"), "traktor": crate::traktor::collection().ok().flatten().map(|c| c.len()), "mixxx": crate::mixxx::collection().ok().flatten().map(|c| c.len()), "serato": crate::serato::collection().ok().flatten().map(|c| c.len()), "rekordbox": crate::rekordbox_app::collection().ok().flatten().map(|c| c.len()), "virtualdj": crate::virtualdj::collection().ok().flatten().map(|c| c.len()), "engine": crate::enginedj::collection().ok().flatten().map(|c| c.len()), "puppi3": Some(crate::puppi3data::results().len()).filter(|n| *n > 0), "engine_versions": crate::enginestick::VERSIONS.iter().map(|v| [v.0, v.1]).collect::<Vec<_>>(), "decks": crate::decks::view(), "buy": buy_stores(), "ffmpeg_installing": fi.0, "ffmpeg_log": fi.1,
                "home": home, "dest": ctx.dest.clone().unwrap_or_default(),
                // opened on the computer dubplate runs on (settings, rekordbox sticks and updates
                // only work there)
                "here": here, "port": ctx.port,
                "example": join(&join(&home, "Desktop"), "My songs"),
            })
        }
        "/api/ls" => list_dir(q.get("path").map(String::as_str).unwrap_or("~")),
        // the sticks plugged into this computer, and what's on them
        "/api/sticks" => json!({"sticks": crate::sticks::plugged_in().iter().map(|p| crate::sticks::info(p)).collect::<Vec<_>>()}),
        "/api/stick/format" if crate::docker::on() => json!({"error": crate::docker::FORMAT}),
        "/api/stick/format" => {
            let raw = q.get("path").map(String::as_str).unwrap_or("").trim();
            match crate::format::inspect(&rekordbox::stick_path(raw), &format_keep(ctx)) {
                Ok(d) => json!({"drive": d}),
                Err(e) => json!({"error": e}),
            }
        }
        "/api/stick" => {
            let raw = q.get("path").map(String::as_str).unwrap_or("").trim();
            if raw.is_empty() {
                json!({"error": "Choose a stick or a folder."})
            } else {
                serde_json::to_value(crate::sticks::info(&rekordbox::stick_path(raw))).unwrap_or(json!({}))
            }
        }
        "/api/settings" => settings_view(ctx),
        "/api/views" => json!({"views": crate::views::load()}),
        "/api/genres/job" => json!(crate::genres::job()),
        "/api/jobs" => jobs_view(ctx),
        "/api/outside/job" => json!(crate::outside::job()),
        "/api/slskd/transfers" => match slskd::Conn::from_settings().and_then(|c| c.transfers()) {
            Ok(t) => json!({"transfers": t}),
            Err(e) => json!({"error": e}),
        },
        "/api/slskd/searches" => searches_view(),
        p if p.starts_with("/api/slskd/search/") => search_status(&p["/api/slskd/search/".len()..]),
        "/api/update/status" => {
            // only this computer can make dubplate ask GitHub right away
            serde_json::to_value(update::status(here && q.contains_key("check"))).unwrap_or(json!({}))
        }
        p if p.starts_with("/api/rbjob/") => {
            let id = &p["/api/rbjob/".len()..];
            match RB_JOBS.lock().unwrap().get(id) {
                Some(j) => serde_json::to_value(j).unwrap(),
                None => json!({"error": "not found"}),
            }
        }
        "/api/stick/playlist" => {
            let raw = q.get("stick").map(String::as_str).unwrap_or("").trim();
            let id = q.get("id").and_then(|i| i.parse::<u32>().ok());
            match id.filter(|_| !raw.is_empty()) {
                None => json!({"error": "Choose a playlist on a stick."}),
                Some(id) => match crate::sticks::playlist_songs(&rekordbox::stick_path(raw), id) {
                    Ok(songs) => json!({"songs": songs}),
                    Err(e) => json!({"error": crate::rekordbox::sentence(&e)}),
                },
            }
        }
        // Set: what Mixxx is playing (its history as it grows)
        "/api/mixxx/live" => crate::mixxx::live(),
        // Settings → DJ apps → Mixxx: your sets, as a list Mixxx shows
        "/api/mixxx/sets" => crate::sets::view(lib, None),
        // Set → Your sets
        "/api/sets" => crate::sets::mine_view(lib),
        "/api/stick/history" => {
            let raw = q.get("stick").map(String::as_str).unwrap_or("").trim();
            if raw.is_empty() {
                json!({"history": []})
            } else {
                match crate::sticks::history(&rekordbox::stick_path(raw)) {
                    Ok(h) => json!({"history": h}),
                    Err(e) => json!({"error": crate::rekordbox::sentence(&e)}),
                }
            }
        }
        "/api/stick/backups" => {
            let raw = q.get("stick").map(String::as_str).unwrap_or("").trim();
            if raw.is_empty() {
                json!({"backups": [], "rekordbox": false})
            } else {
                let stick = rekordbox::stick_path(raw);
                let sizes = rekordbox::backup_sizes(&stick);
                let names: Vec<String> = sizes.iter().map(|(b, _)| b.clone()).collect();
                // past 10, the ways to tidy them up and what each one deletes (nothing is deleted unasked)
                let protect = undo_backup(&stick);
                let tidy: Vec<Value> = if names.len() > rekordbox::KEEP_BACKUPS {
                    [10, 5, 3, 2]
                        .into_iter()
                        .filter(|k| *k < names.len())
                        .map(|k| {
                            let gone = rekordbox::tidy_plan(&names, k, &protect.iter().map(String::as_str).collect::<Vec<_>>());
                            let bytes: u64 = sizes.iter().filter(|(b, _)| gone.contains(b)).map(|(_, s)| s).sum();
                            json!({"keep": k, "gone": gone, "size": human(bytes)})
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                let total: u64 = sizes.iter().map(|(_, s)| s).sum();
                json!({"backups": names, "rekordbox": rekordbox::has_library(&stick), "size": human(total), "tidy": tidy, "protect": protect})
            }
        }
        "/api/changes" => crate::changes::view(&crate::changes::list()),
        "/api/puppi3" => {
            let mut v = crate::puppi3::status();
            v["results"] = crate::puppi3data::status();
            v
        }
        "/api/tags/job" => TAGJOB.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().map_or(json!({}), |j| serde_json::to_value(j).unwrap_or_default()),
        "/api/tags/lookup/job" => LOOKJOB.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().map_or(json!({}), |j| serde_json::to_value(j).unwrap_or_default()),
        p if p.starts_with("/api/job/") => {
            let id = &p["/api/job/".len()..];
            match JOBS.lock().unwrap().get(id) {
                Some(j) => serde_json::to_value(j).unwrap(),
                None => json!({"error": "not found"}),
            }
        }
        _ => json!({"error": "not found"}),
    }
}

fn list_dir(raw: &str) -> Value {
    if WINDOWS && raw.is_empty() {
        // "This PC": the drives
        let drives: Vec<Value> = ('A'..='Z')
            .filter(|d| logical_drives() & (1 << (*d as u32 - 'A' as u32)) != 0)
            .map(|d| format!("{d}:\\"))
            .map(|d| json!({"name": d, "path": d}))
            .collect();
        return json!({"path": "", "parent": null, "free": "", "dirs": drives});
    }
    let p = paths::abspath(&paths::expanduser(if raw.is_empty() { "~" } else { raw }));
    let ex = nearest_existing(&p);
    let mut names: Vec<String> = match std::fs::read_dir(&ex) {
        Ok(rd) => rd
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.') && !n.starts_with('$'))
            .collect(),
        Err(e) => return json!({"path": ex, "dirs": [], "error": e.to_string()}),
    };
    names.sort_by_key(|n| n.to_lowercase());
    names.truncate(500);
    let up = paths::dirname(&ex);
    let parent = if up == ex || up.is_empty() {
        if WINDOWS {
            Value::from("")
        } else {
            Value::Null
        } // top of a drive
    } else {
        Value::from(up)
    };
    json!({
        "path": ex, "exists": ex == p, "parent": parent,
        "dirs": names.iter().map(|n| json!({"name": n, "path": join(&ex, n)})).collect::<Vec<_>>(),
        "free": human(free_space(&ex)),
    })
}

/// free space on the drive holding p
pub fn free_space(p: &str) -> u64 {
    disk_space(p).0
}

/// (free, total) bytes on the drive holding p; u64::MAX / 0 when the system can't tell
pub fn disk_space(p: &str) -> (u64, u64) {
    #[cfg(unix)]
    {
        let Ok(c) = std::ffi::CString::new(p) else {
            return (u64::MAX, 0);
        };
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: c is a valid C string and st a properly sized, writable statvfs
        if unsafe { libc::statvfs(c.as_ptr(), &mut st) } == 0 {
            #[allow(clippy::unnecessary_cast)] // the field types differ between systems
            return (st.f_bavail as u64 * st.f_frsize as u64, st.f_blocks as u64 * st.f_frsize as u64);
        }
        (u64::MAX, 0)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let w: Vec<u16> = std::ffi::OsStr::new(p)
            .encode_wide()
            .chain(Some(0))
            .collect();
        let (mut free, mut total): (u64, u64) = (0, 0);
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                w.as_ptr(),
                &mut free,
                &mut total,
                std::ptr::null_mut(),
            )
        };
        if ok != 0 {
            (free, total)
        } else {
            (u64::MAX, 0)
        }
    }
}

/// which drive letters exist, without touching the drives (an empty card reader would
/// otherwise make Windows complain)
pub fn logical_drives() -> u32 {
    #[cfg(windows)]
    {
        unsafe { GetLogicalDrives() }
    }
    #[cfg(not(windows))]
    {
        0
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetLogicalDrives() -> u32;
    fn GetDiskFreeSpaceExW(
        dir: *const u16,
        free_to_caller: *mut u64,
        total: *mut u64,
        total_free: *mut u64,
    ) -> i32;
}

#[derive(Debug, PartialEq)]
enum Range {
    Full,
    Part(u64, u64),
    Unsatisfiable,
}

/// one "Range: bytes=..." (RFC 9110). Anything we don't understand -> the whole file.
fn parse_range(h: Option<&str>, size: u64) -> Range {
    let Some(r) = h.and_then(|h| h.trim().strip_prefix("bytes=")) else {
        return Range::Full;
    };
    if r.contains(',') {
        return Range::Full; // several ranges: sending everything is allowed
    }
    let Some((a, b)) = r.split_once('-') else {
        return Range::Full;
    };
    let (a, b) = (a.trim(), b.trim());
    let num = |x: &str| {
        x.parse::<u64>()
            .ok()
            .filter(|_| x.bytes().all(|c| c.is_ascii_digit()))
    };
    let (start, end) = if a.is_empty() {
        // the last n bytes
        let Some(n) = num(b) else { return Range::Full };
        if n == 0 || size == 0 {
            return Range::Unsatisfiable;
        }
        (size - n.min(size), size - 1)
    } else {
        let Some(start) = num(a) else {
            return Range::Full;
        };
        let end = if b.is_empty() {
            u64::MAX
        } else {
            match num(b) {
                Some(e) if e >= start => e,
                _ => return Range::Full, // invalid: ignore it
            }
        };
        if start >= size {
            return Range::Unsatisfiable;
        }
        (start, end.min(size - 1))
    };
    Range::Part(start, end)
}

fn play(ctx: &Ctx, req: tiny_http::Request, p: &str) {
    let Some(p) = library_file(ctx, p) else {
        let _ = req.respond(json_response(404, &json!({"error": "not found"})));
        return;
    };
    let p = p.as_str();
    let ctype = match paths::splitext(p).1.to_lowercase().as_str() {
        ".mp3" => "audio/mpeg",
        ".flac" => "audio/flac",
        ".m4a" => "audio/mp4",
        ".opus" | ".ogg" => "audio/ogg",
        ".wav" => "audio/wav",
        _ => "application/octet-stream",
    };
    send_file(req, p, ctype);
}

/// a file, whole or the part asked for (the page's player asks for parts as it seeks)
fn send_file(req: tiny_http::Request, p: &str, ctype: &str) {
    let Ok(mut f) = std::fs::File::open(p) else {
        let _ = req.respond(json_response(404, &json!({"error": "not found"})));
        return;
    };
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    let (start, end, code) = match parse_range(header(&req, "Range"), size) {
        Range::Full => (0, size.saturating_sub(1), 200),
        Range::Part(a, b) => (a, b, 206),
        Range::Unsatisfiable => {
            let r = Response::empty(StatusCode(416)).with_header(
                Header::from_bytes("Content-Range", format!("bytes */{size}")).unwrap(),
            );
            let _ = req.respond(r);
            return;
        }
    };
    let len = if size == 0 { 0 } else { end - start + 1 };
    let _ = f.seek(SeekFrom::Start(start));
    let mut headers = vec![
        Header::from_bytes("Content-Type", ctype).unwrap(),
        Header::from_bytes("Accept-Ranges", "bytes").unwrap(),
    ];
    if code == 206 {
        headers.push(
            Header::from_bytes("Content-Range", format!("bytes {start}-{end}/{size}")).unwrap(),
        );
    }
    let resp = Response::new(
        StatusCode(code),
        headers,
        f.take(len),
        Some(len as usize),
        None,
    );
    let _ = req.respond(resp);
}

pub(crate) fn decode_b64(s: &str) -> Vec<u8> {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut val = [255u8; 256];
    for (i, c) in T.iter().enumerate() {
        val[*c as usize] = i as u8;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = val[c as usize];
        if v == 255 {
            continue;
        }
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

/// a session played from a stick as a playlist to download (.m3u8 for Mixxx or any app, Traktor
/// .nml, rekordbox .xml), naming the library's own files: the songs found in the library for
/// sure; the rest are left out (Open as a Set finds them)
fn history_playlist(ctx: &Ctx, b: &Value) -> Value {
    let stick = rekordbox::stick_path(s(b, "stick"));
    let fmt = match s(b, "format") {
        "nml" => crate::playlists::Format::Traktor,
        "xml" => crate::playlists::Format::Rekordbox,
        _ => crate::playlists::Format::Mixxx,
    };
    let id = b.get("id").and_then(Value::as_i64);
    let session = match crate::sticks::history(&stick) {
        Ok(h) => h.into_iter().find(|p| Some(p.id) == id),
        Err(e) => return json!({"error": crate::rekordbox::sentence(&e)}),
    };
    let Some(session) = session else {
        return json!({"error": "That session isn't on the stick any more. Look again."});
    };
    let prefer = Some(s(b, "prefer")).filter(|p| !p.is_empty()).unwrap_or("flac");
    ctx.lib.wait_ready();
    let view = ctx.lib.view();
    let (mut songs, mut left) = (Vec::new(), Vec::new());
    for x in &session.songs {
        let label = if x.artist.is_empty() { x.title.clone() } else { format!("{} - {}", x.artist, x.title) };
        let req = library::Request { label: Some(label.clone()), artist: x.artist.clone(), title: x.title.clone(), album: x.album.clone(), ..Default::default() };
        let r = view.match_one(&req, prefer);
        match r.file.filter(|_| r.status == "found") {
            Some(f) => songs.push(crate::traktor::Song { path: f.path.clone(), src: f.path, artist: f.artist, title: f.title, album: f.album, size: f.size, loc: None }),
            None => left.push(label),
        }
    }
    drop(view);
    if songs.is_empty() {
        return json!({"error": "None of these songs are in your library as they are. Open it as a Set to look for them."});
    }
    let music = discover::setting_str("music").filter(|_| !ctx.music_from_cli).unwrap_or_else(|| ctx.lib.root());
    let n = songs.len();
    let (file, body, away) = crate::playlists::download(&session.name, songs, fmt, &music);
    json!({"file": file, "body": body, "songs": n, "left": left, "away": away.len()})
}

/// everything running, for the page's job bar: the library being read, the analysis, genres
/// and songs from outside being looked up, copies, sticks being made, Soulseek searches
/// folders a stick being formatted must not hold
fn format_keep(ctx: &Ctx) -> Vec<(&'static str, String)> {
    let mut v = vec![("your music folder", ctx.lib.root())];
    // and every folder the library is read from (Also look in…)
    for r in ctx.lib.roots() {
        v.push(("a folder your library is read from", r));
    }
    if let Some(m) = discover::setting_str("music") {
        v.push(("your music folder", m));
    }
    for k in ["dj_music", "share_music", "move_downloads"] {
        if let Some(m) = discover::setting_str(k) {
            v.push(("a folder in dubplate's settings", m));
        }
    }
    v.push(("dubplate's own folder", crate::paths::app_dir()));
    v.push(("dubplate's data folder", crate::paths::data_dir()));
    if let Ok(e) = std::env::current_exe() {
        v.push(("dubplate itself", e.to_string_lossy().into_owned()));
    }
    v
}

/// Sticks → Format this stick as FAT32 (MBR), once the user typed "confirm"
fn format_stick(ctx: &Ctx, b: &Value) -> Value {
    if crate::docker::on() {
        return json!({"error": crate::docker::FORMAT});
    }
    let path = rekordbox::stick_path(s(b, "path"));
    if s(b, "confirm").trim().to_lowercase() != crate::format::CONFIRM {
        return json!({"error": format!("Type {} to format the stick.", crate::format::CONFIRM)});
    }
    let norm = |p: &str| paths::normcase(p.trim_end_matches(['/', '\\']));
    let root = norm(&path);
    let on = |p: &str| norm(p) == root || norm(p).starts_with(&format!("{root}{}", std::path::MAIN_SEPARATOR));
    let busy = JOBS.lock().unwrap().values().any(|j| !j.finished && on(&j.dest)) || RB_JOBS.lock().unwrap().values().any(|j| !j.finished && on(&j.stick));
    if busy {
        return json!({"error": "dubplate is still writing to this stick: wait for that to finish."});
    }
    if RESTART_PENDING.load(std::sync::atomic::Ordering::SeqCst) {
        return json!({"error": RESTARTING});
    }
    if FORMATTING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return json!({"error": "A stick is being formatted: wait for that to finish."});
    }
    // (a bug anywhere in it mustn't leave FORMATTING on: a restart would wait for ever)
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| format_now(ctx, &path, b, &on))).unwrap_or_else(|_| json!({"error": "dubplate hit a bug formatting the stick: look at it again before using it."}));
    FORMATTING.store(false, std::sync::atomic::Ordering::SeqCst);
    r
}

fn format_now(ctx: &Ctx, path: &str, b: &Value, on: &dyn Fn(&str) -> bool) -> Value {
    let shown = crate::format::Shown { dev: s(b, "dev"), size: b.get("size").and_then(Value::as_u64).unwrap_or(0), id: s(b, "id") };
    match crate::format::format(path, &shown, s(b, "label"), &format_keep(ctx)) {
        Ok(new) => {
            // what was written to it is gone: nothing there to undo
            for c in crate::changes::list().iter().filter(|c| c.undone.is_none() && on(&c.dest)) {
                crate::changes::mark_undone(&c.id, "The stick was formatted after this.");
            }
            json!({"ok": true, "stick": crate::sticks::info(&new)})
        }
        Err(e) => json!({"error": e}),
    }
}

fn jobs_view(ctx: &Ctx) -> Value {
    let copies: Vec<Value> = JOBS
        .lock()
        .unwrap()
        .iter()
        .map(|(id, j)| json!({"id": id, "dest": j.dest, "n": j.n, "total": j.total, "finished": j.finished, "errors": j.errors.len()}))
        .collect();
    let sticks: Vec<Value> = RB_JOBS
        .lock()
        .unwrap()
        .iter()
        .map(|(id, j)| json!({"id": id, "stick": j.stick, "name": j.name, "stage": j.progress.stage, "done": j.progress.done, "total": j.progress.total, "finished": j.finished, "error": j.error}))
        .collect();
    // the songs still waiting or being searched (after Stop, a job counts as done while its
    // song being searched finishes, so by each song, not by job)
    let searching: usize = SEARCHES
        .lock()
        .unwrap()
        .values()
        .map(|(j, _)| j.items.values().filter(|it| matches!(it.state.as_str(), "waiting" | "searching")).count())
        .sum();
    json!({
        "scan": {"running": ctx.lib.scanning.load(Ordering::SeqCst), "progress": ctx.lib.progress.load(Ordering::Relaxed)},
        "analysis": crate::analysis::job(), "genres": crate::genres::job(), "outside": crate::outside::job(),
        "copies": copies, "sticks": sticks, "searching": searching,
    })
}

/// Set's "Playlist file": the ticked songs where they are in the library, as a playlist to
/// download (nothing is copied): .m3u8 for Mixxx or any app, Traktor .nml, rekordbox .xml,
/// VirtualDJ .vdjfolder
fn set_playlist(ctx: &Ctx, b: &Value) -> Value {
    let fmt = match s(b, "format") {
        "nml" => crate::playlists::Format::Traktor,
        "xml" => crate::playlists::Format::Rekordbox,
        "vdjfolder" => crate::playlists::Format::VirtualDJ,
        _ => crate::playlists::Format::Mixxx,
    };
    let songs: Vec<crate::traktor::Song> = b
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|it| {
            let f = |k: &str| it.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let src = f("src");
            // reachable from the network: only songs from the library
            let src = if ctx.local_only { Some(src) } else { library_file(ctx, &src) };
            let src = src.filter(|p| paths::isfile(p))?;
            let size = std::fs::metadata(paths::longp(&src)).map_or(0, |m| m.len());
            Some(crate::traktor::Song { path: src.clone(), src, artist: f("artist"), title: f("title"), album: f("album"), size, loc: None })
        })
        .collect();
    if songs.is_empty() {
        return json!({"error": "None of the ticked songs are in your library."});
    }
    let music = discover::setting_str("music").filter(|_| !ctx.music_from_cli).unwrap_or_else(|| ctx.lib.root());
    let n = songs.len();
    let (file, body, away) = crate::playlists::download(s(b, "name"), songs, fmt, &music);
    json!({"file": file, "body": body, "songs": n, "away": away.len()})
}

/// the Library's song panel: the song's other versions in the library (as Set's menu offers
/// them) and the copies dubplate made of it that are still there
fn song_info(ctx: &Ctx, b: &Value) -> Value {
    let path = s(b, "path");
    let view = ctx.lib.view();
    let Some(t) = view.file(path) else {
        return json!({"error": "That song isn't in your library any more. Look for new songs."});
    };
    let req = library::Request { artist: t.artist.clone(), title: t.title.clone(), ..Default::default() };
    let r = view.match_one(&req, "any");
    let mut seen = std::collections::HashSet::from([t.path.clone()]);
    let versions: Vec<library::PubFile> = r.file.into_iter().chain(r.alternatives).filter(|f| seen.insert(f.path.clone())).collect();
    drop(view);
    json!({"versions": versions, "copies": copy::Ledger::where_is(path)})
}

fn post(ctx: &Ctx, path: &str, b: &Value) -> (Value, bool) {
    let lib = &ctx.lib;
    let v = match path {
        "/api/mixxx/sets" => crate::sets::view(lib, b.get("forget").and_then(Value::as_str)),
        "/api/sets/get" => crate::sets::mine_get(lib, s(b, "id"), s(b, "dest")),
        "/api/sets/delete" => crate::sets::mine_delete(s(b, "id")),
        "/api/sets/save" => {
            // dubplate open to the network: a file is kept only when it's in the library (the set
            // goes into the file Mixxx reads), as for copies
            let file = |p: String| if p.is_empty() || ctx.local_only { p } else { library_file(ctx, &p).unwrap_or_default() };
            let song = |x: &Value| {
                let g = |k: &str| x.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
                let path = file(g("path"));
                crate::sets::SetSong { guess: !path.is_empty() && x.get("guess").and_then(Value::as_bool).unwrap_or(false), path, artist: g("artist"), title: g("title"), album: g("album"), label: g("label") }
            };
            let songs = b.get("songs").and_then(Value::as_array).into_iter().flatten().map(song).collect();
            // (how it's played, and its spares: left as they were when the page doesn't say)
            let play = b.get("play").map(crate::sets::Play::from_json);
            let spares = b.get("spares").and_then(Value::as_object).map(|o| {
                o.iter()
                    .take(crate::sets::MAX_SONGS)
                    .map(|(k, v)| (file(k.trim().to_string()), v.as_array().into_iter().flatten().take(crate::sets::MAX_SPARES).map(song).collect()))
                    .collect()
            });
            crate::sets::mine_save_with(s(b, "id"), s(b, "name"), songs, play, spares)
        }
        "/api/settings" => match save_settings(lib, b) {
            Ok(()) => settings_view(ctx),
            Err(e) => json!({"error": e}),
        },
        "/api/slskd/test" => {
            // test what's typed in (before saving), or what's saved
            let conn = match (
                b.get("url").and_then(Value::as_str),
                b.get("key")
                    .and_then(Value::as_str)
                    .filter(|k| !k.is_empty()),
            ) {
                (Some(u), Some(k)) => Ok(slskd::Conn::new(u, k)),
                // the saved key only ever goes to the saved address
                (Some(u), None) => {
                    let saved = discover::setting_str("slskd_url")
                        .unwrap_or_else(|| slskd::default_url().into());
                    if u.trim().trim_end_matches('/') == saved.trim_end_matches('/') {
                        slskd::Conn::from_settings()
                    } else {
                        Err("Enter the API key for this address (the saved key is only used with the saved address).".to_string())
                    }
                }
                _ => slskd::Conn::from_settings(),
            };
            match conn.and_then(|c| c.test()) {
                Ok(v) => v,
                Err(e) => json!({"error": e}),
            }
        }
        "/api/slskd/search" => start_search(b),
        "/api/slskd/download" => {
            let items: Vec<(String, String, u64)> = b
                .get("items")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|i| {
                            Some((
                                i.get("username")?.as_str()?.to_string(),
                                i.get("filename")?.as_str()?.to_string(),
                                i.get("size")?.as_u64()?,
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if items.is_empty() {
                json!({"error": "Nothing selected to download."})
            } else {
                match slskd::Conn::from_settings() {
                    Err(e) => json!({"error": e}),
                    Ok(c) => {
                        // per song: queued, or why not (a failing sender doesn't stop the others)
                        let r = c.download(&items);
                        json!({"results": r.into_iter().map(|x| match x {
                            Ok(()) => json!({"ok": true}),
                            Err(e) => json!({"error": e}),
                        }).collect::<Vec<_>>()})
                    }
                }
            }
        }
        "/api/rescan" => {
            lib.start_scan();
            json!({"started": true})
        }
        "/api/match" => {
            let source = s(b, "source");
            // a set built in Set marks the files that are a best guess for their line
            let guessed: Vec<bool> = if matches!(source, "mixxx" | "serato" | "rekordbox" | "virtualdj" | "engine") {
                Vec::new()
            } else {
                b.get("songs").and_then(Value::as_array).map(|l| l.iter().map(|x| x.get("guess").and_then(Value::as_bool).unwrap_or(false)).collect()).unwrap_or_default()
            };
            let reqs = if matches!(source, "mixxx" | "serato" | "rekordbox" | "virtualdj" | "engine") {
                // a playlist or crate from the Mixxx, Serato, rekordbox, VirtualDJ or Engine DJ library (Settings → DJ apps)
                let (app, what, lists) = match source {
                    "mixxx" => ("Mixxx", "playlists or crates", crate::mixxx::playlists()),
                    "serato" => ("Serato", "crates", crate::serato::crates()),
                    "virtualdj" => ("VirtualDJ", "lists", crate::virtualdj::playlists()),
                    "engine" => ("Engine DJ", "playlists", crate::enginedj::playlists()),
                    _ => ("rekordbox", "playlists", crate::rekordbox_app::playlists()),
                };
                let nml = match lists {
                    Ok(Some(n)) => n,
                    Ok(None) => return (json!({"error": format!("No {app} library found on this computer. Choose its folder in Settings → DJ apps.")}), false),
                    Err(e) => return (json!({"error": crate::rekordbox::sentence(&e)}), false),
                };
                let pl = Some(s(b, "playlist")).filter(|p| !p.is_empty());
                let r = crate::traktor::playlist_rows(&nml, pl).map_err(|e| if e == crate::traktor::NO_LISTS { format!("{app} has no {what} with songs in them.") } else { e });
                if matches!(&r, Err(e) if e == crate::traktor::CHOOSE) {
                    let pls = crate::traktor::playlists_with_songs(&nml);
                    return (json!({"choose": pls.iter().map(|(name, k)| json!({"name": name, "songs": k})).collect::<Vec<_>>(), "app": app}), false);
                }
                r
            } else if let Some(list) = b.get("songs").and_then(Value::as_array) {
                // songs added to the set by name (found outside the library), looked for again
                Ok(list
                    .iter()
                    .enumerate()
                    .map(|(i, x)| {
                        let g = |k: &str| x.get(k).and_then(Value::as_str).unwrap_or("").trim().to_string();
                        let (artist, title, given) = (g("artist"), g("title"), g("label"));
                        let label = if !given.is_empty() {
                            given.clone()
                        } else if artist.is_empty() {
                            title.clone()
                        } else {
                            format!("{artist} - {title}")
                        };
                        // a line that had no artist and title (a set built in Set keeps it as it was)
                        let raw = if title.is_empty() { given } else { String::new() };
                        // the file, when the list knows it (Mixxx's history and sets built in Set do)
                        library::Request { row: json!(i + 1), label: Some(label), artist, title, album: g("album"), path: g("path"), raw }
                    })
                    .collect())
            } else if let Some(t) = b.get("text").and_then(Value::as_str) {
                let f = Some(s(b, "filename"))
                    .filter(|f| !f.is_empty())
                    .unwrap_or("pasted.txt");
                lists::read_rows(f, t.as_bytes())
            } else {
                let from_traktor = s(b, "source") == "traktor";
                let f = if from_traktor {
                    "collection.nml"
                } else {
                    Some(s(b, "filename")).filter(|f| !f.is_empty()).unwrap_or("list.csv")
                };
                // "source": "traktor" = the Traktor collection dubplate knows (Settings → DJ apps)
                let data = if from_traktor {
                    match crate::traktor::collection_file() {
                        Ok(Some(file)) => match std::fs::read(&file) {
                            Ok(d) => d,
                            Err(e) => return (json!({"error": format!("Couldn't read {file} ({e})")}), false),
                        },
                        Ok(None) => return (json!({"error": "No Traktor collection found on this computer. Choose its folder in Settings → DJ apps."}), false),
                        Err(e) => return (json!({"error": crate::rekordbox::sentence(&e)}), false),
                    }
                } else {
                    decode_b64(s(b, "data"))
                };
                let pl = Some(s(b, "playlist")).filter(|p| !p.is_empty());
                let r = lists::read_list(f, &data, pl);
                if matches!(&r, Err(e) if e == crate::traktor::CHOOSE) {
                    // a Traktor file with several playlists: the page asks which
                    let n = crate::traktor::parse(&lists::decode(&data)).unwrap_or_default();
                    let pls = crate::traktor::playlists_with_songs(&n);
                    return (json!({"choose": pls.iter().map(|(name, k)| json!({"name": name, "songs": k})).collect::<Vec<_>>()}), false);
                }
                r
            };
            match reqs {
                Err(e) => json!({"error": format!("Couldn't read that file: {e}")}),
                Ok(r) if r.is_empty() => json!({"error": "No songs found in that list."}),
                Ok(reqs) => {
                    let prefer = Some(s(b, "prefer"))
                        .filter(|p| !p.is_empty())
                        .unwrap_or("flac");
                    lib.wait_ready(); // first-ever run: wait until the library has been read
                    let view = lib.view();
                    let mut results: Vec<_> = reqs.iter().map(|r| view.match_one(r, prefer)).collect();
                    drop(view);
                    // found by the file the set names, which was a best guess for its line: still one
                    for ((r, q), _) in results.iter_mut().zip(&reqs).zip(&guessed).filter(|(_, g)| **g) {
                        if r.status == "found" && r.file.as_ref().is_some_and(|f| crate::paths::normcase(&f.path) == crate::paths::normcase(q.path.trim())) {
                            r.status = "guess".into();
                        }
                    }
                    // which ones a DJ app already has (a broken collection only loses this mark)
                    let (apps, _) = crate::mixxx::dj_collections();
                    for r in &mut results {
                        if let Some(f) = &r.file {
                            r.in_app = apps.iter().find(|(_, c)| c.has(&f.path, f.size, &f.artist, &f.title)).map(|(n, _)| n.to_string());
                            r.in_traktor = r.in_app.is_some();
                        }
                    }
                    let traktor = apps.iter().find(|(n, _)| *n == "Traktor");
                    // BPM, key and loudness of the songs found, where they're analysed
                    let mut facts: serde_json::Map<String, Value> = results
                        .iter()
                        .filter_map(|r| r.file.as_ref())
                        .filter_map(|f| Some((f.path.clone(), serde_json::to_value(crate::analysis::facts_of(&f.path)?).ok()?)))
                        .collect();
                    // on a guest: songs it doesn't have, at the home (crate::homesongs)
                    crate::homesongs::fill_missing(&mut results, &reqs, &mut facts);
                    // what the DJ app knows of each song: colour, hype (puppi3's), genre, stars; what
                    // puppi3's track analyzer heard where it doesn't (crate::puppi3data)
                    let p3 = crate::puppi3data::results();
                    let dj: serde_json::Map<String, Value> = results
                        .iter()
                        .filter_map(|r| r.file.as_ref())
                        .filter_map(|f| {
                            let found = apps.iter().find_map(|(n, c)| c.find(&f.path, f.size).map(|e| (*n, e)));
                            let secs = facts.get(&f.path).and_then(|v| v.get("secs")).and_then(Value::as_f64).map(|s| s as f32);
                            let hers = p3.of(&f.path, secs);
                            if found.is_none() && hers.is_none() {
                                return None;
                            }
                            let e = found.map(|f| f.1);
                            let color = e.map_or(0, |e| e.color);
                            let color = if color > 0 { color } else { hers.map_or(0, |h| h.color) };
                            let hype = e.and_then(crate::traktor::Entry::hype).or(hers.and_then(|h| h.hype));
                            // (its genre only for a song known to have none, in the DJ app or the file:
                            // one not analysed yet may have a tag)
                            let no_tag = facts.get(&f.path).and_then(|v| v.get("genre")).and_then(Value::as_str).is_some_and(|g| g.trim().is_empty());
                            let genre = e
                                .map(|e| e.genre.as_str())
                                .filter(|g| !g.trim().is_empty())
                                .or(hers.filter(|_| no_tag).map(|h| h.genre.as_str()))
                                .unwrap_or("");
                            Some((f.path.clone(), json!({"app": found.map(|f| f.0), "color": color, "hype": hype, "genre": genre, "rating": e.map_or(0, |e| e.rating)})))
                        })
                        .collect();
                    json!({"results": results, "traktor": traktor.is_some(), "facts": facts, "dj": dj})
                }
            }
        }
        // remember (or forget, with no path) which library file a song of the list is
        "/api/pick" => {
            let ask: library::Ask = b.get("ask").cloned().and_then(|a| serde_json::from_value(a).ok()).unwrap_or_default();
            let path = s(b, "path");
            let r = if path.is_empty() {
                crate::picks::set(&ask.artist, &ask.title, None)
            } else {
                lib.wait_ready();
                let known = lib.view().file(path).map(|f| f.path.clone());
                match known {
                    None => Err("That file isn't in your library folders.".to_string()),
                    Some(p) => crate::picks::set(&ask.artist, &ask.title, Some(crate::picks::Pick { path: p, how: "pick".into() })),
                }
            };
            match r {
                Ok(()) => json!({"ok": true}),
                Err(e) => json!({"error": e}),
            }
        }
        // your note on a song (empty: none), for rekordbox sticks' comment
        "/api/note" => {
            lib.wait_ready();
            let known = lib.view().file(s(b, "path")).map(|f| f.path.clone());
            match known {
                None => json!({"error": "That file isn't in your library folders."}),
                Some(p) => match crate::notes::set(&p, s(b, "note")) {
                    Ok(note) => json!({"ok": true, "note": note}),
                    Err(e) => json!({"error": e}),
                },
            }
        }
        // a saved Library view kept or forgotten
        "/api/views" => match crate::views::change(b) {
            Ok(v) => json!({"ok": true, "views": v}),
            Err(e) => json!({"error": e}),
        },
        // your BPM for a song the analysis heard wrong (null: the analysis's again)
        "/api/bpm" => {
            lib.wait_ready();
            let known = lib.view().file(s(b, "path")).map(|f| f.path.clone());
            match known {
                None => json!({"error": "That file isn't in your library folders."}),
                Some(p) => match crate::bpmfix::set(&p, b.get("bpm").and_then(Value::as_f64)) {
                    // (and the one it's at now: yours, else puppi3's, else the one heard)
                    Ok(bpm) => {
                        let heard = crate::analysis::heard_facts(&p);
                        let size = std::fs::metadata(crate::paths::longp(&p)).map_or(0, |m| m.len());
                        let now = heard.as_ref().and_then(|f| crate::analysis::tempo_of(&p, size, f));
                        json!({"ok": true, "bpm": bpm, "heard": heard.map(|f| f.bpm), "now": now.map(|t| t.0), "p3": now.is_some_and(|t| t.1)})
                    }
                    Err(e) => json!({"error": e}),
                },
            }
        }
        "/api/search" => {
            lib.wait_ready();
            let prefer = Some(s(b, "prefer"))
                .filter(|p| !p.is_empty())
                .unwrap_or("flac");
            json!({"files": lib.view().search(s(b, "q"), prefer)})
        }
        "/api/copy" => start_copy(ctx, b),
        // the folder browser: a new folder, renaming one
        "/api/mkdir" => match crate::folders::make(s(b, "parent"), s(b, "name")) {
            Ok(p) => json!({"path": p}),
            Err(e) => json!({"error": e}),
        },
        "/api/rename" => {
            let busy: Vec<String> = JOBS.lock().unwrap().values().filter(|j| !j.finished).map(|j| j.dest.clone()).collect();
            let mut keep = lib.roots();
            keep.push(paths::app_dir());
            keep.push(paths::data_dir());
            if RB_BUSY.load(std::sync::atomic::Ordering::SeqCst) {
                json!({"error": "A stick is being made right now. Rename the folder once that's done."})
            } else {
                match crate::folders::rename(s(b, "path"), s(b, "name"), &keep, &busy) {
                    Ok(p) => json!({"path": p, "playlists": crate::folders::playlists_in(&p)}),
                    Err(e) => json!({"error": e}),
                }
            }
        }
        // BPM, key and loudness (the Library view)
        "/api/analysis/library" => crate::analysis::library(lib, b),
        "/api/duplicates" => crate::analysis::duplicates(lib),
        "/api/analysis/start" => {
            let folder = s(b, "folder").trim();
            // or these songs (the ones for a stick that weren't analysed yet)
            let listed: Vec<String> = b.get("paths").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
            let (all, scope) = if folder.is_empty() && listed.is_empty() {
                (lib.file_stamps(), "the whole library".to_string())
            } else {
                let (songs, scope) = if listed.is_empty() {
                    let f = paths::abspath(&paths::expanduser(folder));
                    (crate::sticks::folder_songs(&f, 100_000), f)
                } else {
                    // (the page can name them: "one song" from the song panel)
                    let named = s(b, "scope").trim();
                    (listed, if named.is_empty() { "the songs for the stick".to_string() } else { named.to_string() })
                };
                let stamps = songs
                    .into_iter()
                    .filter_map(|p| if ctx.local_only { Some(p) } else { library_file(ctx, &p) })
                    .filter_map(|p| {
                        let m = std::fs::metadata(paths::longp(&p)).ok()?;
                        let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
                        Some((p, m.len(), t))
                    })
                    .collect();
                (stamps, scope)
            };
            let todo = crate::analysis::todo(&all, &lib.own_copies());
            if todo.is_empty() {
                json!({"started": 0, "message": if all.is_empty() { "There are no songs there." } else { "Every song there is already analysed." }})
            } else {
                match crate::analysis::start(todo, &scope) {
                    Ok(n) => json!({"started": n}),
                    Err(e) => json!({"error": e}),
                }
            }
        }
        // songs that may not sound as good as their files say: of a set or a folder before a
        // stick is made, or of a download just finished ("measure": analysed now if need be)
        "/api/quality" => {
            let folder = s(b, "folder").trim();
            let songs: Vec<String> = if folder.is_empty() {
                b.get("paths").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
            } else {
                crate::sticks::folder_songs(&paths::abspath(&paths::expanduser(folder)), 5000)
            };
            let songs: Vec<String> = songs.into_iter().filter_map(|p| if ctx.local_only { Some(p) } else { library_file(ctx, &p) }).collect();
            crate::analysis::suspects(&songs, b.get("measure").and_then(Value::as_bool).unwrap_or(false))
        }
        "/api/analysis/pause" => {
            crate::analysis::pause(b.get("on").and_then(Value::as_bool).unwrap_or(true));
            json!({"ok": true})
        }
        "/api/analysis/stop" => {
            crate::analysis::stop();
            json!({"ok": true})
        }
        "/api/analysis/fits" => {
            let set: Vec<String> = b.get("paths").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
            let limit = b.get("limit").and_then(Value::as_u64).unwrap_or(20).min(200) as usize;
            crate::analysis::fits(lib, &set, limit)
        }
        "/api/slskd/search/stop" => stop_searches(),
        "/api/genres/check" => check_genres(lib, b),
        "/api/outside/start" => start_outside(ctx, b),
        "/api/outside/stop" => {
            crate::outside::stop();
            json!({"ok": true})
        }
        "/api/genres/stop" => {
            crate::genres::stop();
            json!({"ok": true})
        }
        // finished downloads into the main music folder (Settings → Soulseek), before the
        // library is read again
        "/api/slskd/collect" => {
            let Some(folder) = slskd::move_folder() else { return (json!({"off": true}), false) };
            // slskd's download folder as this computer sees it, and the "also look in" folders
            // (where it is when slskd runs in Docker)
            let own: Vec<String> = slskd::Conn::from_settings()
                .ok()
                .and_then(|c| c.test().ok())
                .and_then(|t| t["downloads_here"].as_str().map(str::to_string))
                .into_iter()
                .collect();
            let extra = discover::setting_list("extra_folders");
            let roots: Vec<String> = own.iter().chain(&extra).cloned().collect();
            let music = lib.root();
            let moved: Vec<Value> = b
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|it| {
                    let g = |k: &str| it.get(k).and_then(Value::as_str).unwrap_or("");
                    let size = it.get("size").and_then(Value::as_u64).unwrap_or(0);
                    match slskd::find_download(g("filename"), size, &own, &extra) {
                        None => json!({"filename": g("filename"), "error": "not found in slskd's download folder (is it in Settings → Music folders → Also look in?)"}),
                        Some(src) => match slskd::collect(&src, &folder, &music, g("artist"), g("title"), &roots) {
                            Ok(to) => json!({"filename": g("filename"), "to": to}),
                            Err(e) => json!({"filename": g("filename"), "error": e}),
                        },
                    }
                })
                .collect();
            json!({"moved": moved, "folder": folder})
        }
        // finished downloads, after the library was read again: which library file each one is
        // ("path" where it was moved to, else by its Soulseek name and size). The first one found
        // for a song (items with "pin") becomes that song's file, unless the user chose one.
        "/api/slskd/found" => {
            let view = lib.view();
            let mut pinned = HashSet::new();
            let items: Vec<Value> = b
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|it| {
                    let g = |k: &str| it.get(k).and_then(Value::as_str).unwrap_or("");
                    let size = it.get("size").and_then(Value::as_u64).unwrap_or(0);
                    let f = if g("path").is_empty() { view.download(g("filename"), size) } else { view.file(g("path")) };
                    let Some(f) = f else { return json!({"in_library": false}) };
                    let (a, t) = (g("artist"), g("title"));
                    let pin = it.get("pin").and_then(Value::as_bool).unwrap_or(false)
                        && crate::picks::key(a, t).is_some_and(|k| pinned.insert(k))
                        && crate::picks::get(a, t).is_none_or(|p| p.how != "pick")
                        && crate::picks::set(a, t, Some(crate::picks::Pick { path: f.path.clone(), how: "download".into() })).is_ok();
                    json!({"in_library": true, "path": f.path, "pinned": pin})
                })
                .collect();
            json!({"items": items})
        }
        "/api/rekordbox" => start_rekordbox(ctx, b),
        "/api/stick/format" => format_stick(ctx, b),
        "/api/stick/restore" => restore_stick(ctx, s(b, "stick"), s(b, "backup"), b.get("force").and_then(Value::as_bool).unwrap_or(false)),
        "/api/changes/undo" => undo_change(ctx, b),
        "/api/data/save" => json!({"name": crate::mydata::file_name(), "data": crate::mydata::bundle()}),
        "/api/data/restore" => {
            let copying = JOBS.lock().unwrap().values().any(|j| !j.finished);
            if copying || RB_BUSY.load(Ordering::SeqCst) || FORMATTING.load(Ordering::SeqCst) || tags_busy() {
                return (json!({"error": "dubplate is busy (copying, making a stick or changing tags). Restore once that's done."}), false);
            }
            return match crate::mydata::restore(b.get("data").unwrap_or(&Value::Null)) {
                Ok(done) => (json!({"ok": true, "restored": done}), true),
                Err(e) => (json!({"error": e}), false),
            };
        }
        "/api/tags" => tags_read(ctx, b),
        "/api/puppi3/install" => crate::puppi3::start_install(),
        "/api/tags/write" => tags_write(ctx, b),
        "/api/tags/apply" => tags_apply(ctx, b),
        "/api/tags/lookup" => tags_lookup(ctx, b),
        "/api/tags/lookup/stop" => {
            crate::lookup::stop();
            json!({"ok": true})
        }
        "/api/stick/backups/tidy" => {
            let stick = rekordbox::stick_path(s(b, "stick"));
            let keep = b.get("keep").and_then(Value::as_u64).unwrap_or(0) as usize;
            if s(b, "stick").trim().is_empty() {
                json!({"error": "Pick your USB stick first."})
            } else if RB_BUSY.swap(true, std::sync::atomic::Ordering::SeqCst) {
                json!({"error": "A rekordbox stick is being written; wait for it to finish."})
            } else {
                let protect = undo_backup(&stick);
                let r = rekordbox::tidy_backups(&stick, keep, &protect.iter().map(String::as_str).collect::<Vec<_>>());
                RB_BUSY.store(false, std::sync::atomic::Ordering::SeqCst);
                match r {
                    Ok((n, bytes)) => json!({"ok": true, "removed": n, "size": human(bytes)}),
                    Err(e) => json!({"error": e}),
                }
            }
        }
        "/api/stick/unlisted/remove" => {
            let stick = rekordbox::stick_path(s(b, "stick"));
            if s(b, "stick").trim().is_empty() {
                json!({"error": "Pick your USB stick first."})
            } else if RB_BUSY.swap(true, std::sync::atomic::Ordering::SeqCst) {
                json!({"error": "A rekordbox stick is being written; wait for it to finish."})
            } else {
                let r = std::panic::catch_unwind(|| rekordbox::remove_unlisted(&stick, &ctx.lib.roots()))
                    .unwrap_or_else(|_| Err("dubplate hit a bug cleaning up the stick".into()));
                RB_BUSY.store(false, std::sync::atomic::Ordering::SeqCst);
                match r {
                    Ok((n, bytes)) => json!({"ok": true, "removed": n, "size": human(bytes)}),
                    Err(e) => json!({"error": rekordbox::plain_or_cleaned(&e)}),
                }
            }
        }
        "/api/stick/history/playlist" => history_playlist(ctx, b),
        "/api/playlist/download" => set_playlist(ctx, b),
        "/api/song" => song_info(ctx, b),
        // hear the mix from one song of a set into the next (crate::mixpreview)
        "/api/mix" => match (library_file(ctx, s(b, "a")), library_file(ctx, s(b, "b"))) {
            (Some(a), Some(nb)) => crate::mixpreview::make(
                &a,
                &nb,
                b.get("tempo").and_then(Value::as_f64).filter(|t| (40.0..=300.0).contains(t)).unwrap_or(0.0),
                b.get("lock").and_then(Value::as_bool).unwrap_or(true),
                b.get("bars").and_then(Value::as_u64).map_or(0, |n| n.min(64) as u16),
            ),
            _ => json!({"error": "A song of the two isn't on this computer: dubplate can only mix songs it has here."}),
        },
        // the song panel's waveform, cues and beat grid (a song of the library only)
        "/api/wave" => match library_file(ctx, s(b, "path")) {
            Some(p) => crate::wave::view(&p, std::fs::metadata(paths::longp(&p)).map_or(0, |m| m.len())),
            None => json!({"error": "That song isn't in your library any more. Look for new songs."}),
        },
        "/api/copied" => {
            let srcs: Vec<String> = b
                .get("srcs")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let found = if s(b, "mode") == "usb" {
                // a stick remembers per playlist folder
                let stick = paths::abspath(&paths::expanduser(s(b, "dest")));
                let folder = copy::usb_folder(&stick, s(b, "usb_name"));
                if s(b, "dest").trim().is_empty() {
                    Default::default()
                } else {
                    Ledger::copied_usb(&stick, &folder, &srcs)
                }
            } else {
                Ledger::copied(s(b, "dest"), &srcs)
            };
            json!({"copied": found.into_keys().collect::<Vec<_>>()})
        }
        "/api/install_ffmpeg" if WINDOWS => {
            let mut st = FFMPEG_INSTALL.lock().unwrap();
            let (ff, fp) = copy::ffmpeg_path();
            if !st.0 && !(ff.is_some() && fp.is_some()) {
                st.0 = true;
                std::thread::spawn(install_ffmpeg);
            }
            json!({"started": true})
        }
        "/api/update/settings" => {
            if let Some(a) = b.get("auto").and_then(Value::as_bool) {
                discover::save_setting("update_auto", Value::from(a));
            }
            json!({"ok": true})
        }
        "/api/update/apply" => {
            return match update::apply() {
                Ok(v) => (json!({"ok": true, "version": v}), true),
                Err(e) => (json!({"error": e}), false),
            }
        }
        "/api/update/rollback" => {
            return match update::rollback() {
                Ok(v) => (json!({"ok": true, "version": v}), true),
                Err(e) => (json!({"error": e}), false),
            }
        }
        _ => json!({"error": "not found"}),
    };
    (v, false)
}

fn install_ffmpeg() {
    let r = copy::quiet(std::process::Command::new("winget").args([
        "install",
        "-e",
        "--id",
        "Gyan.FFmpeg",
        "--scope",
        "user",
        "--accept-package-agreements",
        "--accept-source-agreements",
        "--disable-interactivity",
    ]))
    .output();
    let log = match r {
        Ok(o) => {
            let t = format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            );
            t.chars()
                .rev()
                .take(600)
                .collect::<String>()
                .chars()
                .rev()
                .collect()
        }
        Err(e) => format!("couldn't run winget: {e}"),
    };
    *FFMPEG_INSTALL.lock().unwrap() = (false, log);
}

// ---------------------------------------------------------------------------- settings

/// the shops a missing song can get buy links to (Settings → Buy links), in the order they're
/// shown; the page has their search addresses
const STORES: [&str; 4] = ["bandcamp", "beatport", "juno", "qobuz"];

/// the shops chosen for buy links: all of them until some are chosen
fn buy_stores() -> Vec<String> {
    let settings = discover::load_settings();
    let chosen = settings.get("buy").and_then(Value::as_array);
    STORES.iter().filter(|s| chosen.is_none_or(|c| c.iter().any(|v| v.as_str() == Some(**s)))).map(|s| s.to_string()).collect()
}

/// the shops ticked in Settings → Buy links (ids from STORES), in STORES' order
fn check_buy(v: &Value) -> Result<Vec<String>, String> {
    let list = v.as_array().ok_or("The shops are a list.")?;
    if let Some(bad) = list.iter().find(|x| !x.as_str().is_some_and(|s| STORES.contains(&s))) {
        return Err(format!("Unknown shop: {bad}."));
    }
    Ok(STORES.iter().filter(|s| list.iter().any(|x| x.as_str() == Some(**s))).map(|s| s.to_string()).collect())
}

fn settings_view(ctx: &Ctx) -> Value {
    let lib = &ctx.lib;
    json!({
        "music": lib.root(),
        "music_from_cli": ctx.music_from_cli,
        "docker": crate::docker::on(),
        "extra_folders": discover::setting_list("extra_folders").iter()
            .map(|f| json!({"path": f, "exists": paths::isdir(f)})).collect::<Vec<_>>(),
        "traktor": traktor_view(),
        "mixxx": mixxx_view(),
        "serato": serato_view(),
        "rekordbox": rekordbox_view(),
        "virtualdj": virtualdj_view(),
        "engine": engine_view(),
        "dj_prefer": crate::mixxx::preferred(),
        // the decks the sticks are for (Settings → Sticks → My decks)
        "decks": crate::decks::view(),
        // what rekordbox sticks tell Pioneer decks: display settings, MY SETTINGS kept
        "deck_settings": crate::decksettings::view(),
        // where Traktor's / rekordbox's computer has the music folder, for playlist files
        "dj_music": discover::setting_str("dj_music"),
        "analysis_auto": crate::analysis::auto_on(),
        // the BPM range songs are heard in, and the ones there are
        "analysis_range": crate::analysis::range(),
        "analysis_ranges": crate::analysis::RANGES,
        "downbeat_cue": discover::load_settings().get("downbeat_cue").and_then(Value::as_bool) == Some(true),
        // memory cues from the song map on songs no DJ app has cued (on unless turned off)
        "map_cues": discover::load_settings().get("map_cues").and_then(Value::as_bool) != Some(false),
        // puppi3's Track Analyzer's BPM for songs no DJ app has one for (crate::puppi3data)
        "puppi3_bpm": crate::puppi3data::bpm_on(),
        "move_downloads": slskd::move_folder(),
        "slskd": {
            "url": discover::setting_str("slskd_url").unwrap_or_else(|| slskd::default_url().into()),
            "key_set": discover::setting_str("slskd_key").is_some(), // the key itself never leaves
        },
        // where genres are checked online; the token and key never leave either
        "genres": {
            "mb": discover::load_settings().get("genre_mb").and_then(Value::as_bool).unwrap_or(false),
            "dc": discover::setting_str("discogs_token").is_some(),
            "lf": discover::setting_str("lastfm_key").is_some(),
        },
        // Look up in the tag editor: whether an AcoustID key is saved (it never leaves either)
        "lookup": {"ac": discover::setting_str("acoustid_key").is_some()},
        // songs that fit from outside the library (ListenBrainz, then Last.fm)
        "outside": crate::outside::on(),
        // the shops missing songs get buy links to (Settings → Buy links)
        "buy": buy_stores(),
    })
}

/// looks for songs that fit the set outside the library (Settings → Genres → Songs you don't
/// have): the set is `paths`, its songs in the library
fn start_outside(ctx: &Ctx, b: &Value) -> Value {
    let set: Vec<String> = b.get("paths").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    let mut names: HashMap<&str, (String, String)> = set.iter().map(|p| (p.as_str(), Default::default())).collect();
    ctx.lib.each(|t| {
        if let Some(n) = names.get_mut(t.path.as_str()) {
            *n = (t.artist.clone(), t.title.clone());
        }
    });
    let songs = set.iter().filter_map(|p| names.remove(p.as_str())).filter(|n| !n.1.is_empty()).collect();
    let genres = crate::analysis::set_genres(&ctx.lib, &set);
    crate::outside::start(ctx.lib.clone(), crate::outside::Set { songs, genres }).unwrap_or_else(|e| json!({"error": e}))
}

/// checks the genres of some songs online (Settings → Genres): `paths`, or the songs the Library
/// view shows with `filter` (its search, filters and browsing); `again` looks up what was looked
/// up before too
fn check_genres(lib: &Library, b: &Value) -> Value {
    let pairs: Vec<(String, String)> = if let Some(list) = b.get("paths").and_then(Value::as_array) {
        let want: std::collections::HashSet<&str> = list.iter().filter_map(Value::as_str).collect();
        let mut pairs = Vec::new();
        lib.each(|t| {
            if want.contains(t.path.as_str()) {
                pairs.push((t.artist.clone(), t.album.clone()));
            }
        });
        pairs
    } else {
        let mut filter = b.get("filter").cloned().unwrap_or_else(|| json!({}));
        if let Some(o) = filter.as_object_mut() {
            o.insert("pairs".into(), json!(true));
        }
        let shown = crate::analysis::library(lib, &filter);
        shown["pairs"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| (p[0].as_str().unwrap_or("").to_string(), p[1].as_str().unwrap_or("").to_string()))
            .collect()
    };
    let again = b.get("again").and_then(Value::as_bool).unwrap_or(false);
    crate::genres::start(&pairs, again).unwrap_or_else(|e| json!({"error": e}))
}

/// the Mixxx library in use, for the Settings panel
fn mixxx_view() -> Value {
    let set = discover::setting_str("mixxx_folder");
    let off = set.as_deref() == Some("off");
    let mut v = json!({"off": off, "folder": set.filter(|s| s != "off")});
    // every library found, to pick from: its folder, songs, when it was last used, the one in use
    let using = crate::mixxx::library_file().ok().flatten().map(|u| paths::normcase(&u));
    v["found"] = crate::mixxx::find_libraries()
        .into_iter()
        .map(|f| {
            let day = std::fs::metadata(paths::longp(&f)).and_then(|m| m.modified()).ok().map(|t| chrono::DateTime::<chrono::Local>::from(t).format("%Y-%m-%d").to_string());
            let in_use = using.as_deref() == Some(paths::normcase(&f).as_str());
            json!({"folder": paths::dirname(&f), "songs": crate::mixxx::count_songs(&f), "used": day, "in_use": in_use})
        })
        .collect();
    match crate::mixxx::library_file() {
        Ok(None) => {}
        Err(e) => v["error"] = Value::from(crate::rekordbox::sentence(&e)),
        Ok(Some(f)) => {
            v["file"] = Value::from(f);
            match (crate::mixxx::collection(), crate::mixxx::playlists()) {
                (Ok(Some(c)), Ok(Some(n))) => {
                    v["songs"] = Value::from(c.len());
                    v["playlists"] = Value::from(crate::traktor::playlists_with_songs(&n).len());
                }
                (Err(e), _) | (_, Err(e)) => v["error"] = Value::from(crate::rekordbox::sentence(&e)),
                _ => {}
            }
        }
    }
    v
}

/// the rekordbox library in use (master.db or a rekordbox XML), for the Settings panel
fn rekordbox_view() -> Value {
    let set = discover::setting_str("rekordbox_folder");
    let off = set.as_deref() == Some("off");
    let mut v = json!({"off": off, "folder": set.filter(|s| s != "off")});
    match crate::rekordbox_app::library_file() {
        Ok(None) => {}
        Err(e) => v["error"] = Value::from(crate::rekordbox::sentence(&e)),
        Ok(Some(f)) => {
            v["file"] = Value::from(f);
            match (crate::rekordbox_app::collection(), crate::rekordbox_app::playlists()) {
                (Ok(Some(c)), Ok(Some(n))) => {
                    v["songs"] = Value::from(c.len());
                    v["playlists"] = Value::from(crate::traktor::playlists_with_songs(&n).len());
                }
                (Err(e), _) | (_, Err(e)) => v["error"] = Value::from(crate::rekordbox::sentence(&e)),
                _ => {}
            }
        }
    }
    v
}

/// the VirtualDJ folders in use (its home folder and the drives'), for the Settings panel
fn virtualdj_view() -> Value {
    let set = discover::setting_str("virtualdj_folder");
    let off = set.as_deref() == Some("off");
    let mut v = json!({"off": off, "folder": set.filter(|s| s != "off")});
    match crate::virtualdj::library_dirs() {
        Err(e) => v["error"] = Value::from(crate::rekordbox::sentence(&e)),
        Ok(d) if d.is_empty() => {}
        Ok(d) => {
            v["folders"] = json!(d);
            match (crate::virtualdj::collection(), crate::virtualdj::playlists()) {
                (Ok(Some(c)), Ok(Some(n))) => {
                    v["songs"] = Value::from(c.len());
                    v["playlists"] = Value::from(crate::traktor::playlists_with_songs(&n).len());
                }
                (Err(e), _) | (_, Err(e)) => v["error"] = Value::from(crate::rekordbox::sentence(&e)),
                _ => {}
            }
        }
    }
    v
}

/// the Engine DJ libraries in use (the computer's and the drives'), for the Settings panel
fn engine_view() -> Value {
    let set = discover::setting_str("engine_folder");
    let off = set.as_deref() == Some("off");
    let mut v = json!({"off": off, "folder": set.filter(|s| s != "off")});
    match crate::enginedj::library_dirs() {
        Err(e) => v["error"] = Value::from(crate::rekordbox::sentence(&e)),
        Ok(d) if d.is_empty() => {}
        Ok(d) => {
            v["folders"] = json!(d.into_iter().map(|(f, _)| f).collect::<Vec<_>>());
            match (crate::enginedj::collection(), crate::enginedj::playlists()) {
                (Ok(Some(c)), Ok(Some(n))) => {
                    v["songs"] = Value::from(c.len());
                    v["playlists"] = Value::from(crate::traktor::playlists_with_songs(&n).len());
                }
                (Err(e), _) | (_, Err(e)) => v["error"] = Value::from(crate::rekordbox::sentence(&e)),
                _ => {}
            }
        }
    }
    v
}

/// the Serato libraries in use (its Music folder's and the drives'), for the Settings panel
fn serato_view() -> Value {
    let set = discover::setting_str("serato_folder");
    let off = set.as_deref() == Some("off");
    let mut v = json!({"off": off, "folder": set.filter(|s| s != "off")});
    match crate::serato::library_dirs() {
        Err(e) => v["error"] = Value::from(crate::rekordbox::sentence(&e)),
        Ok(d) if d.is_empty() => {}
        Ok(d) => {
            v["folders"] = json!(d);
            match (crate::serato::collection(), crate::serato::crates()) {
                (Ok(Some(c)), Ok(Some(n))) => {
                    v["songs"] = Value::from(c.len());
                    v["playlists"] = Value::from(crate::traktor::playlists_with_songs(&n).len());
                }
                (Err(e), _) | (_, Err(e)) => v["error"] = Value::from(crate::rekordbox::sentence(&e)),
                _ => {}
            }
        }
    }
    v
}

/// the Traktor collection in use, for the Settings panel
fn traktor_view() -> Value {
    let set = discover::setting_str("traktor_folder");
    let off = set.as_deref() == Some("off");
    let mut v = json!({"off": off, "folder": set.filter(|s| s != "off")});
    match crate::traktor::collection_file() {
        Err(e) => v["error"] = Value::from(e),
        Ok(None) => {}
        Ok(Some(f)) => match crate::traktor::Collection::load(&f) {
            Ok(c) => {
                v["file"] = Value::from(f);
                v["songs"] = Value::from(c.len());
            }
            Err(e) => v["error"] = Value::from(e),
        },
    }
    v
}

/// Apply what the Settings panel sent. Everything is checked first, so a mistake in one field
/// changes nothing; fields that weren't sent stay as they are.
fn save_settings(lib: &Arc<Library>, b: &Value) -> Result<(), String> {
    if crate::home::guest().is_some() {
        // most settings are the home's: it has to be reached to save them
        crate::home::sync().map_err(|e| format!("Nothing was saved: {e}"))?;
        crate::home::setting_error();
    }
    // ---- check
    // Mixxx: "" = find it by itself, "off", or the folder with its library
    let mixxx: Option<Option<String>> = match b.get("mixxx_folder").and_then(Value::as_str).map(str::trim) {
        None => None,
        Some("") => Some(None),
        Some("off") => Some(Some("off".into())),
        Some(f) => {
            let f = paths::abspath(&paths::expanduser(f));
            let file = if f.to_lowercase().ends_with(".sqlite") { f.clone() } else { join(&f, "mixxxdb.sqlite") };
            if !paths::isfile(&file) {
                return Err(format!("There's no mixxxdb.sqlite in {f}: choose the folder Mixxx keeps its library in."));
            }
            Some(Some(f))
        }
    };
    // Serato: "" = find them by itself, "off", or a _Serato_ folder (or the folder or drive it's in)
    let serato: Option<Option<String>> = match b.get("serato_folder").and_then(Value::as_str).map(str::trim) {
        None => None,
        Some("") => Some(None),
        Some("off") => Some(Some("off".into())),
        Some(f) => {
            let f = paths::abspath(&paths::expanduser(f));
            let dir = if paths::basename(&f).eq_ignore_ascii_case("_Serato_") { f.clone() } else { join(&f, "_Serato_") };
            if !paths::isfile(&join(&dir, "database V2")) {
                return Err(format!("There's no Serato library in {f}: choose the _Serato_ folder (in your Music folder, or at the top of the drive with your music)."));
            }
            Some(Some(f))
        }
    };
    // rekordbox: "" = its own place, "off", or the folder with master.db (or master.db itself, or
    // a rekordbox XML file)
    let rekordbox: Option<Option<String>> = match b.get("rekordbox_folder").and_then(Value::as_str).map(str::trim) {
        None => None,
        Some("") => Some(None),
        Some("off") => Some(Some("off".into())),
        Some(f) => Some(Some(crate::rekordbox_app::check_setting(f)?)),
    };
    // VirtualDJ: "" = its own place, "off", or its home folder (or database.xml, or the drive
    // with a VirtualDJ folder)
    let virtualdj: Option<Option<String>> = match b.get("virtualdj_folder").and_then(Value::as_str).map(str::trim) {
        None => None,
        Some("") => Some(None),
        Some("off") => Some(Some("off".into())),
        Some(f) => Some(Some(crate::virtualdj::check_setting(f)?)),
    };
    // Engine DJ: "" = its own place, "off", or its Engine Library (or m.db, or the folder or
    // drive it's in)
    let engine: Option<Option<String>> = match b.get("engine_folder").and_then(Value::as_str).map(str::trim) {
        None => None,
        Some("") => Some(None),
        Some("off") => Some(Some("off".into())),
        Some(f) => Some(Some(crate::enginedj::check_setting(f)?)),
    };
    // where finished downloads go: a folder name inside the main music folder, "" = left in place
    let move_downloads: Option<Option<String>> = match b.get("move_downloads").and_then(Value::as_str).map(str::trim) {
        None => None,
        Some("") => Some(None),
        Some(f) if f.contains(['/', '\\']) || f == "." || f == ".." || crate::copy::safe(f) != f => {
            return Err("The folder for downloads is one folder's name, like Singles, inside your main music folder.".into())
        }
        Some(f) => Some(Some(f.to_string())),
    };
    // where the DJ computer has the music folder: "" = Traktor and rekordbox run here
    let dj_music: Option<Option<String>> = match b.get("dj_music").and_then(Value::as_str).map(str::trim) {
        None => None,
        Some("") => Some(None),
        Some(f) => Some(Some(crate::playlists::dj_folder(f)?)),
    };
    // the decks the sticks are for: a list of ids from decks::DECKS
    let decks = b.get("decks").map(crate::decks::check_setting).transpose()?;
    // what rekordbox sticks tell Pioneer decks (waveform colour, keys, MY SETTINGS carried)
    let deck_settings = b.get("deck_settings").map(crate::decksettings::check_setting).transpose()?;
    // the shops for buy links
    let buy = b.get("buy").map(check_buy).transpose()?;
    // the BPM range songs are heard in: one of crate::analysis::RANGES
    let range = match b.get("analysis_range") {
        None => None,
        Some(v) => match serde_json::from_value::<(u16, u16)>(v.clone()) {
            Ok(r) if crate::analysis::RANGES.contains(&r) => Some(r),
            _ => return Err("That BPM range isn't one dubplate offers.".into()),
        },
    };
    let prefer = match b.get("dj_prefer").and_then(Value::as_str) {
        None => None,
        Some(p @ ("traktor" | "mixxx" | "serato" | "rekordbox" | "virtualdj" | "engine")) => Some(p.to_string()),
        Some(_) => return Err("Unknown DJ app.".into()),
    };
    let music = match b.get("music").and_then(Value::as_str) {
        None => None,
        Some(m) if m.trim().is_empty() => return Err("Choose your main music folder.".into()),
        Some(m) => {
            let m = paths::abspath(&paths::expanduser(m.trim()));
            if !paths::isdir(&m) {
                return Err(if m.starts_with(r"\\") || m.starts_with("//") {
                    format!("Can't open {m}. If it's a shared folder on another computer, open it once in File Explorer so Windows signs you in, then save again.")
                } else {
                    format!("The music folder {m} doesn't exist.")
                });
            }
            Some(m)
        }
    };
    let saved_extra = discover::setting_list("extra_folders");
    let extra = match b.get("extra_folders").and_then(Value::as_array) {
        None => None,
        Some(list) => {
            let mut folders = Vec::new();
            for f in list
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|f| !f.is_empty())
            {
                let f = paths::abspath(&paths::expanduser(f));
                // a folder that was already saved may be on a drive that's unplugged right now:
                // keep it. Only newly added folders must exist.
                if !paths::isdir(&f) && !saved_extra.contains(&f) {
                    return Err(format!("The folder {f} doesn't exist (on this computer)."));
                }
                if !folders.contains(&f) {
                    folders.push(f);
                }
            }
            Some(folders)
        }
    };
    let traktor = match b.get("traktor_folder").and_then(Value::as_str).map(str::trim) {
        None => None,
        Some("") => Some(None), // automatic
        Some("off") => Some(Some("off".to_string())),
        Some(f) => {
            let f = paths::abspath(&paths::expanduser(f));
            let file = if f.to_lowercase().ends_with(".nml") { f.clone() } else { join(&f, "collection.nml") };
            if !paths::isfile(&file) {
                return Err(format!("There's no collection.nml in {f}. Choose the Traktor folder that has it."));
            }
            Some(Some(f))
        }
    };
    let url = match b.get("slskd_url").and_then(Value::as_str).map(str::trim) {
        None => None,
        Some("") => Some(None), // back to the default
        Some(u) if u.starts_with("http://") || u.starts_with("https://") => {
            Some(Some(u.trim_end_matches('/').to_string()))
        }
        Some(_) => return Err(
            "The slskd address should start with http:// or https:// (e.g. http://localhost:5030)."
                .into(),
        ),
    };
    // where genres are checked online: "" removes a token / key
    let discogs = match b.get("discogs_token").and_then(Value::as_str).map(str::trim) {
        None => None,
        Some("") => Some(None),
        Some(t) if crate::genres::token_ok(t) => Some(Some(t.to_string())),
        Some(_) => return Err("That doesn't look like a Discogs token: copy the whole “Personal access token” from Discogs → Settings → Developers.".into()),
    };
    let lastfm = match b.get("lastfm_key").and_then(Value::as_str).map(str::trim) {
        None => None,
        Some("") => Some(None),
        Some(k) if crate::genres::lastfm_key_ok(k) => Some(Some(k.to_string())),
        Some(_) => return Err("A Last.fm API key is 32 letters and digits: copy the “API key” (not the shared secret) from your Last.fm API account.".into()),
    };
    let acoustid = match b.get("acoustid_key").and_then(Value::as_str).map(str::trim) {
        None => None,
        Some("") => Some(None),
        Some(k) if crate::lookup::key_ok(k) => Some(Some(k.to_string())),
        Some(_) => return Err("That doesn't look like an AcoustID key: copy the “API key” of the application you registered on acoustid.org (Your applications).".into()),
    };
    let key = match b.get("slskd_key").and_then(Value::as_str).map(str::trim) {
        None => None,
        Some("") => Some(None), // disconnect
        Some(k) if (16..=255).contains(&k.chars().count()) => Some(Some(k.to_string())),
        Some(_) => return Err("An slskd API key is 16 to 255 characters long.".into()),
    };
    // ---- apply
    let mut rescan = false;
    if let Some(m) = music {
        if m != lib.root() {
            discover::save_setting("music", Value::from(m.clone()));
            lib.set_root(&m);
            rescan = true;
        }
    }
    if let Some(folders) = extra {
        if folders != saved_extra {
            discover::save_setting("extra_folders", Value::from(folders.clone()));
            lib.set_extra(&folders);
            rescan = true;
        }
    }
    if let Some(s) = buy {
        discover::save_setting("buy", Value::from(s));
    }
    if let Some(d) = decks {
        discover::save_setting("decks", Value::from(d));
    }
    if let Some(d) = deck_settings {
        discover::save_setting("deck_settings", d);
    }
    match traktor {
        Some(Some(f)) => discover::save_setting("traktor_folder", Value::from(f)),
        Some(None) => discover::remove_setting("traktor_folder"),
        None => {}
    }
    match url {
        Some(Some(u)) => discover::save_setting("slskd_url", Value::from(u)),
        Some(None) => discover::remove_setting("slskd_url"),
        None => {}
    }
    match key {
        Some(Some(k)) => discover::save_setting("slskd_key", Value::from(k)),
        Some(None) => discover::remove_setting("slskd_key"),
        None => {}
    }
    match mixxx {
        Some(Some(f)) => discover::save_setting("mixxx_folder", Value::from(f)),
        Some(None) => discover::remove_setting("mixxx_folder"),
        None => {}
    }
    match serato {
        Some(Some(f)) => discover::save_setting("serato_folder", Value::from(f)),
        Some(None) => discover::remove_setting("serato_folder"),
        None => {}
    }
    match rekordbox {
        Some(Some(f)) => discover::save_setting("rekordbox_folder", Value::from(f)),
        Some(None) => discover::remove_setting("rekordbox_folder"),
        None => {}
    }
    match virtualdj {
        Some(Some(f)) => discover::save_setting("virtualdj_folder", Value::from(f)),
        Some(None) => discover::remove_setting("virtualdj_folder"),
        None => {}
    }
    match engine {
        Some(Some(f)) => discover::save_setting("engine_folder", Value::from(f)),
        Some(None) => discover::remove_setting("engine_folder"),
        None => {}
    }
    if let Some(p) = prefer {
        discover::save_setting("dj_prefer", Value::from(p));
    }
    match dj_music {
        Some(Some(f)) => discover::save_setting("dj_music", Value::from(f)),
        Some(None) => discover::remove_setting("dj_music"),
        None => {}
    }
    match move_downloads {
        Some(Some(f)) => discover::save_setting("move_downloads", Value::from(f)),
        Some(None) => discover::remove_setting("move_downloads"),
        None => {}
    }
    if let Some(on) = b.get("analysis_auto").and_then(Value::as_bool) {
        discover::save_setting("analysis_auto", Value::from(on));
    }
    if let Some(r) = range {
        discover::save_setting("analysis_range", json!(r));
    }
    if let Some(on) = b.get("downbeat_cue").and_then(Value::as_bool) {
        discover::save_setting("downbeat_cue", Value::from(on));
    }
    if let Some(on) = b.get("map_cues").and_then(Value::as_bool) {
        discover::save_setting("map_cues", Value::from(on));
    }
    if let Some(on) = b.get("puppi3_bpm").and_then(Value::as_bool) {
        discover::save_setting("puppi3_bpm", Value::from(on));
    }
    if let Some(on) = b.get("genre_mb").and_then(Value::as_bool) {
        discover::save_setting("genre_mb", Value::from(on));
    }
    if let Some(on) = b.get("outside_on").and_then(Value::as_bool) {
        discover::save_setting("outside_on", Value::from(on));
    }
    for (name, v) in [("discogs_token", discogs), ("lastfm_key", lastfm), ("acoustid_key", acoustid)] {
        match v {
            Some(Some(t)) => discover::save_setting(name, Value::from(t)),
            Some(None) => discover::remove_setting(name),
            None => {}
        }
    }
    if rescan {
        lib.start_scan(); // also fine if a scan is running: it goes round once more
    }
    match crate::home::setting_error() {
        Some(e) => Err(format!("This computer's own settings (folders, DJ apps, Soulseek) are saved; the others are {e}.")),
        None => Ok(()),
    }
}

// ---------------------------------------------------------------------------- Soulseek searches

#[derive(Serialize, Clone, Default)]
struct SearchItem {
    /// waiting | searching | done | error
    state: String,
    query: String,
    /// the song as the page names it ("Artist - Title"), for the Soulseek tab of another window
    label: String,
    error: Option<String>,
    candidates: Vec<slskd::Candidate>,
    /// waiting: how many searches go before it (0 = it's next)
    #[serde(skip_serializing_if = "Option::is_none")]
    ahead: Option<usize>,
    /// searching: why it's taking longer ("slskd is busy: trying again in 4 s")
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Serialize, Clone, Default)]
struct SearchJob {
    items: HashMap<String, SearchItem>,
    done: bool,
}

static SEARCHES: LazyLock<Mutex<HashMap<String, (SearchJob, std::time::Instant)>>> =
    LazyLock::new(Default::default);

/// one song to look for on Soulseek
struct SearchTask {
    job: String,
    key: String,
    artist: String,
    title: String,
    album: String,
    /// the words to search for, when the user typed their own ("" = from artist and title)
    query: String,
    prefer: String,
    conn: Arc<slskd::Conn>,
}

impl SearchTask {
    fn words(&self) -> String {
        if self.query.trim().is_empty() {
            slskd::query(&self.artist, &self.title)
        } else {
            self.query.trim().to_string()
        }
    }
}

/// every song waiting to be searched, from every click, in order. slskd takes one search at a
/// time (it answers the rest "Only one concurrent operation is permitted"), so one worker takes
/// them one after another, the next only once slskd has answered the last.
static SEARCH_QUEUE: (Mutex<std::collections::VecDeque<SearchTask>>, std::sync::Condvar) =
    (Mutex::new(std::collections::VecDeque::new()), std::sync::Condvar::new());
/// a search is running right now
static SEARCHING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn update_item(job: &str, key: &str, f: impl FnOnce(&mut SearchItem)) {
    if let Some(it) = SEARCHES.lock().unwrap().get_mut(job).and_then(|j| j.0.items.get_mut(key)) {
        f(it);
    }
}

/// a job is done once none of its songs are waiting or being searched
fn finish_if_idle(job: &str) {
    let pending = SEARCH_QUEUE.0.lock().unwrap().iter().any(|t| t.job == job);
    if !pending {
        if let Some((j, _)) = SEARCHES.lock().unwrap().get_mut(job) {
            j.done = true;
        }
    }
}

/// the one search worker (started with the first search)
fn search_worker() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(|| loop {
            let task = {
                let mut q = SEARCH_QUEUE.0.lock().unwrap();
                loop {
                    if let Some(t) = q.pop_front() {
                        SEARCHING.store(true, std::sync::atomic::Ordering::SeqCst);
                        break t;
                    }
                    q = SEARCH_QUEUE.1.wait(q).unwrap();
                }
            };
            // a bug in one search mustn't stop every later one
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_search(&task)));
            if r.is_err() {
                update_item(&task.job, &task.key, |it| {
                    it.error = Some("dubplate hit a bug searching for this song.".into());
                    it.state = "error".into();
                });
            }
            SEARCHING.store(false, std::sync::atomic::Ordering::SeqCst);
            finish_if_idle(&task.job);
        });
    });
}

fn run_search(t: &SearchTask) {
    update_item(&t.job, &t.key, |it| {
        it.state = "searching".into();
        it.ahead = None;
    });
    // slskd busy: say so on the row while dubplate waits
    let (job, key) = (t.job.clone(), t.key.clone());
    let _busy = slskd::on_busy(move |secs| {
        update_item(&job, &key, |it| it.note = Some(format!("slskd is busy: trying again in {secs} s")));
    });
    let q = t.words();
    let mut r = t.conn.search(&q).map(|resp| slskd::rank(&t.artist, &t.title, &t.album, &t.prefer, &resp, 12));
    // nothing? try without the artist (it's often spelled differently on Soulseek); not for words
    // the user typed
    if t.query.trim().is_empty() && matches!(&r, Ok(c) if c.is_empty()) {
        let base = crate::text::split_version(&t.title).0;
        let q2 = slskd::query("", &t.title);
        if q2 != q && crate::text::tokens(&base).len() >= 2 {
            if let Ok(resp) = t.conn.search(&q2) {
                r = Ok(slskd::rank(&t.artist, &t.title, &t.album, &t.prefer, &resp, 12));
            }
        }
    }
    update_item(&t.job, &t.key, |it| {
        it.note = None;
        match r {
            Ok(c) => {
                it.candidates = c;
                it.state = "done".into();
            }
            Err(e) => {
                it.error = Some(e);
                it.state = "error".into();
            }
        }
    });
}

/// look for several songs on Soulseek: they join the queue, in list order
fn start_search(b: &Value) -> Value {
    let conn = match slskd::Conn::from_settings() {
        Ok(c) => Arc::new(c),
        Err(e) => return json!({"error": e}),
    };
    let prefer = Some(s(b, "prefer"))
        .filter(|p| !p.is_empty())
        .unwrap_or("flac")
        .to_string();
    let songs: Vec<(String, String, String, String, String)> = b
        .get("songs")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    let key = x.get("key")?.as_str()?.to_string();
                    let g = |k: &str| x.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                    Some((key, g("artist"), g("title"), g("album"), g("query").chars().take(200).collect::<String>()))
                })
                .filter(|(_, _, t, _, q)| !t.trim().is_empty() || !q.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();
    if songs.is_empty() {
        return json!({"error": "No songs to look for."});
    }
    let id = format!(
        "{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            & 0xff_ffff_ffff
    );
    let mut job = SearchJob::default();
    let words = |a: &str, t: &str, q: &str| if q.trim().is_empty() { slskd::query(a, t) } else { q.trim().to_string() };
    for (key, a, t, _, q) in &songs {
        job.items.insert(
            key.clone(),
            SearchItem {
                state: "waiting".into(),
                query: words(a, t, q),
                label: match (a.trim(), t.trim()) {
                    (_, "") => q.trim().to_string(),
                    ("", t) => t.to_string(),
                    (a, t) => format!("{a} - {t}"),
                },
                ..Default::default()
            },
        );
    }
    {
        let mut all = SEARCHES.lock().unwrap();
        all.retain(|_, (j, t)| !j.done || t.elapsed() < std::time::Duration::from_secs(1800)); // forget old ones
        all.insert(id.clone(), (job, std::time::Instant::now()));
    }
    // a song searched again while it's still waiting: the new search replaces the old one
    let queries: std::collections::HashSet<String> = songs.iter().map(|(_, a, t, _, q)| words(a, t, q)).collect();
    let replaced: Vec<(String, String)> = {
        let mut q = SEARCH_QUEUE.0.lock().unwrap();
        let mut gone = Vec::new();
        q.retain(|t| {
            let same = queries.contains(&t.words());
            if same {
                gone.push((t.job.clone(), t.key.clone()));
            }
            !same
        });
        for (key, artist, title, album, query) in songs {
            q.push_back(SearchTask { job: id.clone(), key, artist, title, album, query, prefer: prefer.clone(), conn: conn.clone() });
        }
        gone
    };
    SEARCH_QUEUE.1.notify_all();
    for (job, key) in &replaced {
        update_item(job, key, |it| {
            it.error = Some("searched again in a newer search".into());
            it.state = "error".into();
        });
        finish_if_idle(job);
    }
    search_worker();
    json!({"job": id})
}

/// forget every search that hasn't started yet (the one running finishes)
fn stop_searches() -> Value {
    let gone: Vec<(String, String)> = {
        let mut q = SEARCH_QUEUE.0.lock().unwrap();
        q.drain(..).map(|t| (t.job, t.key)).collect()
    };
    for (job, key) in &gone {
        update_item(job, key, |it| {
            it.error = Some("stopped".into());
            it.state = "error".into();
        });
    }
    let jobs: std::collections::HashSet<&String> = gone.iter().map(|(j, _)| j).collect();
    for job in jobs {
        finish_if_idle(job);
    }
    json!({"stopped": gone.len()})
}

/// every search dubplate knows (running, or done in the last 30 minutes), newest first, for the
/// Soulseek tab of a window that didn't start them: what each song was searched as, and how far
fn searches_view() -> Value {
    let ahead: HashMap<(String, String), usize> = {
        let q = SEARCH_QUEUE.0.lock().unwrap();
        let running = usize::from(SEARCHING.load(std::sync::atomic::Ordering::SeqCst));
        q.iter().enumerate().map(|(i, t)| ((t.job.clone(), t.key.clone()), i + running)).collect()
    };
    let all = SEARCHES.lock().unwrap();
    let mut jobs: Vec<(&String, &SearchJob, std::time::Instant)> = all
        .iter()
        .filter(|(_, (j, t))| !j.done || t.elapsed() < std::time::Duration::from_secs(1800))
        .map(|(id, (j, t))| (id, j, *t))
        .collect();
    jobs.sort_by_key(|(_, _, t)| std::cmp::Reverse(*t));
    let list: Vec<Value> = jobs
        .into_iter()
        .map(|(id, j, _)| {
            let mut items: Vec<(&String, &SearchItem)> = j.items.iter().collect();
            // the page's keys are row numbers: in the set's order
            items.sort_by(|a, b| a.0.parse::<u64>().ok().cmp(&b.0.parse::<u64>().ok()).then(a.0.cmp(b.0)));
            let items: Vec<Value> = items
                .into_iter()
                .map(|(k, it)| {
                    json!({"query": it.query, "label": it.label, "state": it.state, "found": it.candidates.len(), "error": it.error, "note": it.note,
                           "ahead": if it.state == "waiting" { ahead.get(&(id.clone(), k.clone())).copied() } else { None }})
                })
                .collect();
            json!({"job": id, "done": j.done, "items": items})
        })
        .collect();
    json!({"jobs": list})
}

/// a search job for the page, with each waiting song's place in the line
fn search_status(id: &str) -> Value {
    let ahead: HashMap<String, usize> = {
        let q = SEARCH_QUEUE.0.lock().unwrap();
        let running = usize::from(SEARCHING.load(std::sync::atomic::Ordering::SeqCst));
        q.iter().enumerate().filter(|(_, t)| t.job == id).map(|(i, t)| (t.key.clone(), i + running)).collect()
    };
    let mut all = SEARCHES.lock().unwrap();
    let Some((j, _)) = all.get_mut(id) else { return json!({"error": "not found"}) };
    for (k, it) in j.items.iter_mut() {
        it.ahead = if it.state == "waiting" { ahead.get(k).copied() } else { None };
    }
    serde_json::to_value(&*j).unwrap_or(json!({"error": "not found"}))
}

/// put a stick's library back as it was in one of its backups (Sticks → Backups, and Undo)
fn restore_stick(ctx: &Ctx, raw: &str, backup: &str, anyway: bool) -> Value {
    let stick = rekordbox::stick_path(raw);
    if raw.trim().is_empty() {
        json!({"error": "Pick your USB stick first."})
    } else if RESTART_PENDING.load(std::sync::atomic::Ordering::SeqCst) {
        json!({"error": RESTARTING})
    } else if RB_BUSY.swap(true, std::sync::atomic::Ordering::SeqCst) {
        json!({"error": "A rekordbox stick is being written; wait for it to finish."})
    } else {
        let r = match paths::can_write(&stick) {
            Err(e) if paths::isdir(&stick) => Err(format!("can't write to {stick} ({e})")),
            _ => std::panic::catch_unwind(|| rekordbox::restore_with(&stick, backup, &ctx.lib.roots(), anyway))
                .unwrap_or_else(|_| Err("dubplate hit a bug restoring the stick".into())),
        };
        RB_BUSY.store(false, std::sync::atomic::Ordering::SeqCst);
        match r {
            Ok(r) => json!({"ok": true, "backup": r.backup, "missing": r.missing, "problem": r.problem,
                            "unlisted": r.unlisted, "unlisted_size": human(r.unlisted_bytes), "set_aside": r.set_aside}),
            Err(e) => {
                let e = rekordbox::plain_or_cleaned(&e);
                json!({"stuck": e.starts_with(rekordbox::STUCK), "error": e})
            }
        }
    }
}

/// the backup Undo would put back on this stick (kept by a tidy-up)
fn undo_backup(stick: &str) -> Option<String> {
    let v = crate::changes::list();
    crate::changes::undoable(&v).filter(|c| c.kind == "stick" && c.dest == stick).and_then(|c| c.backup.clone())
}

/// Undo: take back the newest write (named by its id, so a second tab can't undo another one)
fn undo_change(ctx: &Ctx, b: &Value) -> Value {
    let v = crate::changes::list();
    let Some(c) = crate::changes::undoable(&v).filter(|c| c.id == s(b, "id")).cloned() else {
        if v.first().is_some_and(|c| c.id == s(b, "id") && crate::changes::elsewhere(c)) {
            return json!({"error": "That was done on another computer: undo it there."});
        }
        return json!({"error": "That can't be undone any more: Undo takes back only the newest change, once."});
    };
    if c.kind == "tags" {
        let lib = ctx.lib.clone();
        return tag_job(c.tags.len(), move |step| {
            let (back, left) = crate::tagedit::undo_all(&c.tags, step);
            retagged(&lib, &back.iter().map(|e| (e.path.clone(), e.was)).collect::<Vec<_>>());
            let mut note = format!("{} put back", plural(back.len(), "song"));
            if !left.is_empty() {
                note.push_str(&format!("; {} changed since, left as {}", plural(left.len(), "song"), if left.len() == 1 { "it is" } else { "they are" }));
            }
            crate::changes::mark_undone(&c.id, &note);
            let left: Vec<Value> = left.iter().map(|(p, why)| json!({"name": paths::basename(p), "why": why})).collect();
            json!({"ok": true, "kind": "tags", "what": c.what, "note": note, "left": left, "paths": back.iter().map(|e| &e.path).collect::<Vec<_>>()})
        });
    }
    if c.kind == "copy" {
        if JOBS.lock().unwrap().values().any(|j| !j.finished && j.dest == c.dest) {
            return json!({"error": "A copy into that folder is running; undo once it's done."});
        }
        let r = crate::changes::undo_copy(&c);
        let mut note = format!("{} removed", plural(r.removed, "song"));
        if r.playlist {
            note.push_str(", and the playlist file");
        }
        if !r.changed.is_empty() {
            note.push_str(&format!("; {} changed since, left where {}", plural(r.changed.len(), "file"), if r.changed.len() == 1 { "it is" } else { "they are" }));
        }
        crate::changes::mark_undone(&c.id, &note);
        return json!({"ok": true, "kind": "copy", "what": c.what, "removed": r.removed, "playlist": r.playlist, "changed": r.changed, "ticks": c.ticks, "note": note});
    }
    let backup = c.backup.clone().unwrap_or_default();
    let mut x = restore_stick(ctx, &c.dest, &backup, b.get("force").and_then(Value::as_bool).unwrap_or(false));
    if x.get("ok") == Some(&json!(true)) {
        crate::changes::mark_undone(&c.id, &format!("the stick's library put back as it was ({backup})"));
        x["kind"] = json!("stick");
        x["what"] = json!(c.what);
        x["from"] = json!(backup);
        x["stick"] = json!(c.dest);
        x["ticks"] = c.ticks;
    }
    x
}

/// the most songs one tag change reads or writes
const TAG_SONGS: usize = 1000;

/// songs' tags being written (or put back), one job at a time; the page asks how far it got
#[derive(Serialize, Clone, Default)]
struct TagJob {
    done: usize,
    total: usize,
    current: String,
    /// what it did, once it's done
    result: Option<Value>,
}
static TAGJOB: LazyLock<Mutex<Option<TagJob>>> = LazyLock::new(Default::default);
/// songs being looked up online (the same shape: the result holds what was found)
static LOOKJOB: LazyLock<Mutex<Option<TagJob>>> = LazyLock::new(Default::default);

type JobSlot = LazyLock<Mutex<Option<TagJob>>>;

/// songs' tags are being written or put back (a restart waits for that)
fn tags_busy() -> bool {
    TAGJOB.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref().is_some_and(|j| j.result.is_none())
}

/// run `work` in the background as the tag job (`step` is told each song as it starts);
/// answers {job: true}, or an error when one is running
fn tag_job(total: usize, work: impl FnOnce(&mut dyn FnMut(usize, &str)) -> Value + Send + 'static) -> Value {
    if RESTART_PENDING.load(std::sync::atomic::Ordering::SeqCst) {
        return json!({"error": RESTARTING});
    }
    run_job(&TAGJOB, "dubplate is already changing tags: wait for that to finish.", "dubplate ran into a problem while changing tags; songs not reached yet were left as they were. Recent changes shows what was done.", total, work)
}

fn run_job(slot: &'static JobSlot, busy: &str, broke: &'static str, total: usize, work: impl FnOnce(&mut dyn FnMut(usize, &str)) -> Value + Send + 'static) -> Value {
    {
        let mut j = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if j.as_ref().is_some_and(|j| j.result.is_none()) {
            return json!({"error": busy});
        }
        *j = Some(TagJob { total, ..Default::default() });
    }
    std::thread::spawn(move || {
        let mut step = |i: usize, p: &str| {
            if let Some(j) = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_mut() {
                j.done = i;
                j.current = paths::basename(p).to_string();
            }
        };
        // a song that trips up a reader mustn't leave the job running for ever
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&mut step))).unwrap_or_else(|_| json!({"error": broke}));
        if let Some(j) = slot.lock().unwrap_or_else(std::sync::PoisonError::into_inner).as_mut() {
            j.done = j.total;
            j.result = Some(r);
        }
    });
    json!({"ok": true, "job": true, "total": total})
}

/// the songs asked for that are in the library: (those dubplate can change the tags of, the
/// others' names)
fn tag_songs(ctx: &Ctx, b: &Value) -> (Vec<String>, Vec<String>) {
    let mut ok = Vec::new();
    let mut not = Vec::new();
    let asked = b.get("paths").and_then(Value::as_array).cloned().unwrap_or_default();
    for p in asked.iter().filter_map(Value::as_str).take(TAG_SONGS) {
        match library_file(ctx, p) {
            Some(f) if crate::tagedit::can_edit(&f) => {
                if !ok.contains(&f) {
                    ok.push(f);
                }
            }
            _ => not.push(paths::basename(p).to_string()),
        }
    }
    (ok, not)
}

/// the tags of one or more songs, for the editor: each field's value where the songs agree,
/// or that they differ
fn tags_read(ctx: &Ctx, b: &Value) -> Value {
    let (songs, mut skipped) = tag_songs(ctx, b);
    let mut fields: BTreeMap<&str, (BTreeMap<String, usize>, bool)> = crate::tagedit::FIELDS.iter().map(|f| (*f, Default::default())).collect();
    let mut readable = Vec::new();
    let mut why = String::new();
    let mut covers = 0;
    for p in &songs {
        match crate::tagedit::read(p) {
            Ok(v) => {
                covers += usize::from(crate::library::embedded_cover(p).is_some());
                for (f, (seen, multi)) in fields.iter_mut() {
                    let vals = v.get(*f).cloned().unwrap_or_default();
                    *multi |= vals.len() > 1;
                    *seen.entry(vals.join("; ")).or_default() += 1;
                }
                readable.push(p.clone());
            }
            Err(e) => {
                why = e;
                skipped.push(paths::basename(p).to_string());
            }
        }
    }
    let n = skipped.len();
    if readable.len() == 1 && n == 0 {
        why.clear();
    }
    json!({
        "paths": readable,
        "fields": fields.iter().map(|(f, (seen, multi))| (f.to_string(), json!({
            "value": if seen.len() == 1 { seen.keys().next().cloned().unwrap_or_default() } else { String::new() },
            "mixed": seen.len() > 1,
            "multi": multi,
        }))).collect::<serde_json::Map<String, Value>>(),
        "skipped": skipped.into_iter().take(12).collect::<Vec<_>>(),
        "n_skipped": n,
        "why": why,
        "covers": covers,
    })
}

/// the cover art the editor asks for: {"data": base64 picture} or "remove". Err: a picture
/// that can't be used.
fn art_ask(v: Option<&Value>) -> Result<Option<crate::tagedit::Art>, String> {
    let Some(v) = v.filter(|v| !v.is_null()) else { return Ok(None) };
    if v.as_str() == Some("remove") {
        return Ok(Some(crate::tagedit::Art::Remove));
    }
    let data = v.get("data").and_then(Value::as_str).and_then(crate::coverart::base64).ok_or("The picture didn't arrive.")?;
    let pic = crate::coverart::for_library(data)?;
    Ok(Some(crate::tagedit::Art::Set(std::sync::Arc::new(pic))))
}

/// the covers of the releases asked for, fetched once each (1200 px): release → the cover, or why not
fn release_covers<'a>(ids: impl Iterator<Item = &'a str>) -> HashMap<String, Result<crate::tagedit::Art, String>> {
    let mut out = HashMap::new();
    for id in ids {
        if out.contains_key(id) {
            continue;
        }
        let art = match crate::coverart::front(id, crate::coverart::LIBRARY_PX) {
            Ok(Some(d)) => crate::coverart::for_library(d).map(|p| crate::tagedit::Art::Set(std::sync::Arc::new(p))),
            Ok(None) => Err("The Cover Art Archive has no front cover for that release.".into()),
            Err(e) => Err(e),
        };
        out.insert(id.to_string(), art);
    }
    out
}

/// set the same fields on one or more songs: {paths, set: {field: value}}. A value is written as
/// it's given (the page trims what's typed); an empty one takes the field out.
fn tags_write(ctx: &Ctx, b: &Value) -> Value {
    let (songs, skipped) = tag_songs(ctx, b);
    let art = match art_ask(b.get("art")) {
        Ok(a) => a,
        Err(e) => return json!({"error": e}),
    };
    let set = b.get("set").and_then(Value::as_object).cloned().unwrap_or_default();
    if set.is_empty() && art.is_none() {
        return json!({"error": "Nothing to change."});
    }
    let mut want = crate::tagedit::Values::new();
    for (f, v) in &set {
        // only text: a number or null mustn't quietly take the field out
        let Some(v) = v.as_str() else { return json!({"error": format!("The {} didn't arrive as text.", crate::tagedit::label(f))}) };
        if let Err(e) = crate::tagedit::check_value(f, v) {
            return json!({"error": e});
        }
        want.insert(f.clone(), if v.is_empty() { vec![] } else { vec![v.to_string()] });
    }
    if songs.is_empty() {
        return json!({"error": "None of those songs' tags can be changed here (MP3, FLAC, M4A, WAV and AIFF in your library only)."});
    }
    let lib = ctx.lib.clone();
    let songs: Vec<_> = songs.into_iter().map(|p| (p, want.clone(), art.clone())).collect();
    tag_job(songs.len(), move |step| tags_write_all(&lib, &songs, skipped, vec![], step))
}

/// look songs up online, in the background: {paths}. The page asks /api/tags/lookup/job for
/// what was found
fn tags_lookup(ctx: &Ctx, b: &Value) -> Value {
    let (songs, _) = tag_songs(ctx, b);
    if songs.is_empty() {
        return json!({"error": "None of those songs can be looked up here (MP3, FLAC, M4A, WAV and AIFF in your library only)."});
    }
    if songs.len() > crate::lookup::MOST {
        return json!({"error": format!("Look up takes up to {} songs at a time (MusicBrainz answers about one question a second): show fewer in the Library first.", crate::lookup::MOST)});
    }
    let keys = crate::lookup::keys();
    run_job(&LOOKJOB, "dubplate is already looking songs up: wait for that to finish, or stop it.", "dubplate ran into a problem while looking songs up.", songs.len(), move |step| {
        crate::lookup::look_all(&songs, &keys, step)
    })
}

/// write what was picked from a lookup: {songs: [{path, set: {field: value}}]}, each song its own
/// values (an empty value takes the field out, as in the editor)
fn tags_apply(ctx: &Ctx, b: &Value) -> Value {
    let mut items = Vec::new();
    let mut skipped = Vec::new();
    for x in b.get("songs").and_then(Value::as_array).into_iter().flatten().take(TAG_SONGS) {
        let set = x.get("set").and_then(Value::as_object).cloned().unwrap_or_default();
        let release = x.get("art").and_then(Value::as_str).filter(|id| crate::coverart::release_ok(id)).map(str::to_string);
        if set.is_empty() && release.is_none() {
            continue;
        }
        let p = s(x, "path");
        let Some(f) = library_file(ctx, p).filter(|f| crate::tagedit::can_edit(f)) else {
            skipped.push(paths::basename(p).to_string());
            continue;
        };
        let mut want = crate::tagedit::Values::new();
        for (k, v) in &set {
            let Some(v) = v.as_str().map(str::trim) else { return json!({"error": format!("The {} didn't arrive as text.", crate::tagedit::label(k))}) };
            if let Err(e) = crate::tagedit::check_value(k, v) {
                return json!({"error": e});
            }
            want.insert(k.clone(), if v.is_empty() { vec![] } else { vec![v.to_string()] });
        }
        if !items.iter().any(|(q, _, _): &(String, _, _)| *q == f) {
            items.push((f, want, release));
        }
    }
    if items.is_empty() {
        return json!({"error": "Nothing to change."});
    }
    let lib = ctx.lib.clone();
    tag_job(items.len(), move |step| {
        // each release's cover fetched once, before any song is written
        let covers = release_covers(items.iter().filter_map(|(_, _, r)| r.as_deref()));
        // a cover that couldn't be fetched: the song's other fields are still written
        let mut no_art = Vec::new();
        let mut todo = Vec::new();
        for (p, want, release) in items {
            match release.map(|r| covers[&r].clone()) {
                Some(Err(why)) => {
                    no_art.push((p.clone(), why));
                    if !want.is_empty() {
                        todo.push((p, want, None));
                    }
                }
                art => todo.push((p, want, art.and_then(Result::ok))),
            }
        }
        tags_write_all(&lib, &todo, skipped, no_art, step)
    })
}

/// `no_art`: songs whose cover couldn't be fetched (path, why), said in the result
fn tags_write_all(lib: &Library, songs: &[(String, crate::tagedit::Values, Option<crate::tagedit::Art>)], skipped: Vec<String>, no_art: Vec<(String, String)>, step: &mut dyn FnMut(usize, &str)) -> Value {
    let o = crate::tagedit::write_all(songs, step);
    retagged(lib, &o.edits.iter().map(|e| (e.path.clone(), e.was)).collect::<Vec<_>>());
    let mut fields: Vec<&str> = crate::tagedit::FIELDS.iter().copied().filter(|f| o.edits.iter().any(|e| e.after.contains_key(*f) || e.before.contains_key(*f))).map(crate::tagedit::label).collect();
    if o.edits.iter().any(|e| e.art.is_some()) {
        fields.push("cover art");
    }
    let mut change = Value::Null;
    if !o.edits.is_empty() {
        let what = match o.edits.as_slice() {
            [e] => {
                let t = crate::tagedit::read(&e.path).ok().and_then(|v| v.get("title").and_then(|t| t.first().cloned())).unwrap_or_else(|| paths::basename(&e.path).to_string());
                format!("Tags of “{t}”: {}", fields.join(", "))
            }
            es => format!("Tags of {}: {}", plural(es.len(), "song"), fields.join(", ")),
        };
        let dirs: std::collections::BTreeSet<&str> = o.edits.iter().map(|e| paths::dirname(&e.path)).collect();
        let dest = if dirs.len() == 1 { dirs.into_iter().next().unwrap_or_default().to_string() } else { format!("{} folders", dirs.len()) };
        change = json!(crate::changes::add(crate::changes::Change { kind: "tags".into(), what: what.clone(), dest, tags: o.edits.clone(), ..Default::default() }));
        // the old covers only changes still in Recent changes may need
        let needed: Vec<String> = crate::changes::list().iter().flat_map(|c| c.tags.iter()).flat_map(crate::tagedit::Edit::kept).collect();
        crate::coverart::tidy(&needed);
    }
    json!({
        "ok": true,
        "written": o.edits.len(),
        "same": o.same,
        "failed": o.failed.iter().map(|(p, why)| json!({"name": paths::basename(p), "why": why})).collect::<Vec<_>>(),
        "skipped": skipped,
        "no_art": no_art.iter().map(|(p, why)| json!({"name": paths::basename(p), "why": why})).collect::<Vec<_>>(),
        "change": change,
        "paths": o.edits.iter().map(|e| &e.path).collect::<Vec<_>>(),
    })
}

/// after songs' tags changed (or were put back): dubplate's own lists of them catch up, and its
/// analysis of them is kept (their sound is the same). A rekordbox stick's own cache of a song
/// still starts again, as after any other tagger.
fn retagged(lib: &Library, songs: &[(String, (u64, u64))]) {
    if songs.is_empty() {
        return;
    }
    crate::analysis::retagged(songs);
    lib.retagged(&songs.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>());
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn start_copy(ctx: &Ctx, b: &Value) -> Value {
    let dest_raw = s(b, "dest").trim();
    if dest_raw.is_empty() {
        return json!({"error": "Choose a destination folder first."});
    }
    let dest = paths::abspath(&paths::expanduser(dest_raw));
    // a stick that isn't plugged in, or one that can't be written: said now, not for every song
    if s(b, "mode") == "usb" && !paths::isdir(&dest) {
        return json!({"error": format!("{dest} isn't there (is the stick plugged in?)")});
    }
    let near = nearest_existing(&dest);
    if let Err(e) = paths::can_write(&near) {
        return json!({"error": if e.kind() == std::io::ErrorKind::PermissionDenied && near != dest {
            format!("{dest} isn't there, and dubplate can't make it in {near} - is the drive plugged in?")
        } else {
            rekordbox::plain_or_cleaned(&format!("can't write to {near} ({e})"))
        }});
    }
    // the songs: ticked in a set, or every song in a folder (numbered in folder order)
    let folder_items: Option<Vec<Value>> = Some(s(b, "folder").trim()).filter(|f| !f.is_empty()).map(|f| {
        let f = paths::abspath(&paths::expanduser(f));
        crate::sticks::folder_songs(&f, 5000)
            .into_iter()
            .enumerate()
            .map(|(k, src)| json!({"src": src, "rel": paths::relpath(&src, &f), "n": k + 1}))
            .collect()
    });
    // on a guest, songs only the home has: only rekordbox sticks fetch them (yet)
    let guest = crate::home::guest().is_some();
    let at_home = folder_items.is_none()
        && guest
        && b.get("items").and_then(Value::as_array).into_iter().flatten().filter_map(|it| it.get("src")?.as_str()).filter(|src| !paths::isfile(src) && crate::home::song_token(src).is_some()).count() > 0;
    if at_home {
        return json!({"error": "Some of these songs are only at the home (“at the home”): a rekordbox stick fetches them from there, but a copy to a folder or a plain stick takes only songs on this computer. Untick them, or copy at the home."});
    }
    // each song, and whether it's only for the playlist ("keep": copied there on an earlier run)
    let listed: Vec<(Item, bool)> = folder_items
        .as_ref()
        .or(b.get("items").and_then(Value::as_array))
        .map(|a| {
            a.iter()
                .filter_map(|it| {
                    let src = it.get("src")?.as_str()?.to_string();
                    // reachable from the network: only songs from the library can be copied
                    let src = if ctx.local_only { Some(src) } else { library_file(ctx, &src) };
                    let src = src.filter(|s| paths::isfile(s))?;
                    let keep = it.get("keep").and_then(Value::as_bool).unwrap_or(false);
                    Some({
                        let item = Item {
                            src,
                            rel: it
                                .get("rel")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            n: it.get("n").and_then(Value::as_u64).map(|n| n as usize),
                        };
                        (item, keep)
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    // artist / title / album of each song, for a playlist file
    let meta: HashMap<String, [String; 3]> = b
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|it| {
            let f = |k: &str| it.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            Some((it.get("src")?.as_str()?.to_string(), [f("artist"), f("title"), f("album")]))
        })
        .collect();
    let usb_format = (s(b, "mode") == "usb").then(|| s(b, "usb_format").to_string());
    // a plain stick: songs' cover art made small for older decks (the library's songs stay as they are)
    let small_art = usb_format.is_some() && b.get("small_art").and_then(Value::as_bool).unwrap_or(false);
    if let Some(f) = &usb_format {
        if f != "aiff" && f != "mp3" {
            return json!({"error": "Unknown USB format."});
        }
    }
    let playlist = if usb_format.is_none() && b.get("playlist").and_then(Value::as_bool).unwrap_or(false) {
        match crate::playlists::Format::parse(s(b, "playlist_format")) {
            Some(f) => Some(f),
            None => return json!({"error": "Unknown playlist type."}),
        }
    } else {
        None
    };
    // songs copied there on an earlier run go into the playlist as they are, without copying
    // them again; one whose copy is gone is copied (without a playlist they're left out)
    let have = match playlist {
        Some(_) => Ledger::copied(&dest, &listed.iter().filter(|(_, k)| *k).map(|(it, _)| it.src.clone()).collect::<Vec<_>>()),
        None => HashMap::new(),
    };
    // the list's order, for the playlist
    let order: HashMap<String, usize> = listed.iter().enumerate().map(|(k, (it, _))| (it.src.clone(), k)).collect();
    let items: Vec<Item> = listed
        .into_iter()
        .filter(|(it, keep)| !keep || (playlist.is_some() && !have.contains_key(&it.src)))
        .map(|(it, _)| it)
        .collect();
    let kept: Vec<(String, String)> = have.into_iter().collect();
    if items.is_empty() && kept.is_empty() {
        return json!({"error": if folder_items.is_some() { "There are no songs in that folder (or they aren't in your library)." } else { "Nothing selected to copy." }});
    }
    let (target, plan) = match &usb_format {
        // USB for decks: one playlist folder, numbered in list order
        Some(_) => {
            let t = copy::usb_folder(&dest, s(b, "usb_name"));
            let p = copy::plan_copies(&items, &t, false, true);
            (t, p)
        }
        None => {
            let flag = |k: &str| b.get(k).and_then(Value::as_bool).unwrap_or(false);
            (
                dest.clone(),
                copy::plan_copies(&items, &dest, flag("folders"), flag("number")),
            )
        }
    };
    let list_name = s(b, "list_name").to_string();
    let total = copy::estimate_size(&plan, usb_format.as_deref());
    let free = free_space(&nearest_existing(&dest));
    // the review table: what would happen to each song, nothing written
    if b.get("dry").and_then(Value::as_bool).unwrap_or(false) {
        let rows: Vec<Value> = plan
            .iter()
            .map(|(src, dst)| json!({"src": src, "dst": dst, "act": copy::preview_one(src, dst, usb_format.as_deref(), small_art)}))
            .chain(kept.iter().map(|(src, dst)| json!({"src": src, "dst": dst, "act": "list"})))
            .collect();
        return json!({"dry": true, "target": target, "rows": rows, "size": human(total), "free": human(free), "room": total <= free,
                      "playlist": playlist.is_some(), "new_dirs": crate::changes::new_dirs(plan.iter().map(|(_, d)| d.as_str())).len()});
    }
    if total > free {
        return json!({"error": format!("Not enough space: need about {}, only {} free there.", human(total), human(free))});
    }
    let id = format!(
        "{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            & 0xff_ffff_ffff
    );
    JOBS.lock().unwrap().insert(
        id.clone(),
        Job {
            total: plan.len(),
            dest: target.clone(),
            ..Default::default()
        },
    );
    let jid = id.clone();
    let count = plan.len();
    let lib = ctx.lib.clone();
    // the music folder chosen in Settings, also while it's away (the library then reads another)
    let music = discover::setting_str("music").filter(|_| !ctx.music_from_cli).unwrap_or_else(|| ctx.lib.root());
    // for Undo: the folders this copy makes, and the review table's ticks
    let made_dirs = crate::changes::new_dirs(plan.iter().map(|(_, d)| d.as_str()));
    let ticks = b.get("ticks").cloned().unwrap_or(Value::Null);
    std::thread::spawn(move || {
        // what was copied is remembered per destination: the folder, or the stick's playlist folder
        let key = if usb_format.is_some() {
            target.clone()
        } else {
            dest.clone()
        };
        let r: Transfer = copy::transfer(&plan, &key, usb_format.as_deref(), small_art, |k, src| {
            if let Some(j) = JOBS.lock().unwrap().get_mut(&jid) {
                j.n = k - 1;
                j.current = paths::basename(src).to_string();
            }
        });
        // the songs copied now and those already there, in the list's order
        let kept_n = kept.len();
        let mut pairs = r.pairs.clone();
        pairs.extend(kept);
        pairs.sort_by_key(|(s, _)| order.get(s).copied().unwrap_or(usize::MAX));
        let pl = match playlist.filter(|_| !pairs.is_empty()) {
            Some(f) => crate::playlists::write(&target, &list_name, crate::playlists::songs(&pairs, &meta), f, &music).map_err(|e| e.to_string()),
            None => Err(String::new()),
        };
        // Your sets in Mixxx: this one, with your own files (also the songs that didn't copy)
        let mut listed_srcs: Vec<(&String, &usize)> = order.iter().collect();
        listed_srcs.sort_by_key(|(_, k)| **k);
        let set_songs = listed_srcs
            .into_iter()
            .map(|(src, _)| {
                let [artist, title, album] = meta.get(src).cloned().unwrap_or_default();
                crate::sets::SetSong { path: src.clone(), artist, title, album, ..Default::default() }
            })
            .collect();
        crate::sets::remember(&lib, &list_name, &target, set_songs);
        // Recent changes, and Undo: what this copy made
        let pl_made = pl.as_ref().ok().and_then(|p| crate::changes::made(&p.file));
        if !r.made.is_empty() || pl_made.is_some() {
            let place = paths::basename(&target).to_string();
            let what = match r.made.len() {
                0 => format!("A playlist file in {place}"),
                n => format!("{} to {place}{}", plural(n, "song"), if pl_made.is_some() { ", with a playlist file" } else { "" }),
            };
            crate::changes::add(crate::changes::Change {
                id: jid.clone(),
                kind: "copy".into(),
                what,
                dest: target.clone(),
                files: r.made.iter().filter_map(|p| crate::changes::made(p)).collect(),
                dirs: made_dirs,
                playlist: pl_made,
                ticks,
                ..Default::default()
            });
        }
        if let Some(j) = JOBS.lock().unwrap().get_mut(&jid) {
            j.kept = kept_n;
            j.copied = r.copied;
            j.converted = r.converted;
            j.skipped = r.skipped;
            j.unchecked = r.unchecked;
            j.errors = r.errors.clone();
            j.done_srcs = r.pairs.iter().map(|(s, _)| s.clone()).collect();
            match pl {
                Ok(p) => {
                    j.playlist = Some(p.file);
                    j.playlist_away = p.away;
                }
                Err(e) if !e.is_empty() => j.errors.push(copy::CopyError {
                    src: "the playlist file".into(),
                    msg: e,
                }),
                _ => {}
            }
            for e in j.errors.iter().take(20) {
                crate::log::note(&format!("copying {}: {}", paths::basename(&e.src), e.msg));
            }
            j.n = j.total;
            j.current.clear();
            j.finished = true;
        }
    });
    json!({"job": id, "count": count, "size": human(total)})
}

fn start_rekordbox(ctx: &Ctx, b: &Value) -> Value {
    let stick_raw = s(b, "stick").trim();
    if stick_raw.is_empty() {
        return json!({"error": "Pick your USB stick first."});
    }
    let stick = rekordbox::stick_path(stick_raw);
    if !paths::isdir(&stick) {
        return json!({"error": format!("{stick} isn't there (is the stick plugged in?)")});
    }
    // write-protected or made read-only: said now, before any analysis
    if let Err(e) = paths::can_write(&stick) {
        return json!({"error": rekordbox::plain_or_cleaned(&format!("can't write to {stick} ({e})"))});
    }
    let library = ctx.lib.roots();
    if let Err(e) = rekordbox::not_the_library(&stick, &library) {
        return json!({"error": e});
    }
    let name = s(b, "name").trim().to_string();
    if name.is_empty() {
        return json!({"error": "Give the playlist a name."});
    }
    let convert = match s(b, "convert") {
        "" | "aiff" => rekordbox::parse_convert("aiff"),
        "none" => None,
        c @ ("mp3" | "wav") => rekordbox::parse_convert(c),
        _ => return json!({"error": "Unknown format."}),
    };
    // also for Denon, Numark and RANE decks: the Engine DJ library's schema ("" = no)
    let engine = s(b, "engine").trim().to_string();
    if !engine.is_empty() && crate::enginestick::version_name(&engine).is_none() {
        return json!({"error": "Unknown Engine DJ version."});
    }
    // the songs: ticked in a set, or every song in a folder
    let guest = crate::home::guest().is_some();
    let folder_items: Option<Vec<Value>> = Some(s(b, "folder").trim()).filter(|f| !f.is_empty()).map(|f| {
        let f = paths::abspath(&paths::expanduser(f));
        crate::sticks::folder_songs(&f, 5000).into_iter().map(|src| json!({"src": src, "rel": paths::relpath(&src, &f)})).collect()
    });
    let item = |it: &Value| {
        let src = it.get("src")?.as_str()?.to_string();
        // on a guest, a song of the music folder it doesn't have comes from the home
        let at_home = guest && !paths::isfile(&src) && crate::home::song_token(&src).is_some();
        let src = if at_home || ctx.local_only { Some(src) } else { library_file(ctx, &src) };
        let src = src.filter(|s| at_home || paths::isfile(s))?;
        let rel = it.get("rel").and_then(Value::as_str).unwrap_or_else(|| paths::basename(&src)).to_string();
        // dubplate's reading of the file name, for songs without tags
        let t = crate::library::parse_track(src.clone(), rel, 0);
        Some(rekordbox::Song { path: src, artist: t.artist, title: t.title, album: t.album })
    };
    let songs: Vec<rekordbox::Song> =
        folder_items.as_ref().or(b.get("items").and_then(Value::as_array)).map(|a| a.iter().filter_map(item).collect()).unwrap_or_default();
    // Set's spares, in a folder beside the playlist (rekordbox::spare_playlists); not for a
    // folder. Sent with none: the ones the stick has are emptied; not sent: left as they are
    let spares: Option<Vec<rekordbox::SpareList>> = b.get("spares").and_then(Value::as_array).filter(|_| folder_items.is_none()).map(|a| {
        a.iter()
            .filter_map(|l| {
                let slot = usize::try_from(l.get("slot")?.as_u64()?).ok().filter(|n| (1..=crate::sets::MAX_SONGS).contains(n))?;
                let title = l.get("title").and_then(Value::as_str).unwrap_or("").chars().take(80).collect();
                let songs: Vec<rekordbox::Song> = l.get("items")?.as_array()?.iter().take(8).filter_map(item).collect();
                (!songs.is_empty()).then_some(rekordbox::SpareList { slot, title, songs })
            })
            .collect()
    });
    if songs.is_empty() {
        return json!({"error": if folder_items.is_some() { "There are no songs in that folder." } else { "Nothing selected to put on the stick." }});
    }
    // clearly too big for the stick: said now, not after the analysis (rbxport checks exactly later)
    // (a song goes on once, however many songs it's a spare for)
    let mut once = std::collections::HashSet::new();
    let all: Vec<rekordbox::Song> =
        songs.iter().chain(spares.iter().flatten().flat_map(|l| &l.songs)).filter(|s| once.insert(paths::normcase(&s.path))).cloned().collect();
    let need = rekordbox::least_space(&stick, &all, s(b, "convert") == "mp3");
    let free = free_space(&stick);
    if need > free {
        return json!({"error": format!("Not enough space on the stick: these songs need at least {}, it has {} free.", human(need), human(free))});
    }
    if RESTART_PENDING.load(std::sync::atomic::Ordering::SeqCst) {
        return json!({"error": RESTARTING});
    }
    if RB_BUSY.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return json!({"error": "A rekordbox stick is already being made; wait for it to finish."});
    }
    let id = format!(
        "rb{:x}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() & 0xff_ffff_ffff
    );
    {
        let mut jobs = RB_JOBS.lock().unwrap();
        // finished jobs are kept a while (another tab may still be showing one)
        jobs.retain(|_, j| !j.finished || j.started.elapsed().as_secs() < 3600);
        jobs.insert(id.clone(), RbJob { started: std::time::Instant::now(), stick: stick.clone(), name: s(b, "name").to_string(), progress: rekordbox::Progress { stage: "starting".into(), total: all.len(), ..Default::default() }, songs: songs.len(), finished: false, error: None, report: None });
    }
    let jid = id.clone();
    let count = all.len();
    let ticks = b.get("ticks").cloned().unwrap_or(Value::Null);
    let lib = ctx.lib.clone();
    std::thread::spawn(move || {
        struct Free;
        impl Drop for Free {
            fn drop(&mut self) {
                RB_BUSY.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let _free = Free;
        let set = |f: &dyn Fn(&mut RbJob)| {
            if let Some(j) = RB_JOBS.lock().unwrap().get_mut(&jid) {
                f(j);
            }
        };
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rekordbox::export_set_with(&stick, &name, &songs, spares.as_deref(), convert, &engine, &library, &|p| set(&|j| j.progress = p.clone()))
        }))
        .unwrap_or_else(|_| Err("dubplate hit a bug writing the stick. If it had a library, it was backed up first (see Backups below).".into()));
        // Recent changes, and Undo: the backup made just before (a stick that had no library has none)
        if let Ok(rep) = &r {
            // Your sets in Mixxx: this playlist, with your own files
            let set_songs = songs.iter().map(|x| crate::sets::SetSong { path: x.path.clone(), artist: x.artist.clone(), title: x.title.clone(), album: x.album.clone(), ..Default::default() }).collect();
            crate::sets::remember(&lib, &name, &join(&stick, &name), set_songs);
            if rep.copied > 0 || rep.backup.is_some() {
                crate::changes::add(crate::changes::Change {
                    id: jid.clone(),
                    kind: "stick".into(),
                    what: format!("“{}” on {} ({})", rep.playlist, paths::basename(&stick), plural(rep.tracks, "song")),
                    dest: stick.clone(),
                    backup: rep.backup.clone(),
                    ticks: ticks.clone(),
                    ..Default::default()
                });
            }
        }
        set(&|j| {
            match &r {
                Ok(rep) => j.report = Some(rep.clone()),
                Err(e) => {
                    let e = rekordbox::plain_or_cleaned(e);
                    crate::log::note(&format!("the stick {}: {e}", paths::basename(&stick)));
                    j.error = Some(e);
                }
            }
            j.finished = true;
        });
    });
    json!({"job": id, "count": count})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_library_filters_the_song_panel_a_playlist_to_download_and_the_job_bar() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path().join("app"));
        let root = tmp.path().join("Music");
        std::fs::create_dir_all(&root).unwrap();
        for n in ["Band - Song.mp3", "Band - Song.flac", "Other - Thing.mp3"] {
            std::fs::write(root.join(n), n).unwrap();
        }
        let lib = Arc::new(Library::new(&root.to_string_lossy()));
        lib.scan(|_| {});
        let ctx = Ctx { lib: lib.clone(), dest: None, local_only: true, allow_hosts: vec![], music_from_cli: true, port: 8765 };
        let p = |n: &str| root.join(n).to_string_lossy().into_owned();
        // typed filters: a format; an unknown colour matches nothing; nothing analysed is "to do"
        let r = crate::analysis::library(&lib, &json!({"formats": ["FLAC"]}));
        assert_eq!(r["matched"], 1, "{r}");
        assert_eq!(r["rows"][0]["path"], p("Band - Song.flac"));
        assert_eq!(r["rows"][0]["todo"], true);
        assert_eq!(crate::analysis::library(&lib, &json!({"color": "Mauve"}))["matched"], 0);
        assert_eq!(crate::analysis::library(&lib, &json!({"formats": ["mp3"]}))["matched"], 2);
        let one = crate::analysis::library(&lib, &json!({"path": p("Other - Thing.mp3")}));
        assert_eq!((one["matched"].as_u64(), one["rows"][0]["title"].as_str()), (Some(1), Some("Thing")));
        // the song panel: the other version, and a copy dubplate made (one deleted since isn't)
        let dest = tmp.path().join("Gig");
        std::fs::create_dir_all(&dest).unwrap();
        let (kept, gone) = (dest.join("Band - Song.mp3"), dest.join("old.mp3"));
        std::fs::write(&kept, "x").unwrap();
        copy::Ledger::record(&dest.to_string_lossy(), &[(p("Band - Song.mp3"), kept.to_string_lossy().into_owned())]);
        copy::Ledger::record(&tmp.path().join("Elsewhere").to_string_lossy(), &[(p("Band - Song.mp3"), gone.to_string_lossy().into_owned())]);
        let si = song_info(&ctx, &json!({"path": p("Band - Song.mp3")}));
        let versions: Vec<&str> = si["versions"].as_array().unwrap().iter().filter_map(|v| v["path"].as_str()).collect();
        assert_eq!(versions, [p("Band - Song.flac")], "{si}");
        assert_eq!(si["copies"], json!([kept.to_string_lossy()]));
        assert!(song_info(&ctx, &json!({"path": p("Nope.mp3")}))["error"].is_string());
        // a playlist of the songs where they are: songs not in the library are left out
        let item = |n: &str| json!({"src": p(n), "artist": "Band", "title": "Song"});
        let pl = set_playlist(&ctx, &json!({"name": "Friday", "format": "m3u", "items": [item("Band - Song.mp3"), item("Gone.mp3")]}));
        assert_eq!(pl["songs"], 1, "{pl}");
        assert!(pl["body"].as_str().unwrap().contains(&crate::traktor::plain_path(&p("Band - Song.mp3"))), "{pl}");
        assert!(pl["file"].as_str().unwrap().ends_with(".m3u8"));
        assert!(set_playlist(&ctx, &json!({"format": "nml", "items": [item("Gone.mp3")]}))["error"].is_string());
        // the job bar sees everything that can run
        let j = jobs_view(&ctx);
        for k in ["scan", "analysis", "genres", "outside", "copies", "sticks", "searching"] {
            assert!(!j[k].is_null(), "{k} in {j}");
        }
    }

    #[test]
    fn a_playlist_lists_songs_copied_before_without_copying_them_again() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path().join("app"));
        let root = tmp.path().join("Music");
        std::fs::create_dir_all(&root).unwrap();
        for n in ["a", "b", "c"] {
            std::fs::write(root.join(format!("{n}.mp3")), n).unwrap();
        }
        let ctx = Ctx {
            lib: Arc::new(Library::new(&root.to_string_lossy())),
            dest: None,
            local_only: true,
            allow_hosts: vec![],
            music_from_cli: true,
            port: 8765,
        };
        let dest = tmp.path().join("Set");
        let dest_s = dest.to_string_lossy().into_owned();
        let item = |n: &str, k: u64, keep: bool| json!({"src": root.join(format!("{n}.mp3")).to_string_lossy(), "rel": format!("{n}.mp3"), "n": k, "keep": keep});
        let run = |items: Vec<Value>| -> Job {
            let r = start_copy(&ctx, &json!({"dest": dest_s, "items": items, "playlist": true, "playlist_format": "m3u"}));
            let id = r["job"].as_str().unwrap_or_else(|| panic!("{r}")).to_string();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                if let Some(j) = JOBS.lock().unwrap().get(&id).filter(|j| j.finished) {
                    break j.clone();
                }
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let lines = |file: &Option<String>| -> Vec<String> {
            std::fs::read_to_string(file.as_ref().unwrap()).unwrap().lines().skip(1).map(str::to_string).collect()
        };
        // the first time, a and c
        let j = run(vec![item("a", 1, false), item("c", 3, false)]);
        assert_eq!((j.copied, j.kept), (2, 0));
        // then b is new: a and c are listed where they are, in the list's order, not copied again
        std::fs::write(dest.join("a.mp3"), "changed so a second copy would be noticed").unwrap();
        let j = run(vec![item("a", 1, true), item("b", 2, false), item("c", 3, true)]);
        assert_eq!((j.copied, j.kept), (1, 2));
        assert_eq!(lines(&j.playlist), ["a.mp3", "b.mp3", "c.mp3"]);
        assert!(!dest.join("a (2).mp3").exists());
        // nothing new: only the playlist is written
        let j = run(vec![item("a", 1, true), item("b", 2, true), item("c", 3, true)]);
        assert_eq!((j.copied, j.skipped, j.kept), (0, 0, 3));
        assert_eq!(lines(&j.playlist), ["a.mp3", "b.mp3", "c.mp3"]);
        // without a playlist, songs only for the playlist aren't copied
        let r = start_copy(&ctx, &json!({"dest": dest_s, "items": [item("a", 1, true)], "playlist": false}));
        assert_eq!(r["error"], "Nothing selected to copy.");
        std::env::remove_var("LOCALAPPDATA");
    }

    #[test]
    fn soulseek_searches_go_one_at_a_time_in_list_order() {
        let _g = crate::paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path());
        // as strict as the real slskd: a second search while one runs gets 429
        let (url, log) = crate::slskd::tests::fake_slskd_busy("a-proper-api-key-123", 1);
        crate::discover::save_setting("slskd_url", Value::from(url.as_str()));
        crate::discover::save_setting("slskd_key", Value::from("a-proper-api-key-123"));
        let songs = ["Robyn - Honey", "Robyn - Dancing On My Own", "Chromatics - Kill for Love", "Anoraak - Nightdrive"];
        let body = json!({"songs": songs.iter().enumerate().map(|(k, s)| {
            let (a, t) = s.split_once(" - ").unwrap();
            json!({"key": k.to_string(), "artist": a, "title": t})
        }).collect::<Vec<_>>()});
        let job = start_search(&body)["job"].as_str().unwrap().to_string();
        // at first every song waits, and each knows its place in the line
        let first = search_status(&job);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let done = loop {
            let st = search_status(&job);
            if st["done"].as_bool() == Some(true) {
                break st;
            }
            assert!(std::time::Instant::now() < deadline, "searches didn't finish: {st}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        };
        for k in 0..songs.len() {
            let it = &done["items"][k.to_string()];
            assert_eq!(it["state"], "done", "song {k}: {it}");
            assert!(it.get("ahead").is_none());
        }
        assert!(first["items"]["3"]["ahead"].as_u64().is_some_and(|a| a >= 2), "{first}");
        // searches never overlapped: each one was tidied away before the next began, and the
        // only 429 was the one slskd was told to give
        let log = log.lock().unwrap();
        let mut open = false;
        let mut order = Vec::new();
        for l in log.iter() {
            if l.starts_with("POST /api/v0/searches ") {
                assert!(!open, "a search started while another was running:\n{}", log.join("\n"));
                open = true;
                order.push(serde_json::from_str::<Value>(l.splitn(3, ' ').nth(2).unwrap()).unwrap()["searchText"].as_str().unwrap().to_string());
            } else if l.starts_with("DELETE /api/v0/searches/") || l == "429" {
                open = false; // tidied away, or turned down
            }
        }
        assert_eq!(log.iter().filter(|l| *l == "429").count(), 1);
        // in list order (the busy retry repeats the first one; songs not found are also tried
        // without the artist, right after)
        let want: Vec<String> = songs.iter().map(|s| { let (a, t) = s.split_once(" - ").unwrap(); slskd::query(a, t) }).collect();
        order.dedup();
        order.retain(|q| want.contains(q));
        assert_eq!(order, want);
    }

    #[test]
    fn ranges_follow_the_standard() {
        assert_eq!(parse_range(None, 100), Range::Full);
        assert_eq!(parse_range(Some("bytes=0-9"), 100), Range::Part(0, 9));
        assert_eq!(parse_range(Some("bytes=90-"), 100), Range::Part(90, 99));
        assert_eq!(parse_range(Some("bytes=90-500"), 100), Range::Part(90, 99));
        assert_eq!(parse_range(Some("bytes=-10"), 100), Range::Part(90, 99));
        assert_eq!(parse_range(Some("bytes=-500"), 100), Range::Part(0, 99));
        assert_eq!(parse_range(Some("bytes=100-"), 100), Range::Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=-0"), 100), Range::Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=50-10"), 100), Range::Full);
        assert_eq!(parse_range(Some("bytes=abc"), 100), Range::Full);
        assert_eq!(parse_range(Some("bytes=0-1,5-6"), 100), Range::Full);
        assert_eq!(parse_range(Some("bytes=+5-9"), 100), Range::Full);
        assert_eq!(parse_range(Some("bytes=0-"), 0), Range::Unsatisfiable);
    }

    #[allow(non_snake_case)]
    fn HA(host: &str, local_only: bool) -> bool {
        host_allowed(
            host,
            local_only,
            &[
                "dahlias-den".to_string(),
                "dubplate.example.com".to_string(),
            ],
        )
    }

    #[test]
    fn only_the_pages_own_address() {
        assert!(HA("dahlias-den.fritz.box:8765", false)); // the machine's own name, any suffix
        assert!(HA("dubplate.example.com", false)); // allowed with --allow-host
        assert!(HA("myserver.lan.:8765", false)); // trailing dot
        assert!(!HA("dahlias-den.fritz.box:8765", true)); // not reachable from the network: localhost only
        assert!(!HA("dahlias-denx.evil.example", false));
        assert!(HA("localhost:8765", true));
        assert!(HA("127.0.0.1:8765", true));
        assert!(HA("[::1]:8765", true));
        assert!(!HA("evil.example:8765", true));
        assert!(!HA("192.168.0.26:8765", true));
        assert!(!HA("", true));
        // reachable from the network: this machine's names and addresses, never a website's
        assert!(HA("192.168.0.26:8765", false));
        assert!(HA("dahlias-den:8765", false));
        assert!(HA("dahlias-den.local:8765", false));
        assert!(HA("[fe80::1]:8765", false));
        assert!(!HA("evil.example:8765", false));
        assert!(!HA("127.0.0.1.evil.example", false));
        assert!(!HA("", false));
    }

    #[test]
    fn preview_and_copies_stay_inside_the_library() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Music");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("in.mp3"), b"x").unwrap();
        std::fs::write(tmp.path().join("out.mp3"), b"x").unwrap();
        let ctx = Ctx {
            lib: Arc::new(Library::new(&root.to_string_lossy())),
            dest: None,
            local_only: true,
            allow_hosts: vec![],
            music_from_cli: false,
            port: 8765,
        };
        let r = root.to_string_lossy().into_owned();
        let in_library = |p: &str| library_file(&ctx, p);
        assert_eq!(in_library(&paths::join(&r, "in.mp3")), Some(paths::join(&r, "in.mp3")));
        assert!(in_library(&paths::join(&r, &format!("..{}out.mp3", paths::SEP))).is_none());
        assert!(in_library(&tmp.path().join("out.mp3").to_string_lossy()).is_none());
        assert!(in_library(&paths::join(&r, "nope.mp3")).is_none());
        // a symlinked folder in the library: "link/../x" is checked as <library>/x, so that's what is opened,
        // never the x next to where the link points (that one used to be served)
        #[cfg(unix)]
        {
            let away = tmp.path().join("away");
            std::fs::create_dir_all(away.join("sub")).unwrap();
            std::fs::write(away.join("secret.mp3"), b"outside").unwrap();
            std::fs::write(away.join("in.mp3"), b"outside").unwrap();
            std::os::unix::fs::symlink(away.join("sub"), root.join("link")).unwrap();
            assert!(in_library(&format!("{r}/link/../secret.mp3")).is_none());
            assert_eq!(in_library(&format!("{r}/link/../in.mp3")), Some(paths::join(&r, "in.mp3")));
            assert!(in_library(&format!("{r}/link/../../away/secret.mp3")).is_none());
        }
    }

    #[test]
    fn url_and_base64_decoding() {
        assert_eq!(decode_url("a%20b+c%2Fd"), "a b c/d");
        assert_eq!(decode_url("100%"), "100%");
        assert_eq!(decode_b64("aGVsbG8gd29ybGQ="), b"hello world");
    }

    #[test]
    fn buy_links_go_to_known_shops_in_their_order() {
        assert_eq!(check_buy(&serde_json::json!(["qobuz", "bandcamp", "qobuz"])).unwrap(), ["bandcamp", "qobuz"]);
        assert!(check_buy(&serde_json::json!([])).unwrap().is_empty());
        assert_eq!(check_buy(&serde_json::json!(["amazon"])).unwrap_err(), "Unknown shop: \"amazon\".");
        assert!(check_buy(&serde_json::json!("bandcamp")).is_err());
    }
}
