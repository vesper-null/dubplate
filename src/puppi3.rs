//! puppi3's Track Analyzer, recommended beside dubplate. It works out genres, moods, colours
//! and a hype score from the sound and writes them into Traktor or rekordbox; dubplate reads
//! those and does the rest (sticks, copies, tags). Settings → DJ apps shows whether it's on this
//! computer and opens its page while it runs, or installs it: the newest release's installer for
//! this computer (its 2.0 betas included: that's where its installers are), checked against the
//! SHA-256 GitHub gives for the file, saved in Downloads and opened. Installing is the user's
//! click: nothing is downloaded otherwise. In Docker nothing is installed: dubplate can't put apps
//! on the computer from inside its container (a download there lands in the container's own
//! folders), so the page sends the user to its releases; it's seen as there when its data folder
//! is mounted into the container at its own path.

use crate::paths::{self, join};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::sync::{LazyLock, Mutex};

const REPO: &str = "puppi3-music/puppi3s-track-analyzer";
/// where its page opens
const PORT: u16 = 8766;

/// its data folder: there once it has run on this computer
pub(crate) fn data_dir() -> String {
    if cfg!(windows) {
        join(&std::env::var("LOCALAPPDATA").unwrap_or_default(), "Puppi3's Track Analyzer")
    } else if cfg!(target_os = "macos") {
        join(&paths::home(), "Library/Application Support/Puppi3's Track Analyzer")
    } else {
        let base = std::env::var("XDG_DATA_HOME").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| join(&paths::home(), ".local/share"));
        join(&base, "puppi3s-track-analyzer")
    }
}

/// its page answers on this computer (in Docker: on the server, through Docker's gateway)
fn running() -> bool {
    let at = |ip: std::net::IpAddr| std::net::TcpStream::connect_timeout(&(ip, PORT).into(), std::time::Duration::from_millis(300)).is_ok();
    at([127, 0, 0, 1].into()) || crate::docker::host_gateway().is_some_and(at)
}

/// why dubplate in Docker doesn't install it
const IN_DOCKER: &str = "dubplate runs in Docker here, so it can't install apps on this computer. Install puppi3's Track Analyzer on the computer itself, from its releases.";

/// its 1.5: the last that starts on an Intel Mac or an older Linux
const OLD_ONE: &str = "https://github.com/puppi3-music/puppi3s-track-analyzer/releases/tag/v1.5.0";

/// its 2.0 and later don't start on an Intel Mac or on a Linux older than glibc 2.38: there it
/// isn't offered, and the page sends the user to its 1.5
fn too_old() -> Option<&'static str> {
    if cfg!(target_os = "macos") && std::env::consts::ARCH == "x86_64" {
        return Some("Its version 2.0 needs a Mac with Apple silicon (M1 or later), so on this Mac use its 1.5:");
    }
    if cfg!(target_os = "linux") && !crate::docker::on() && glibc().is_some_and(|v| v < (2, 38)) {
        return Some("Its version 2.0 needs a newer Linux (Ubuntu 24.04, Debian 13, Fedora 39 or later), so here use its 1.5:");
    }
    None
}

/// this Linux's glibc version, as `getconf GNU_LIBC_VERSION` says it ("glibc 2.39"); None
/// where there's no glibc (dubplate itself doesn't use it: it's built on its own)
fn glibc() -> Option<(u32, u32)> {
    let out = std::process::Command::new("getconf").arg("GNU_LIBC_VERSION").output().ok()?;
    glibc_version(&String::from_utf8_lossy(&out.stdout))
}

fn glibc_version(s: &str) -> Option<(u32, u32)> {
    let mut p = s.trim().strip_prefix("glibc ")?.split('.');
    Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?))
}

/// an install: where it got to
#[derive(Serialize, Clone, Default)]
struct Install {
    /// "finding", "downloading", "done", or "" (none yet)
    stage: String,
    got: u64,
    total: u64,
    version: String,
    file: String,
    /// the installer was opened (Windows: its setup; Mac: its disk image)
    opened: bool,
    /// Linux: the line that installs it (it needs the user's password)
    command: String,
    error: String,
}

