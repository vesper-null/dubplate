//! The decks a DJ plays on (Settings → Sticks → My decks), and whether a stick suits them: the
//! file system and partition map each one reads, and whether it plays FLAC. A stick a deck can't
//! read shows nothing on it, the classic gig-night failure: big new sticks come formatted exFAT,
//! and a Mac or Windows formats big drives with a GPT partition map, while most Pioneer decks read
//! only FAT16, FAT32 or HFS+ on an MBR one. The choice also sets what a rekordbox stick converts
//! by default: FLAC stays FLAC only when every deck plays it.

use serde::Serialize;
use serde_json::Value;

pub struct Deck {
    /// kept in settings.json ("decks")
    pub id: &'static str,
    pub name: &'static str,
    /// Denon, Numark and RANE decks run Engine DJ: they need the stick's Engine DJ library
    pub engine: bool,
    /// reads exFAT sticks (Pioneer: the CDJ-3000 generation, on current firmware)
    pub exfat: bool,
    /// plays FLAC
    pub flac: bool,
}

const fn pioneer(id: &'static str, name: &'static str, exfat: bool, flac: bool) -> Deck {
    Deck { id, name, engine: false, exfat, flac }
}
const fn engine(id: &'static str, name: &'static str) -> Deck {
    Deck { id, name, engine: true, exfat: true, flac: true }
}

/// Newest first within each maker. Pioneer: AlphaTheta's list of exFAT players (CDJ-3000 with
/// firmware 1.20, XDJ-XZ 1.23, XDJ-RX3 1.11; then the CDJ-3000X, XDJ-AZ, OPUS-QUAD and
/// OMNIS-DUO); every one reads FAT16, FAT32 and HFS+, none NTFS. GPT counts as unreadable on all
/// of them: no Pioneer source says any reads it, and an MBR stick plays everywhere.
pub const DECKS: &[Deck] = &[
    pioneer("cdj-3000x", "CDJ-3000X", true, true),
    pioneer("cdj-3000", "CDJ-3000", true, true),
    pioneer("cdj-2000nxs2", "CDJ-2000NXS2", false, true),
    pioneer("cdj-2000nxs", "CDJ-2000NXS", false, false),
    pioneer("cdj-2000", "CDJ-2000", false, false),
    pioneer("cdj-900nxs", "CDJ-900NXS", false, false),
    pioneer("cdj-900", "CDJ-900", false, false),
    pioneer("cdj-850", "CDJ-850", false, false),
    pioneer("cdj-350", "CDJ-350", false, false),
    pioneer("xdj-1000mk2", "XDJ-1000MK2", false, true),
    pioneer("xdj-1000", "XDJ-1000", false, false),
    pioneer("xdj-700", "XDJ-700", false, false),
    pioneer("xdj-az", "XDJ-AZ", true, true),
    pioneer("opus-quad", "OPUS-QUAD", true, true),
    pioneer("omnis-duo", "OMNIS-DUO", true, true),
    pioneer("xdj-xz", "XDJ-XZ", true, true),
    pioneer("xdj-rx3", "XDJ-RX3", true, true),
    pioneer("xdj-rx2", "XDJ-RX2", false, true),
    pioneer("xdj-rx", "XDJ-RX", false, false),
    pioneer("xdj-rr", "XDJ-RR", false, false),
    // Engine DJ hardware reads exFAT, FAT32, NTFS, HFS+ and ext4 on either partition map
    engine("denon", "Denon DJ (Prime, SC6000, SC5000, SC Live…)"),
    engine("numark", "Numark (Mixstream Pro…)"),
    engine("rane", "RANE (Performer…)"),
];

pub fn by_id(id: &str) -> Option<&'static Deck> {
    DECKS.iter().find(|d| d.id == id)
}

/// the decks chosen in Settings, in the table's order
pub fn chosen() -> Vec<&'static Deck> {
    let ids = crate::discover::setting_list("decks");
    DECKS.iter().filter(|d| ids.iter().any(|i| i == d.id)).collect()
}

/// check the ids the Settings panel sent: known ones only, each once
pub fn check_setting(v: &Value) -> Result<Vec<String>, String> {
    let list = v.as_array().ok_or("The decks are a list.")?;
    let mut ids = Vec::new();
    for id in list.iter().filter_map(Value::as_str) {
        if by_id(id).is_none() {
            return Err(format!("Unknown deck: {id}."));
        }
        if !ids.iter().any(|i| i == id) {
            ids.push(id.to_string());
        }
    }
    Ok(ids)
}

/// what a rekordbox stick converts songs to by default: nothing when every deck plays FLAC,
/// else AIFF (and AIFF when no decks are chosen, as before)
pub fn default_convert(decks: &[&Deck]) -> &'static str {
    if !decks.is_empty() && decks.iter().all(|d| d.flac) {
        "none"
    } else {
        "aiff"
    }
}

/// the decks, for the page: the table, and which ones are chosen
pub fn view() -> Value {
    let on = crate::discover::setting_list("decks");
    serde_json::json!({
        "all": DECKS.iter().map(|d| serde_json::json!({"id": d.id, "name": d.name, "engine": d.engine, "exfat": d.exfat, "flac": d.flac})).collect::<Vec<_>>(),
        "chosen": DECKS.iter().filter(|d| on.iter().any(|i| i == d.id)).map(|d| d.id).collect::<Vec<_>>(),
        "convert": default_convert(&chosen()),
    })
}

// ---------------------------------------------------------------------------- the stick's format

/// a drive's file system ("FAT32", "FAT16", "FAT" when the width isn't known, "exFAT", "HFS+",
/// "NTFS", "APFS", "ext4"…) and partition map ("MBR", "GPT", or "" when there's none or it isn't
/// known)
#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct Format {
    pub fs: String,
    pub map: String,
}

/// the format of the drive whose top folder is `path`; None for a folder inside a drive (a
/// folder used as a stick) or when the system won't say
pub fn format(path: &str) -> Option<Format> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use std::os::unix::fs::MetadataExt;
        let p = std::path::Path::new(path);
        let m = std::fs::metadata(p).ok()?;
        // the top of a drive is on another device than the folder it's mounted in
        if std::fs::metadata(p.parent()?).ok()?.dev() == m.dev() {
            return None;
        }
        let (major, minor) = majmin(m.dev());
        let mut f = std::fs::read_to_string(format!("/run/udev/data/b{major}:{minor}")).map(|t| from_udev(&t)).unwrap_or_default();
        if f.fs.is_empty() {
            f.fs = std::fs::read_to_string("/proc/self/mountinfo").ok().and_then(|t| from_mountinfo(&t, &format!("{major}:{minor}")))?;
        }
        (!f.fs.is_empty()).then_some(f)
    }
    #[cfg(target_os = "macos")]
    {
        let info = |what: &str| {
            std::process::Command::new("diskutil").args(["info", "-plist", what]).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        };
        let v = info(path)?;
        if plist_string(&v, "MountPoint")?.trim_end_matches('/') != path.trim_end_matches('/') {
            return None;
        }
        let fs = mac_fs(&plist_string(&v, "FilesystemType").unwrap_or_default(), &plist_string(&v, "FilesystemName").unwrap_or_default());
        let map = plist_string(&v, "ParentWholeDisk")
            .and_then(|d| info(&d))
            .and_then(|w| plist_string(&w, "Content"))
            .map(|c| match c.as_str() {
                "GUID_partition_scheme" => "GPT",
                "FDisk_partition_scheme" => "MBR",
                _ => "",
            })
            .unwrap_or("");
        (!fs.is_empty()).then(|| Format { fs, map: map.into() })
    }
    #[cfg(windows)]
    {
        windows_format(path)
    }
}