static INSTALL: LazyLock<Mutex<Install>> = LazyLock::new(Default::default);

fn with<T>(f: impl FnOnce(&mut Install) -> T) -> T {
    f(&mut INSTALL.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
}

/// for Settings: on this computer? running? an install under way or done?
pub fn status() -> Value {
    json!({
        "installed": std::path::Path::new(&data_dir()).is_dir(),
        "running": running(),
        "page": format!("http://127.0.0.1:{PORT}"),
        "releases": format!("https://github.com/{REPO}/releases"),
        "install": with(|i| i.clone()),
        "docker": crate::docker::on(),
        "old": too_old(),
        "old_page": OLD_ONE,
    })
}

/// start installing it, in the background (Settings follows `status`)
pub fn start_install() -> Value {
    if crate::docker::on() {
        return json!({"error": IN_DOCKER});
    }
    let busy = with(|i| {
        if matches!(i.stage.as_str(), "finding" | "downloading") {
            return true;
        }
        *i = Install { stage: "finding".into(), ..Default::default() };
        false
    });
    if busy {
        return json!({"error": "It's being downloaded already."});
    }
    std::thread::spawn(|| {
        let r = std::panic::catch_unwind(install).unwrap_or_else(|_| Err("Something went wrong while installing it.".into()));
        with(|i| match r {
            Ok(()) => i.stage = "done".into(),
            Err(e) => {
                i.stage = String::new();
                i.error = e;
            }
        });
    });
    json!({"ok": true})
}

/// does a release file install it on this computer?
fn for_this_computer(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    if cfg!(windows) {
        n.ends_with("setup.exe")
    } else if cfg!(target_os = "macos") {
        n.ends_with(".dmg") && (n.contains(std::env::consts::ARCH) || (std::env::consts::ARCH == "aarch64" && n.contains("arm64")))
    } else {
        std::env::consts::ARCH == "x86_64" && n.ends_with("_amd64.deb")
    }
}

/// where downloads go: the user's Downloads folder (else dubplate's own)
fn downloads() -> String {
    let d = join(&paths::home(), "Downloads");
    if std::path::Path::new(&d).is_dir() {
        d
    } else {
        paths::app_dir()
    }
}

fn install() -> Result<(), String> {
    if let Some(m) = too_old() {
        return Err(format!("{m} {OLD_ONE}"));
    }
    // only the program's name and version are sent, as with every other outside request
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout_read(std::time::Duration::from_secs(60))
        .user_agent(&format!("dubplate/{}", env!("CARGO_PKG_VERSION")))
        .build();
    let list: Vec<Value> = agent
        .get(&format!("https://api.github.com/repos/{REPO}/releases?per_page=15"))
        .call()
        .map_err(|e| format!("GitHub didn't answer ({e})."))?
        .into_json()
        .map_err(|e| format!("GitHub's answer couldn't be read ({e})."))?;
    // the newest release with an installer for this computer ("dev" builds left out)
    let found = list.iter().filter(|r| r["draft"] != true && r["tag_name"].as_str().is_some_and(|t| t.starts_with('v'))).find_map(|r| {
        let a = r["assets"].as_array()?.iter().find(|a| a["name"].as_str().is_some_and(for_this_computer))?;
        Some((r["tag_name"].as_str().unwrap_or_default().to_string(), a.clone()))
    });
    let Some((version, asset)) = found else {
        return Err("Its releases have no installer for this computer: get the zip from its release page instead.".into());
    };
    let name = asset["name"].as_str().unwrap_or_default().to_string();
    // a plain file name: nothing that could point outside Downloads
    if name.is_empty() || name.contains(['/', '\\']) || name.starts_with('.') {
        return Err("Its release file has an odd name, so dubplate left it.".into());
    }
    let url = asset["browser_download_url"].as_str().unwrap_or_default().to_string();
    if !url.starts_with(&format!("https://github.com/{REPO}/releases/download/")) {
        return Err("Its release file isn't where dubplate expects it, so it left it.".into());
    }
    let sha = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase);
    let total = asset["size"].as_u64().unwrap_or(0);
    let file = join(&downloads(), &name);
    with(|i| {
        i.stage = "downloading".into();
        i.total = total;
        i.version = version.clone();
        i.file = file.clone();
    });
    // already downloaded (and the same file): not again
    let have = std::fs::read(&file).ok().filter(|b| sha.as_deref().is_some_and(|s| hex(&Sha256::digest(b)) == s));
    let bytes = match have {
        Some(b) => b,
        None => {
            let resp = agent.get(&url).call().map_err(|e| format!("The download didn't start ({e})."))?;
            let mut r = resp.into_reader().take(1 << 30);
            let mut buf = Vec::with_capacity(total.min(1 << 30) as usize);
            let mut chunk = vec![0u8; 1 << 16];
            loop {
                let n = r.read(&mut chunk).map_err(|e| format!("The download stopped ({e})."))?;
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                with(|i| i.got = buf.len() as u64);
            }
            buf
        }
    };
    if let Some(s) = &sha {
        if hex(&Sha256::digest(&bytes)) != *s {
            let _ = std::fs::remove_file(&file);
            return Err("The download didn't match the file on GitHub (its SHA-256 differs), so dubplate threw it away. Try again.".into());
        }
    } else if total > 0 && bytes.len() as u64 != total {
        return Err("The download is incomplete. Try again.".into());
    }
    paths::write_atomic(&file, &bytes).map_err(|e| format!("dubplate couldn't save it in {} ({e}).", downloads()))?;
    with(|i| i.got = bytes.len() as u64);
    open(&file)
}

/// hand the installer to the computer: Windows runs its setup, a Mac opens its disk image;
/// Linux needs the user's password for a .deb, so it gets the line to type (and the folder)
fn open(file: &str) -> Result<(), String> {
    use std::process::Command;
    if cfg!(windows) {
        Command::new(file).spawn().map_err(|e| format!("Its setup is in your Downloads, but dubplate couldn't start it ({e}). Double-click it there."))?;
        with(|i| i.opened = true);
    } else if cfg!(target_os = "macos") {
        Command::new("open").arg(file).spawn().map_err(|e| format!("It's in your Downloads, but dubplate couldn't open it ({e}). Double-click it there."))?;
        with(|i| i.opened = true);
    } else {
        with(|i| i.command = format!("sudo apt install '{}'", file.replace('\'', r"'\''")));
        crate::server::open_browser(paths::dirname(file));
    }
    Ok(())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_glibc_version() {
        assert_eq!(glibc_version("glibc 2.39\n"), Some((2, 39)));
        assert_eq!(glibc_version("glibc 2.35"), Some((2, 35)));
        assert!(glibc_version("glibc 2.35").unwrap() < (2, 38) && (2, 41) >= (2, 38));
        assert_eq!(glibc_version(""), None);
        assert_eq!(glibc_version("musl 1.2"), None);
    }

    #[test]
    fn picks_the_installer_for_this_computer() {
        let names = ["puppi3s-track-analyzer-2.0.0b2-macos-arm64.dmg", "puppi3s-track-analyzer-2.0.0b2-setup.exe", "puppi3s-track-analyzer-2.0.0b2.zip", "puppi3s-track-analyzer_2.0.0b2_amd64.deb"];
        let picked: Vec<&str> = names.iter().copied().filter(|n| for_this_computer(n)).collect();
        assert!(picked.len() <= 1, "one at most: {picked:?}");
        assert!(!picked.iter().any(|n| n.ends_with(".zip")), "never the zip");
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(picked, ["puppi3s-track-analyzer_2.0.0b2_amd64.deb"]);
        }
        if cfg!(windows) {
            assert_eq!(picked, ["puppi3s-track-analyzer-2.0.0b2-setup.exe"]);
        }
    }
}