/// a Linux device number as (major, minor)
#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) fn majmin(dev: u64) -> (u64, u64) {
    (((dev >> 32) & 0xffff_f000) | ((dev >> 8) & 0xfff), ((dev >> 12) & 0xffff_ff00) | (dev & 0xff))
}

/// a file system's name as decks' manuals write it, from Linux's name for it (and the FAT width)
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn fs_name(kind: &str, version: &str) -> String {
    match kind {
        "vfat" | "msdos" | "fat" => match version {
            "FAT32" | "FAT16" | "FAT12" => version.into(),
            _ => "FAT".into(),
        },
        "exfat" => "exFAT".into(),
        "hfsplus" => "HFS+".into(),
        "ntfs" | "ntfs3" | "ntfs-3g" => "NTFS".into(),
        "apfs" => "APFS".into(),
        "fuseblk" => String::new(), // could be anything (udev knows better)
        k => k.into(),
    }
}

/// udev's record of a partition (/run/udev/data/b<major>:<minor>)
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn from_udev(text: &str) -> Format {
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix("E:")?.strip_prefix(k)?.strip_prefix('=')).unwrap_or("");
    Format {
        fs: fs_name(get("ID_FS_TYPE"), get("ID_FS_VERSION")),
        map: match get("ID_PART_ENTRY_SCHEME") {
            "dos" => "MBR",
            "gpt" => "GPT",
            _ => "",
        }
        .into(),
    }
}

/// the file system mounted from device `majmin` ("8:17"), from /proc/self/mountinfo
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn from_mountinfo(text: &str, majmin: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let mut w = l.split(' ');
        if w.nth(2)? != majmin {
            return None;
        }
        let mut after = l.split(" - ").nth(1)?.split(' ');
        Some(fs_name(after.next()?, "")).filter(|f| !f.is_empty())
    })
}

/// the string after `<key>KEY</key>` in diskutil's plist
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn plist_string(xml: &str, key: &str) -> Option<String> {
    let at = xml.find(&format!("<key>{key}</key>"))?;
    let rest = &xml[at..];
    let s = rest.find("<string>")? + "<string>".len();
    // the value belongs to this key only if no other key comes first
    if rest[..s].matches("<key>").count() > 1 {
        return None;
    }
    let e = rest[s..].find("</string>")?;
    Some(rest[s..s + e].to_string())
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn mac_fs(kind: &str, name: &str) -> String {
    match kind {
        "msdos" if name.contains("FAT32") => "FAT32".into(),
        "msdos" if name.contains("FAT16") => "FAT16".into(),
        "msdos" => "FAT".into(),
        "exfat" => "exFAT".into(),
        "hfs" => "HFS+".into(),
        "apfs" => "APFS".into(),
        "ntfs" => "NTFS".into(),
        k => k.into(),
    }
}

#[cfg(windows)]
fn windows_format(path: &str) -> Option<Format> {
    use std::os::windows::ffi::OsStrExt;
    let b = path.as_bytes();
    // only a drive's top folder: E:\
    if !(b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')) {
        return None;
    }
    let w = |s: &str| std::ffi::OsStr::new(s).encode_wide().chain([0]).collect::<Vec<u16>>();
    let root = w(&format!("{}:\\", &path[..1]));
    let mut fs = [0u16; 64];
    let ok = unsafe {
        GetVolumeInformationW(root.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), fs.as_mut_ptr(), fs.len() as u32)
    };
    if ok == 0 {
        return None;
    }
    let n = fs.iter().position(|c| *c == 0).unwrap_or(0);
    let fs = match String::from_utf16_lossy(&fs[..n]).as_str() {
        "FAT" => "FAT16".to_string(), // Windows calls FAT16 "FAT"
        f => f.to_string(),
    };
    // the partition map, asked of the volume (no access rights needed for this question)
    let mut map = "";
    let vol = w(&format!(r"\\.\{}:", &path[..1]));
    unsafe {
        let h = CreateFileW(vol.as_ptr(), 0, 3, std::ptr::null_mut(), 3, 0, std::ptr::null_mut());
        if h as isize != -1 {
            // PARTITION_INFORMATION_EX starts with its PartitionStyle: 0 MBR, 1 GPT, 2 raw
            let mut out = [0u8; 256];
            let mut got = 0u32;
            if DeviceIoControl(h, 0x0007_0048, std::ptr::null_mut(), 0, out.as_mut_ptr().cast(), out.len() as u32, &mut got, std::ptr::null_mut()) != 0 && got >= 4 {
                map = match u32::from_le_bytes(out[..4].try_into().unwrap()) {
                    0 => "MBR",
                    1 => "GPT",
                    _ => "",
                };
            }
            CloseHandle(h);
        }
    }
    Some(Format { fs, map: map.into() })
}

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn GetVolumeInformationW(
        root: *const u16,
        name: *mut u16,
        name_len: u32,
        serial: *mut u32,
        max_component: *mut u32,
        flags: *mut u32,
        fs_name: *mut u16,
        fs_name_len: u32,
    ) -> i32;
    fn CreateFileW(name: *const u16, access: u32, share: u32, security: *mut std::ffi::c_void, disposition: u32, flags: u32, template: *mut std::ffi::c_void) -> *mut std::ffi::c_void;
    fn DeviceIoControl(
        h: *mut std::ffi::c_void,
        code: u32,
        inb: *mut std::ffi::c_void,
        inlen: u32,
        outb: *mut std::ffi::c_void,
        outlen: u32,
        got: *mut u32,
        overlapped: *mut std::ffi::c_void,
    ) -> i32;
    fn CloseHandle(h: *mut std::ffi::c_void) -> i32;
}

// ---------------------------------------------------------------------------- will the decks read it

/// why `d` won't read a stick of format `f`: "fs" (its file system), "map" (its partition map),
/// or None when it reads it (or the format isn't known)
fn unreadable(d: &Deck, f: &Format) -> Option<&'static str> {
    let fs = f.fs.as_str();
    let fs_ok = fs.is_empty()
        || fs.starts_with("FAT")
        || matches!(fs, "HFS+")
        || (fs == "exFAT" && d.exfat)
        || (d.engine && matches!(fs, "NTFS" | "ext4"));
    if !fs_ok {
        Some("fs")
    } else if !d.engine && f.map == "GPT" {
        Some("map")
    } else {
        None
    }
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Warning {
    /// a deck of the user's won't read it (else it's a note: no decks chosen)
    pub bad: bool,
    pub text: String,
}

fn and_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [a] => a.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// a deck's name in a sentence: "your XDJ-1000", "your Denon DJ decks"
fn short(d: &Deck) -> String {
    let n = d.name.split(" (").next().unwrap_or(d.name);
    if d.engine { format!("{n} decks") } else { n.to_string() }
}

/// what's wrong with a stick of format `f` for `decks` (all of them when none are chosen)
pub fn check(f: &Format, decks: &[&Deck]) -> Option<Warning> {
    let mine = !decks.is_empty();
    let all: Vec<&Deck> = if mine { decks.to_vec() } else { DECKS.iter().collect() };
    let cant: Vec<(&Deck, &str)> = all.iter().filter_map(|d| unreadable(d, f).map(|why| (*d, why))).collect();
    if cant.is_empty() {
        return None;
    }
    let fs_bad = cant.iter().any(|(_, w)| *w == "fs");
    let pioneer_cant = cant.iter().any(|(d, _)| !d.engine);
    // GPT matters to the Pioneer decks, even when the file system is wrong too
    let what = if !fs_bad || (pioneer_cant && f.map == "GPT") { format!("{} with a GPT partition map", f.fs) } else { f.fs.clone() };
    let to = if pioneer_cant { "FAT32 with an MBR (Master Boot Record) partition map" } else { "exFAT or FAT32" };
    if mine {
        let names: Vec<String> = cant.iter().map(|(d, _)| short(d)).collect();
        let fine_decks: Vec<&&Deck> = decks.iter().filter(|d| unreadable(d, f).is_none()).collect();
        let fine: Vec<String> = fine_decks.iter().map(|d| short(d)).collect();
        let mut text = format!(
            "This stick is {what}, and your {} won't read it: format it {to} (formatting erases it).",
            and_list(&names)
        );
        if !fine.is_empty() {
            text += &format!(" Your {} {} it as it is.", and_list(&fine), if fine_decks.len() == 1 && !fine_decks[0].engine { "reads" } else { "read" });
        }
        return Some(Warning { bad: true, text });
    }
    // no decks chosen: say which kind of deck won't read it
    let pioneers = DECKS.iter().filter(|d| !d.engine).count();
    let p_cant = cant.iter().filter(|(d, _)| !d.engine).count();
    let e_cant = cant.len() - p_cant;
    let who = if cant.len() == DECKS.len() {
        "no DJ deck reads it"
    } else if e_cant == 0 && p_cant == pioneers {
        "Pioneer decks won't read it (Denon, Numark and RANE decks do)"
    } else if e_cant == 0 {
        "older Pioneer decks (the CDJ-2000NXS2, XDJ-1000 and earlier) won't read it; the CDJ-3000 and newer, and Denon, Numark and RANE decks, do"
    } else {
        "some decks won't read it"
    };
    Some(Warning {
        bad: false,
        text: format!("This stick is {what}: {who}. {} plays on every deck. Choose your decks in Settings → Sticks → My decks to know for sure.", if pioneer_cant { "FAT32 with an MBR partition map" } else { "FAT32" }),
    })
}

/// the user's decks that won't play FLAC left as it is (for "Leave them as they are")
pub fn no_flac(decks: &[&'static Deck]) -> Vec<&'static Deck> {
    decks.iter().filter(|d| !d.flac).copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(fs: &str, map: &str) -> Format {
        Format { fs: fs.into(), map: map.into() }
    }
    fn decks(ids: &[&str]) -> Vec<&'static Deck> {
        ids.iter().map(|i| by_id(i).unwrap()).collect()
    }

    #[test]
    fn reads_udev_and_mountinfo() {
        let u = "S:disk/by-uuid/1234\nE:ID_FS_VERSION=FAT32\nE:ID_FS_TYPE=vfat\nE:ID_PART_ENTRY_SCHEME=dos\n";
        assert_eq!(from_udev(u), f("FAT32", "MBR"));
        assert_eq!(from_udev("E:ID_FS_TYPE=exfat\nE:ID_FS_VERSION=1.0\nE:ID_PART_ENTRY_SCHEME=gpt\n"), f("exFAT", "GPT"));
        // a file system on the whole drive: no partition map
        assert_eq!(from_udev("E:ID_FS_TYPE=hfsplus\n"), f("HFS+", ""));
        let mi = "345 67 259:1 / /boot/efi rw,relatime shared:311 - vfat /dev/nvme1n1p1 rw,fmask=0022\n\
                  400 30 8:17 / /media/me/STICK rw,nosuid shared:1 - exfat /dev/sdb1 rw\n";
        assert_eq!(from_mountinfo(mi, "8:17").as_deref(), Some("exFAT"));
        assert_eq!(from_mountinfo(mi, "259:1").as_deref(), Some("FAT"));
        assert_eq!(from_mountinfo(mi, "8:1"), None);
    }

    #[test]
    fn reads_diskutil() {
        let v = "<dict><key>FilesystemName</key><string>MS-DOS FAT32</string><key>FilesystemType</key><string>msdos</string>\
                 <key>MountPoint</key><string>/Volumes/STICK</string><key>ParentWholeDisk</key><string>disk4</string></dict>";
        assert_eq!(plist_string(v, "MountPoint").as_deref(), Some("/Volumes/STICK"));
        assert_eq!(plist_string(v, "ParentWholeDisk").as_deref(), Some("disk4"));
        assert_eq!(plist_string(v, "Content"), None);
        // a key with no string of its own doesn't take the next key's
        assert_eq!(plist_string("<key>A</key><true/><key>B</key><string>b</string>", "A"), None);
        assert_eq!(mac_fs("msdos", "MS-DOS FAT32"), "FAT32");
        assert_eq!(mac_fs("hfs", "Mac OS Extended (Journaled)"), "HFS+");
    }

    #[test]
    fn warns_for_the_decks_that_cant_read_it() {
        let xdj = decks(&["xdj-1000"]);
        assert_eq!(check(&f("FAT32", "MBR"), &xdj), None);
        assert_eq!(check(&f("HFS+", "MBR"), &xdj), None);
        let w = check(&f("exFAT", "MBR"), &xdj).unwrap();
        assert!(w.bad);
        assert_eq!(w.text, "This stick is exFAT, and your XDJ-1000 won't read it: format it FAT32 with an MBR (Master Boot Record) partition map (formatting erases it).");
        let w = check(&f("FAT32", "GPT"), &decks(&["cdj-3000", "denon"])).unwrap();
        assert!(w.text.starts_with("This stick is FAT32 with a GPT partition map, and your CDJ-3000 won't read it"), "{}", w.text);
        assert!(w.text.ends_with("Your Denon DJ decks read it as it is."), "{}", w.text);
        // exFAT on GPT: both are named
        assert!(check(&f("exFAT", "GPT"), &xdj).unwrap().text.starts_with("This stick is exFAT with a GPT partition map, and your XDJ-1000"));
        // exFAT: the CDJ-3000 reads it, the CDJ-2000NXS2 doesn't
        let w = check(&f("exFAT", "MBR"), &decks(&["cdj-3000", "cdj-2000nxs2"])).unwrap();
        assert!(w.text.contains("your CDJ-2000NXS2 won't") && w.text.contains("Your CDJ-3000 reads"), "{}", w.text);
        // Engine DJ decks only: NTFS and GPT are fine, APFS isn't
        let e = decks(&["denon", "numark"]);
        assert_eq!(check(&f("NTFS", "GPT"), &e), None);
        assert!(check(&f("APFS", "GPT"), &e).unwrap().text.contains("format it exFAT or FAT32"));
        // an unknown format is never a warning
        assert_eq!(check(&f("", ""), &xdj), None);
    }

    #[test]
    fn notes_without_decks() {
        let w = check(&f("exFAT", "MBR"), &[]).unwrap();
        assert!(!w.bad);
        assert!(w.text.contains("older Pioneer decks"), "{}", w.text);
        assert!(check(&f("NTFS", "MBR"), &[]).unwrap().text.contains("Pioneer decks won't read it (Denon"));
        assert!(check(&f("APFS", "GPT"), &[]).unwrap().text.contains("no DJ deck reads it"));
        assert_eq!(check(&f("FAT32", "MBR"), &[]), None);
    }

    #[test]
    fn flac_only_stays_when_every_deck_plays_it() {
        assert_eq!(default_convert(&[]), "aiff");
        assert_eq!(default_convert(&decks(&["cdj-3000", "cdj-2000nxs2"])), "none");
        assert_eq!(default_convert(&decks(&["cdj-3000", "xdj-1000"])), "aiff");
        assert_eq!(no_flac(&decks(&["cdj-3000", "xdj-1000"])).iter().map(|d| d.id).collect::<Vec<_>>(), ["xdj-1000"]);
        assert!(check_setting(&serde_json::json!(["xdj-1000", "xdj-1000", "cdj-3000"])).unwrap() == ["xdj-1000", "cdj-3000"]);
        assert!(check_setting(&serde_json::json!(["cdj-9000"])).is_err());
    }
}
