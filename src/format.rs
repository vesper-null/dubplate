//! Formatting a USB stick as FAT32 on an MBR partition map: the format every deck reads (old
//! Pioneer ones too) and every computer. Only a drive on USB, only when nothing this computer
//! needs is on it (its system, the music folders, dubplate itself), and only once the user typed
//! "confirm". Linux asks udisks2, the system's disk service (no password for a removable drive);
//! a Mac asks diskutil; on Windows, whose own tools stop FAT32 at 32 GB, dubplate writes the
//! FAT32 itself, from a copy of dubplate started as administrator.

use serde::Serialize;

/// what the user types to say yes
pub const CONFIRM: &str = "confirm";

/// an MBR partition map counts 512-byte sectors in 32 bits: 2 TiB
const MAX_BYTES: u64 = (u32::MAX as u64) * 512;
/// FAT32 needs at least 65,525 clusters
const MIN_BYTES: u64 = 64 << 20;

const NOT_A_DRIVE: &str = "Only a whole drive can be formatted, and this is a folder, not a plugged-in stick.";

/// the stick, as shown before asking
#[derive(Serialize, Debug)]
pub struct Drive {
    /// the whole drive: "sdb" (Linux), "disk4" (Mac), "3" (Windows' disk number)
    pub dev: String,
    /// the stick's name, and the maker's name for the drive
    pub name: String,
    pub model: String,
    pub size: u64,
    /// the space used on it, and what's at its top (folders first, with a "/"; 8 at most)
    pub used: u64,
    pub top: Vec<String>,
    pub more: usize,
    /// the name suggested for it afterwards
    pub label: String,
    /// what tells it from another stick of the same make and size (its volumes' serial numbers)
    pub id: String,
}

/// the whole drive a stick is on, as the system describes it
#[derive(Debug, Default, Clone)]
struct Disk {
    dev: String,
    model: String,
    size: u64,
    usb: bool,
    /// where its file systems are open on this computer (drive letters on Windows)
    mounts: Vec<String>,
    /// why this computer needs it, when it does
    system: Option<String>,
    /// its volumes' serial numbers (ids), in order: a stick swapped for one of the same make,
    /// size and name still differs here
    id: String,
    /// (Linux) its parts with a file system open, unmounted first
    #[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
    mounted: Vec<String>,
}

/// the stick whose top folder is `path`, if dubplate may format it; `keep` = folders that must
/// not be on it, with what they are ("your music folder")
pub fn inspect(path: &str, keep: &[(&str, String)]) -> Result<Drive, String> {
    let d = disk(path)?;
    allowed(&d, keep)?;
    let (used, top, more) = contents(&d.mounts);
    let name = crate::sticks::label(path);
    Ok(Drive { label: suggest(&name), name, dev: d.dev, model: d.model, size: d.size, used, top, more, id: d.id })
}

/// the stick shown, as inspect described it
pub struct Shown<'a> {
    pub dev: &'a str,
    pub size: u64,
    pub id: &'a str,
}

const SWAPPED: &str = "This isn't the stick that was shown (another one plugged in?). Look again.";

/// format the stick at `path` as FAT32 (MBR), named `label`, when it's still the stick inspect
/// described (one swapped in meanwhile, even of the same make, size and name, isn't touched).
/// Gives the stick's top folder afterwards (a new name opens it at a new place)
pub fn format(path: &str, shown: &Shown, label: &str, keep: &[(&str, String)]) -> Result<String, String> {
    let label = clean_label(label)?;
    let d = disk(path)?;
    if d.dev != shown.dev || d.size != shown.size || d.id != shown.id {
        return Err(SWAPPED.into());
    }
    allowed(&d, keep)?;
    run(path, &d, &label)
}

fn allowed(d: &Disk, keep: &[(&str, String)]) -> Result<(), String> {
    if !d.usb {
        return Err("dubplate only formats drives plugged in by USB, and this one isn't. Format it by hand (see the ?).".into());
    }
    if let Some(why) = &d.system {
        return Err(format!("dubplate won't format this drive: {why}"));
    }
    if d.size > MAX_BYTES {
        return Err("This drive is over 2 TB, more than an MBR partition map can hold.".into());
    }
    if d.size < MIN_BYTES {
        return Err("This drive is too small for FAT32.".into());
    }
    for (what, p) in keep {
        if !p.is_empty() && on_drive(d, p) {
            return Err(format!("dubplate won't format this drive: {what} is on it ({p})."));
        }
    }
    Ok(())
}

/// the space used on the drive's open file systems, and the names at their tops
fn contents(mounts: &[String]) -> (u64, Vec<String>, usize) {
    let mut used = 0;
    let mut names = Vec::new();
    for m in mounts {
        let (free, total) = crate::server::disk_space(m);
        if free != u64::MAX && total >= free {
            used += total - free;
        }
        let mut v: Vec<(bool, String)> = std::fs::read_dir(m)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                let hidden = n.starts_with('.') || n.starts_with('$') || n.eq_ignore_ascii_case("System Volume Information");
                let dir = e.path().is_dir();
                (!hidden).then(|| (!dir, if dir { format!("{n}/") } else { n }))
            })
            .collect();
        v.sort();
        names.extend(v.into_iter().map(|(_, n)| n));
    }
    let more = names.len().saturating_sub(8);
    names.truncate(8);
    (used, names, more)
}

/// a FAT32 name: up to 11 of A-Z, 0-9, space, - and _ (upper case: decks and Windows show it so)
pub fn clean_label(s: &str) -> Result<String, String> {
    let l = s.trim().to_uppercase();
    if l.is_empty() {
        Err("Give the stick a name.".into())
    } else if l.chars().count() > 11 {
        Err("A FAT32 stick's name is at most 11 letters long.".into())
    } else if !l.chars().all(|c| c.is_ascii_alphanumeric() || " -_".contains(c)) {
        Err("Use only letters A to Z, digits, spaces, - and _ in the name.".into())
    } else {
        Ok(l)
    }
}

/// the stick's name as a FAT32 name, or DJSTICK
fn suggest(name: &str) -> String {
    let s: String = name.to_uppercase().chars().filter(|c| c.is_ascii_alphanumeric() || " -_".contains(*c)).take(11).collect();
    match s.trim() {
        "" => "DJSTICK".into(),
        t => t.into(),
    }
}

// ---------------------------------------------------------------------------- Linux

#[cfg(all(unix, not(target_os = "macos")))]
fn disk(path: &str) -> Result<Disk, String> {
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;
    let p = Path::new(path);
    let m = std::fs::metadata(p).map_err(|e| format!("Can't read {path}: {e}"))?;
    // the top of a drive is on another device than the folder it's mounted in
    if p.parent().and_then(|q| std::fs::metadata(q).ok()).is_none_or(|q| q.dev() == m.dev()) {
        return Err(NOT_A_DRIVE.into());
    }
    let (major, minor) = crate::decks::majmin(m.dev());
    let sys = std::fs::canonicalize(format!("/sys/dev/block/{major}:{minor}")).map_err(|_| NOT_A_DRIVE.to_string())?;
    let whole = if sys.join("partition").exists() { sys.parent().ok_or(NOT_A_DRIVE)?.to_path_buf() } else { sys };
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).map(|s| s.trim().to_string()).unwrap_or_default();
    let dev = whole.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
    let mut d = Disk {
        size: read(whole.join("size")).parse::<u64>().unwrap_or(0) * 512,
        model: [read(whole.join("device/vendor")), read(whole.join("device/model"))].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" "),
        // /sys/devices/…/usb2/2-1/…/block/sdb
        usb: whole.to_string_lossy().contains("/usb") || test_loop(&dev),
        dev,
        ..Default::default()
    };
    // the drive and its partitions: (kernel name, major:minor, its folder in /sys)
    let mut parts = vec![(d.dev.clone(), read(whole.join("dev")), whole.clone())];
    for e in std::fs::read_dir(&whole).into_iter().flatten().flatten() {
        if e.path().join("partition").exists() {
            parts.push((e.file_name().to_string_lossy().into_owned(), read(e.path().join("dev")), e.path()));
        }
    }
    // the file systems' ids (serial numbers), by part
    let mut ids: Vec<String> = std::fs::read_dir("/dev/disk/by-uuid")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let to = std::fs::canonicalize(e.path()).ok()?;
            let k = to.file_name()?.to_str()?;
            parts.iter().any(|(p, _, _)| p == k).then(|| format!("{k}={}", e.file_name().to_string_lossy()))
        })
        .collect();
    ids.sort();
    d.id = ids.join(";");
    if parts.iter().any(|(_, _, s)| std::fs::read_dir(s.join("holders")).is_ok_and(|mut r| r.next().is_some())) {
        d.system = Some("it's part of an encrypted or combined (LVM, RAID) drive.".into());
    }
    let swaps = std::fs::read_to_string("/proc/swaps").unwrap_or_default();
    if swaps.lines().skip(1).filter_map(|l| l.split_whitespace().next()).any(|s| parts.iter().any(|(k, _, _)| s == format!("/dev/{k}"))) {
        d.system = Some("this computer uses part of it as swap.".into());
    }
    for l in std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default().lines() {
        let w: Vec<&str> = l.split(' ').collect();
        let (Some(mm), Some(mp)) = (w.get(2), w.get(4)) else { continue };
        let Some((k, _, _)) = parts.iter().find(|(_, x, _)| x == mm) else { continue };
        let mp = unescape_mount(mp);
        if mp.starts_with("/media/") || mp.starts_with("/run/media/") {
            if !d.mounts.contains(&mp) {
                d.mounts.push(mp);
            }
            if !d.mounted.contains(k) {
                d.mounted.push(k.clone());
            }
        } else {
            d.system = Some(format!("this computer uses part of it at {mp}."));
        }
    }
    Ok(d)
}

/// (tests only) a loop device stands in for a USB stick
#[cfg(all(unix, not(target_os = "macos")))]
fn test_loop(dev: &str) -> bool {
    cfg!(debug_assertions) && dev.starts_with("loop") && std::env::var_os("DUBPLATE_TEST_FORMAT_LOOP").is_some()
}

/// a mount point as /proc/self/mountinfo writes it (\040 for a space)
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(unix)]
fn on_drive(d: &Disk, p: &str) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Ok(m) = std::fs::metadata(p) else { return false };
    d.mounts.iter().any(|x| std::fs::metadata(x).is_ok_and(|x| x.dev() == m.dev()))
}

/// udisks2's object for a kernel device name ("sdb" → …/block_devices/sdb)
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn udisks_object(k: &str) -> String {
    let mut s = String::from("/org/freedesktop/UDisks2/block_devices/");
    for b in k.bytes() {
        if b.is_ascii_alphanumeric() {
            s.push(b as char);
        } else {
            s.push_str(&format!("_{b:02x}"));
        }
    }
    s
}

/// the string in quotes in busctl's answer: o "/org/…/sdb1" → /org/…/sdb1
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn quoted(s: &str) -> Option<String> {
    let a = s.find('"')?;
    let b = s.rfind('"')?;
    (b > a).then(|| s[a + 1..b].replace("\\\"", "\"").replace("\\\\", "\\"))
}

/// call udisks2 through busctl (systemd's, on every mainstream Linux; no D-Bus library needed)
#[cfg(all(unix, not(target_os = "macos")))]
fn udisks(obj: &str, iface: &str, method: &str, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new("busctl")
        .args(["--system", "--timeout=600", "--", "call", "org.freedesktop.UDisks2", obj, &format!("org.freedesktop.UDisks2.{iface}"), method])
        .args(args)
        .output()
        .map_err(|_| "Formatting needs udisks2 and busctl (part of systemd). Use the Disks app instead (see the ?).".to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(format!("the system's disk service said: {}", String::from_utf8_lossy(&out.stderr).trim().trim_start_matches("Call failed: ")))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn run(_path: &str, d: &Disk, label: &str) -> Result<String, String> {
    for k in &d.mounted {
        udisks(&udisks_object(k), "Filesystem", "Unmount", &["a{sv}", "0"]).map_err(|e| format!("Couldn't close the stick (is a file on it open?): {e}"))?;
    }
    let whole = udisks_object(&d.dev);
    udisks(&whole, "Block", "Format", &["sa{sv}", "dos", "0"]).map_err(|e| format!("Couldn't write a new MBR partition map: {e}"))?;
    // mkfs-args -F 32: mkfs.vfat would make a stick under 512 MB FAT16 (udisks before 2.10
    // ignores it, and such a stick stays FAT16)
    let made = udisks(&whole, "PartitionTable", "CreatePartitionAndFormat", &["ttssa{sv}sa{sv}", "1048576", "0", "0x0c", "", "0", "vfat", "2", "label", "s", label, "mkfs-args", "as", "2", "-F", "32"])
        .map_err(|e| format!("The stick has a new MBR map, but making its FAT32 part failed: {e}"))?;
    let part = quoted(&made).ok_or("The stick was formatted, but the system didn't say where. Unplug it and plug it back in.")?;
    let opened = udisks(&part, "Filesystem", "Mount", &["a{sv}", "0"]).map_err(|e| format!("The stick was formatted, but couldn't be opened again: {e}. Unplug it and plug it back in."))?;
    quoted(&opened).ok_or_else(|| "The stick was formatted. Unplug it and plug it back in.".into())
}

// ---------------------------------------------------------------------------- Mac

#[cfg(target_os = "macos")]
fn diskutil(args: &[&str]) -> Result<String, String> {
    let o = std::process::Command::new("diskutil").args(args).output().map_err(|e| format!("Couldn't run diskutil: {e}"))?;
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    if o.status.success() {
        Ok(out)
    } else {
        let err = String::from_utf8_lossy(&o.stderr);
        Err(format!("diskutil said: {}", if err.trim().is_empty() { out.trim() } else { err.trim() }))
    }
}

#[cfg(target_os = "macos")]
fn disk(path: &str) -> Result<Disk, String> {
    use crate::decks::plist_string;
    let v = diskutil(&["info", "-plist", path]).map_err(|_| NOT_A_DRIVE.to_string())?;
    if plist_string(&v, "MountPoint").is_none_or(|m| m.trim_end_matches('/') != path.trim_end_matches('/')) {
        return Err(NOT_A_DRIVE.into());
    }
    let whole = plist_string(&v, "ParentWholeDisk").ok_or(NOT_A_DRIVE)?;
    let w = diskutil(&["info", "-plist", &whole])?;
    let mut d = Disk {
        usb: plist_string(&w, "BusProtocol").as_deref() == Some("USB") && plist_bool(&w, "Internal") == Some(false),
        size: plist_int(&w, "TotalSize").or_else(|| plist_int(&w, "Size")).unwrap_or(0),
        model: plist_string(&w, "MediaName").unwrap_or_default().trim().to_string(),
        dev: whole.clone(),
        ..Default::default()
    };
    let list = diskutil(&["list", "-plist", &whole])?;
    let mut ids = plist_all(&list, "VolumeUUID");
    ids.extend(plist_all(&list, "DiskUUID"));
    ids.sort();
    d.id = ids.join(";");
    for m in plist_all(&list, "MountPoint") {
        if m.starts_with("/Volumes/") {
            if !d.mounts.contains(&m) {
                d.mounts.push(m);
            }
        } else if !m.is_empty() {
            d.system = Some(format!("this Mac uses part of it at {m}."));
        }
    }
    // the drive this Mac started from (an APFS container's physical stores)
    let root = diskutil(&["info", "-plist", "/"]).unwrap_or_default();
    let mut boot = plist_all(&root, "APFSPhysicalStore");
    boot.extend(plist_string(&root, "ParentWholeDisk"));
    if boot.iter().any(|b| whole_disk(b) == whole) {
        d.system = Some("this Mac starts from it.".into());
    }
    Ok(d)
}

#[cfg(target_os = "macos")]
fn run(_path: &str, d: &Disk, label: &str) -> Result<String, String> {
    diskutil(&["eraseDisk", "FAT32", label, "MBRFormat", &format!("/dev/{}", d.dev)])?;
    let v = diskutil(&["info", "-plist", &format!("{}s1", d.dev)]).unwrap_or_default();
    crate::decks::plist_string(&v, "MountPoint").filter(|m| !m.is_empty()).ok_or_else(|| "The stick was formatted. Unplug it and plug it back in.".into())
}

/// "disk0s2" → "disk0"
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn whole_disk(dev: &str) -> String {
    let d = dev.trim_start_matches("/dev/");
    let n = d.strip_prefix("disk").map(|r| r.chars().take_while(char::is_ascii_digit).count()).unwrap_or(0);
    d[..(4 + n).min(d.len())].to_string()
}

/// what follows `<key>KEY</key>` in diskutil's plist, every time
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn plist_after<'a>(xml: &'a str, key: &str) -> Vec<&'a str> {
    let k = format!("<key>{key}</key>");
    xml.match_indices(&k).map(|(i, _)| xml[i + k.len()..].trim_start()).collect()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn plist_all(xml: &str, key: &str) -> Vec<String> {
    plist_after(xml, key)
        .into_iter()
        .filter_map(|r| {
            let r = r.strip_prefix("<string>")?;
            Some(r[..r.find("</string>")?].replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&"))
        })
        .collect()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn plist_bool(xml: &str, key: &str) -> Option<bool> {
    let r = *plist_after(xml, key).first()?;
    if r.starts_with("<true/>") {
        Some(true)
    } else if r.starts_with("<false/>") {
        Some(false)
    } else {
        None
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn plist_int(xml: &str, key: &str) -> Option<u64> {
    let r = plist_after(xml, key).first()?.strip_prefix("<integer>")?;
    r[..r.find("</integer>")?].trim().parse().ok()
}

// ---------------------------------------------------------------------------- Windows

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::fs::File;
    use std::os::windows::{ffi::OsStrExt, fs::OpenOptionsExt, io::AsRawHandle};

    pub const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
    pub const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;
    pub const IOCTL_DISK_UPDATE_PROPERTIES: u32 = 0x0007_0140;
    const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    const IOCTL_DISK_GET_DRIVE_GEOMETRY_EX: u32 = 0x0007_00A0;

    #[repr(C)]
    struct ShellExecuteInfo {
        size: u32,
        mask: u32,
        hwnd: *mut c_void,
        verb: *const u16,
        file: *const u16,
        params: *const u16,
        dir: *const u16,
        show: i32,
        inst: *mut c_void,
        id_list: *mut c_void,
        class: *const u16,
        hkey_class: *mut c_void,
        hot_key: u32,
        icon: *mut c_void,
        process: *mut c_void,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn DeviceIoControl(h: *mut c_void, code: u32, inb: *mut c_void, inlen: u32, outb: *mut c_void, outlen: u32, got: *mut u32, ov: *mut c_void) -> i32;
        fn WaitForSingleObject(h: *mut c_void, ms: u32) -> u32;
        fn GetExitCodeProcess(h: *mut c_void, code: *mut u32) -> i32;
        fn CloseHandle(h: *mut c_void) -> i32;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteExW(info: *mut ShellExecuteInfo) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetVolumeInformationW(root: *const u16, name: *mut u16, name_len: u32, serial: *mut u32, max_len: *mut u32, flags: *mut u32, fs: *mut u16, fs_len: u32) -> i32;
    }

    /// a volume's serial number ("E:\\")
    pub fn volume_serial(root: &str) -> Option<u32> {
        let w: Vec<u16> = std::ffi::OsStr::new(root).encode_wide().chain([0]).collect();
        let mut serial = 0u32;
        let ok = unsafe { GetVolumeInformationW(w.as_ptr(), std::ptr::null_mut(), 0, &mut serial, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0) };
        (ok != 0).then_some(serial)
    }

    /// a drive or volume: to ask questions (rw false: no rights needed) or to write
    pub fn open(path: &str, rw: bool) -> std::io::Result<File> {
        let mut o = std::fs::OpenOptions::new();
        if rw {
            // FILE_FLAG_WRITE_THROUGH: nothing waits in a cache when we're done
            o.read(true).write(true).custom_flags(0x8000_0000);
        } else {
            o.access_mode(0);
        }
        o.share_mode(3).open(path)
    }

    pub fn ioctl(f: &File, code: u32, input: &[u8], out: &mut [u8]) -> std::io::Result<usize> {
        let mut got = 0u32;
        let ok = unsafe {
            DeviceIoControl(f.as_raw_handle() as *mut c_void, code, input.as_ptr() as *mut c_void, input.len() as u32, out.as_mut_ptr().cast(), out.len() as u32, &mut got, std::ptr::null_mut())
        };
        if ok == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(got as usize)
        }
    }

    /// the number of the disk a drive letter's volume is on
    pub fn disk_number(letter: char) -> Option<u32> {
        let f = open(&format!(r"\\.\{letter}:"), false).ok()?;
        let mut out = [0u8; 12];
        ioctl(&f, IOCTL_STORAGE_GET_DEVICE_NUMBER, &[], &mut out).ok()?;
        // STORAGE_DEVICE_NUMBER: device type, device number, partition number
        Some(u32::from_le_bytes(out[4..8].try_into().unwrap()))
    }

    pub struct Info {
        pub usb: bool,
        pub size: u64,
        pub sector: u32,
        pub model: String,
    }

    pub fn disk_info(n: u32) -> Option<Info> {
        let f = open(&format!(r"\\.\PhysicalDrive{n}"), false).ok()?;
        // DISK_GEOMETRY_EX: …, BytesPerSector at 20, DiskSize at 24
        let mut g = [0u8; 256];
        ioctl(&f, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[], &mut g).ok()?;
        let sector = u32::from_le_bytes(g[20..24].try_into().unwrap());
        let size = u64::from_le_bytes(g[24..32].try_into().unwrap());
        // STORAGE_DEVICE_DESCRIPTOR (StorageDeviceProperty, PropertyStandardQuery): vendor and
        // product offsets at 12 and 16, the bus at 28 (7 = USB)
        let mut p = [0u8; 1024];
        let got = ioctl(&f, IOCTL_STORAGE_QUERY_PROPERTY, &[0u8; 12], &mut p).unwrap_or(0).min(p.len());
        let at = |o: usize| if got >= o + 4 { u32::from_le_bytes(p[o..o + 4].try_into().unwrap()) as usize } else { 0 };
        let text = |o: usize| {
            let s = at(o);
            if s == 0 || s >= got {
                String::new()
            } else {
                String::from_utf8_lossy(p[s..got].split(|b| *b == 0).next().unwrap_or(&[])).trim().to_string()
            }
        };
        let model = [text(12), text(16)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
        Some(Info { usb: at(28) == 7, size, sector, model })
    }

    /// the drive letters of the volumes on disk `n`
    pub fn letters_on(n: u32) -> Vec<char> {
        let bits = crate::server::logical_drives();
        ('C'..='Z').filter(|c| bits & (1 << (*c as u32 - 'A' as u32)) != 0 && disk_number(*c) == Some(n)).collect()
    }

    /// run `exe params` as administrator (Windows asks the user) and wait for it: its exit code
    pub fn elevate(exe: &std::path::Path, params: &str) -> Result<u32, String> {
        let w = |s: &std::ffi::OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
        let (verb, file, par) = (w("runas".as_ref()), w(exe.as_os_str()), w(params.as_ref()));
        let mut i = ShellExecuteInfo {
            size: std::mem::size_of::<ShellExecuteInfo>() as u32,
            // SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI
            mask: 0x40 | 0x100 | 0x400,
            hwnd: std::ptr::null_mut(),
            verb: verb.as_ptr(),
            file: file.as_ptr(),
            params: par.as_ptr(),
            dir: std::ptr::null(),
            show: 0, // SW_HIDE: no console window
            inst: std::ptr::null_mut(),
            id_list: std::ptr::null_mut(),
            class: std::ptr::null(),
            hkey_class: std::ptr::null_mut(),
            hot_key: 0,
            icon: std::ptr::null_mut(),
            process: std::ptr::null_mut(),
        };
        if unsafe { ShellExecuteExW(&mut i) } == 0 {
            let e = std::io::Error::last_os_error();
            return Err(if e.raw_os_error() == Some(1223) {
                "Not formatted: Windows asked for permission and it was turned down.".into()
            } else {
                format!("Couldn't start formatting as administrator: {e}")
            });
        }
        if i.process.is_null() {
            return Err("Couldn't start formatting as administrator.".into());
        }
        let mut code = 1u32;
        unsafe {
            WaitForSingleObject(i.process, 30 * 60 * 1000);
            GetExitCodeProcess(i.process, &mut code);
            CloseHandle(i.process);
        }
        Ok(code)
    }
}

#[cfg(windows)]
fn disk(path: &str) -> Result<Disk, String> {
    let b = path.as_bytes();
    if !(b.len() == 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')) {
        return Err(NOT_A_DRIVE.into());
    }
    let n = win::disk_number((b[0] as char).to_ascii_uppercase()).ok_or("Windows won't say which drive this is.")?;
    disk_number(n)
}

#[cfg(windows)]
fn disk_number(n: u32) -> Result<Disk, String> {
    let i = win::disk_info(n).ok_or("Windows won't describe this drive.")?;
    let mut d = Disk { dev: n.to_string(), model: i.model, size: i.size, usb: i.usb, mounts: win::letters_on(n).iter().map(|c| format!("{c}:\\")).collect(), ..Default::default() };
    d.id = d.mounts.iter().filter_map(|m| win::volume_serial(m).map(|s| format!("{}{s:08X}", &m[..2]))).collect::<Vec<_>>().join(";");
    let sys = std::env::var("SystemDrive").ok().and_then(|s| s.chars().next()).unwrap_or('C');
    if win::disk_number(sys.to_ascii_uppercase()) == Some(n) {
        d.system = Some("Windows runs from it.".into());
    } else if i.sector != 512 {
        d.system = Some("its sectors aren't 512 bytes, which dubplate's FAT32 writer needs. Use Rufus (see the ?).".into());
    }
    Ok(d)
}

#[cfg(windows)]
fn on_drive(d: &Disk, p: &str) -> bool {
    let b = p.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && win::disk_number((b[0] as char).to_ascii_uppercase()).is_some_and(|n| n.to_string() == d.dev)
}

#[cfg(windows)]
fn run(path: &str, d: &Disk, label: &str) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Can't find dubplate itself: {e}"))?;
    let result = std::env::temp_dir().join(format!("dubplate-format-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&result);
    let params = format!("format-stick --disk {} --size {} --id \"{}\" --label \"{label}\" --result \"{}\"", d.dev, d.size, d.id, result.display());
    let code = win::elevate(&exe, &params)?;
    let said = std::fs::read_to_string(&result).unwrap_or_default();
    let _ = std::fs::remove_file(&result);
    if code != 0 {
        return Err(match said.trim() {
            "" => format!("Formatting stopped (code {code})."),
            s => s.to_string(),
        });
    }
    // Windows opens the new stick again, under a drive letter
    let n: u32 = d.dev.parse().unwrap_or(u32::MAX);
    for _ in 0..40 {
        if let Some(c) = win::letters_on(n).first() {
            let p = format!("{c}:\\");
            if std::path::Path::new(&p).exists() {
                return Ok(p);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    Ok(path.to_string())
}

/// `dubplate format-stick`: the copy of dubplate started as administrator on Windows. Checks the
/// disk again, writes FAT32 (MBR) on it, and leaves "" (done) or why not in `result`
pub fn elevated(dev: &str, size: u64, id: &str, label: &str, result: &str) -> i32 {
    let r = elevated_run(dev, size, id, label);
    let _ = std::fs::write(result, r.as_ref().err().map(String::as_str).unwrap_or(""));
    if r.is_ok() {
        0
    } else {
        1
    }
}

#[cfg(windows)]
fn elevated_run(dev: &str, size: u64, id: &str, label: &str) -> Result<(), String> {
    let label = clean_label(label)?;
    let n: u32 = dev.parse().map_err(|_| "No such drive.".to_string())?;
    let d = disk_number(n)?;
    if d.size != size || d.id != id {
        return Err(SWAPPED.into());
    }
    allowed(&d, &[])?;
    let plan = fat32_plan(d.size / 512)?;
    // lock each volume on it and take it off line, held until the writing is done
    let mut held = Vec::new();
    for c in win::letters_on(n) {
        let v = win::open(&format!(r"\\.\{c}:"), true).map_err(|e| format!("Couldn't open {c}: ({e})."))?;
        let mut locked = false;
        for _ in 0..20 {
            if win::ioctl(&v, win::FSCTL_LOCK_VOLUME, &[], &mut []).is_ok() {
                locked = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        if !locked {
            return Err(format!("Something on this computer is using {c}: (an open folder or file?). Close it and try again."));
        }
        win::ioctl(&v, win::FSCTL_DISMOUNT_VOLUME, &[], &mut []).map_err(|e| format!("Couldn't close {c}: ({e})."))?;
        held.push(v);
    }
    let mut f = win::open(&format!(r"\\.\PhysicalDrive{n}"), true).map_err(|e| format!("Couldn't open the stick for writing: {e}"))?;
    let (serial, sig) = ids();
    write_fat32(&mut f, d.size / 512, &plan, &label, serial, sig)
        .and_then(|_| f.sync_all())
        .map_err(|e| format!("Writing to the stick failed: {e}. It may be unreadable now: format it again."))?;
    // Windows reads the new partition map and opens the stick again
    let _ = win::ioctl(&f, win::IOCTL_DISK_UPDATE_PROPERTIES, &[], &mut []);
    drop(f);
    drop(held);
    Ok(())
}

#[cfg(not(windows))]
fn elevated_run(_dev: &str, _size: u64, _id: &str, _label: &str) -> Result<(), String> {
    Err("format-stick is only for Windows.".into())
}

// ---------------------------------------------------------------------------- the FAT32 writer

/// where everything goes on a disk made FAT32 on an MBR partition map (in 512-byte sectors)
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Fat32 {
    /// the partition: its first sector and its length
    pub start: u64,
    pub sectors: u32,
    pub per_cluster: u32,
    /// sectors before the first FAT (grown so the data starts on a 1 MiB boundary)
    pub reserved: u32,
    /// sectors in each of the two FATs
    pub fat: u32,
    pub clusters: u32,
}

/// the layout for a disk of `disk_sectors` sectors: one partition from 1 MiB to the end, with
/// Microsoft's cluster sizes (4 KB up to 8 GB … 32 KB over 32 GB, which old decks read)
#[cfg_attr(not(windows), allow(dead_code))]
pub fn fat32_plan(disk_sectors: u64) -> Result<Fat32, String> {
    const START: u64 = 2048;
    if disk_sectors > u32::MAX as u64 {
        return Err("This drive is over 2 TB, more than an MBR partition map can hold.".into());
    }
    let sectors = disk_sectors.saturating_sub(START);
    if sectors * 512 < MIN_BYTES - (1 << 20) {
        return Err("This drive is too small for FAT32.".into());
    }
    let mut per_cluster: u64 = match sectors {
        0..=532_480 => 1,
        532_481..=16_777_216 => 8,
        16_777_217..=33_554_432 => 16,
        33_554_433..=67_108_864 => 32,
        _ => 64,
    };
    loop {
        // enough FAT for every cluster (the formula of fat32format, Ridgecrop's)
        let fat = 4 * (sectors - 32 + 2 * per_cluster) / (per_cluster * 512 + 8) + 1;
        let reserved = 32 + (2048 - (32 + 2 * fat) % 2048) % 2048;
        let clusters = (sectors - reserved - 2 * fat) / per_cluster;
        if (65_525..0x0FFF_FFF5).contains(&clusters) && fat * 128 >= clusters + 2 {
            return Ok(Fat32 { start: START, sectors: sectors as u32, per_cluster: per_cluster as u32, reserved: reserved as u32, fat: fat as u32, clusters: clusters as u32 });
        }
        if per_cluster == 1 {
            return Err("This drive is too small for FAT32.".into());
        }
        per_cluster /= 2;
    }
}

/// a volume serial number and an MBR disk signature, from the clock
#[cfg_attr(not(windows), allow(dead_code))]
fn ids() -> (u32, u32) {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let a = (t.as_secs() as u32) ^ t.subsec_nanos().rotate_left(16);
    (a, a.rotate_left(7) ^ 0x5DEC_E5B1)
}

#[cfg_attr(not(windows), allow(dead_code))]
/// (cylinder, head, sector) bytes for a sector, as an MBR entry writes them (FE FF FF past 8 GB)
fn chs(lba: u64) -> [u8; 3] {
    let c = lba / (255 * 63);
    if c > 1023 {
        return [0xFE, 0xFF, 0xFF];
    }
    let h = (lba / 63) % 255;
    let s = lba % 63 + 1;
    [h as u8, (s as u8) | (((c >> 8) as u8) << 6), c as u8]
}

/// write FAT32 on an MBR partition map onto `w`, a whole disk of `disk_sectors` sectors; whole
/// sectors only, at sector boundaries (Windows writes a disk no other way). The old partition
/// map is cleared (its GPT copy at the end too); the data area is left as it was (a quick format)
#[cfg_attr(not(windows), allow(dead_code))]
pub fn write_fat32<W: std::io::Write + std::io::Seek>(w: &mut W, disk_sectors: u64, p: &Fat32, label: &str, serial: u32, signature: u32) -> std::io::Result<()> {
    use std::io::SeekFrom;
    const MIB: u64 = 1 << 20;
    let at = |s: u64| SeekFrom::Start(s * 512);
    let zero = vec![0u8; MIB as usize];
    let mut name = [b' '; 11];
    for (i, b) in label.bytes().take(11).enumerate() {
        name[i] = b;
    }
    // clear the end (where GPT keeps its copy) and the first MiB (the old map, the old boot sector)
    w.seek(SeekFrom::Start(disk_sectors * 512 - MIB))?;
    w.write_all(&zero)?;
    w.seek(SeekFrom::Start(0))?;
    w.write_all(&zero)?;

    // the reserved area: boot sector, FSInfo, and their copies at 6 and 7
    let mut r = vec![0u8; p.reserved as usize * 512];
    fn put16(b: &mut [u8], o: usize, v: u16) {
        b[o..o + 2].copy_from_slice(&v.to_le_bytes())
    }
    fn put32(b: &mut [u8], o: usize, v: u32) {
        b[o..o + 4].copy_from_slice(&v.to_le_bytes())
    }
    let bs = &mut r[..512];
    bs[..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
    bs[3..11].copy_from_slice(b"MSWIN4.1");
    put16(bs, 11, 512);
    bs[13] = p.per_cluster as u8;
    put16(bs, 14, p.reserved as u16);
    bs[16] = 2; // FATs
    bs[21] = 0xF8; // a fixed disk
    put16(bs, 24, 63); // sectors a track, heads (for old readers only)
    put16(bs, 26, 255);
    put32(bs, 28, p.start as u32);
    put32(bs, 32, p.sectors);
    put32(bs, 36, p.fat);
    put32(bs, 44, 2); // the root folder's cluster
    put16(bs, 48, 1); // FSInfo
    put16(bs, 50, 6); // the boot sector's copy
    bs[64] = 0x80;
    bs[66] = 0x29;
    put32(bs, 67, serial);
    bs[71..82].copy_from_slice(&name);
    bs[82..90].copy_from_slice(b"FAT32   ");
    bs[90..94].copy_from_slice(&[0xFA, 0xF4, 0xEB, 0xFD]); // not bootable: halt
    bs[510] = 0x55;
    bs[511] = 0xAA;
    let fi = &mut r[512..1024];
    put32(fi, 0, 0x4161_5252);
    put32(fi, 484, 0x6141_7272);
    put32(fi, 488, p.clusters - 1); // free clusters (the root folder has one)
    put32(fi, 492, 3); // the next free one
    put32(fi, 508, 0xAA55_0000);
    r.copy_within(..1024, 6 * 512);
    w.seek(at(p.start))?;
    w.write_all(&r)?;

    // the two FATs: the media byte, end of chain, and the root folder's one cluster
    let mut first = vec![0u8; 512];
    first[..12].copy_from_slice(&[0xF8, 0xFF, 0xFF, 0x0F, 0xFF, 0xFF, 0xFF, 0x0F, 0xFF, 0xFF, 0xFF, 0x0F]);
    for k in 0..2u64 {
        w.seek(at(p.start + p.reserved as u64 + k * p.fat as u64))?;
        w.write_all(&first)?;
        let mut left = (p.fat as u64 - 1) * 512;
        while left > 0 {
            let n = left.min(MIB);
            w.write_all(&zero[..n as usize])?;
            left -= n;
        }
    }

    // the root folder: one cluster, holding the stick's name
    let mut root = vec![0u8; p.per_cluster as usize * 512];
    root[..11].copy_from_slice(&name);
    root[11] = 0x08; // a volume name
    let now = chrono::Local::now().naive_local();
    use chrono::{Datelike, Timelike};
    let time = ((now.hour() << 11) | (now.minute() << 5) | (now.second() / 2)) as u16;
    let date = ((((now.year() - 1980).clamp(0, 127) as u32) << 9) | (now.month() << 5) | now.day()) as u16;
    put16(&mut root, 22, time);
    put16(&mut root, 24, date);
    w.seek(at(p.start + p.reserved as u64 + 2 * p.fat as u64))?;
    w.write_all(&root)?;

    // the MBR, last: one FAT32 (LBA) partition, not bootable
    let mut mbr = vec![0u8; 512];
    put32(&mut mbr, 440, signature);
    let e = &mut mbr[446..462];
    e[1..4].copy_from_slice(&chs(p.start));
    e[4] = 0x0C;
    e[5..8].copy_from_slice(&chs(p.start + p.sectors as u64 - 1));
    put32(e, 8, p.start as u32);
    put32(e, 12, p.sectors);
    mbr[510] = 0x55;
    mbr[511] = 0xAA;
    w.seek(SeekFrom::Start(0))?;
    w.write_all(&mbr)?;
    w.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Seek, SeekFrom};

    #[test]
    fn labels() {
        assert_eq!(clean_label(" my stick ").unwrap(), "MY STICK");
        assert_eq!(clean_label("DJ-SET_2026").unwrap(), "DJ-SET_2026");
        assert!(clean_label("").is_err());
        assert!(clean_label("TWELVE CHARS").is_err());
        assert!(clean_label("CAFÉ").is_err());
        assert!(clean_label("A/B").is_err());
        assert_eq!(suggest("SanDisk Ultra 64"), "SANDISK ULT");
        assert_eq!(suggest("café"), "CAF");
        assert_eq!(suggest("…"), "DJSTICK");
    }

    #[test]
    fn helpers() {
        assert_eq!(unescape_mount(r"/run/media/me/MY\040STICK"), "/run/media/me/MY STICK");
        assert_eq!(unescape_mount(r"/media/a\134b"), r"/media/a\b");
        assert_eq!(unescape_mount(r"/media/x\04"), r"/media/x\04");
        assert_eq!(udisks_object("sdb1"), "/org/freedesktop/UDisks2/block_devices/sdb1");
        assert_eq!(udisks_object("a-b"), "/org/freedesktop/UDisks2/block_devices/a_2db");
        assert_eq!(quoted(r#"o "/org/freedesktop/UDisks2/block_devices/sdb1""#).unwrap(), "/org/freedesktop/UDisks2/block_devices/sdb1");
        assert_eq!(quoted(r#"s "/run/media/me/MY STICK""#).unwrap(), "/run/media/me/MY STICK");
        assert_eq!(quoted("o"), None);
        assert_eq!(whole_disk("disk4s1"), "disk4");
        assert_eq!(whole_disk("/dev/disk10"), "disk10");
        let x = "<dict><key>Internal</key>\n<false/><key>TotalSize</key><integer>64023257088</integer><key>BusProtocol</key><string>USB</string>\
                 <key>MountPoint</key><string>/Volumes/A &amp; B</string><key>MountPoint</key><string></string></dict>";
        assert_eq!(plist_bool(x, "Internal"), Some(false));
        assert_eq!(plist_int(x, "TotalSize"), Some(64_023_257_088));
        assert_eq!(plist_all(x, "MountPoint"), vec!["/Volumes/A & B".to_string(), String::new()]);
        assert_eq!(plist_bool(x, "Removable"), None);
        assert_eq!(chs(2048), [0x20, 0x21, 0x00]);
        assert_eq!(chs(100_000_000), [0xFE, 0xFF, 0xFF]);
    }

    #[test]
    fn checks() {
        let ok = Disk { dev: "sdb".into(), size: 32 << 30, usb: true, ..Default::default() };
        assert!(allowed(&ok, &[]).is_ok());
        assert!(allowed(&Disk { usb: false, ..ok.clone() }, &[]).unwrap_err().contains("USB"));
        assert!(allowed(&Disk { system: Some("Windows runs from it.".into()), ..ok.clone() }, &[]).unwrap_err().contains("Windows runs from it"));
        assert!(allowed(&Disk { size: 3 << 40, ..ok.clone() }, &[]).unwrap_err().contains("2 TB"));
        assert!(allowed(&Disk { size: 16 << 20, ..ok.clone() }, &[]).unwrap_err().contains("too small"));
        // a folder that must stay, on the drive
        let dir = tempfile::tempdir().unwrap();
        let here = Disk { mounts: vec![dir.path().to_string_lossy().into_owned()], ..ok.clone() };
        let music = dir.path().join("Music");
        std::fs::create_dir(&music).unwrap();
        // (Windows asks which disk a folder's drive letter is on instead, so not with a made-up disk)
        #[cfg(unix)]
        {
            let e = allowed(&here, &[("your music folder", music.to_string_lossy().into_owned())]).unwrap_err();
            assert!(e.contains("your music folder is on it"), "{e}");
        }
        assert!(allowed(&here, &[("your music folder", "/no/such/folder".into())]).is_ok());
        // what's on it: folders first, hidden ones left out
        std::fs::create_dir(dir.path().join("PIONEER")).unwrap();
        std::fs::create_dir(dir.path().join(".Trashes")).unwrap();
        std::fs::write(dir.path().join("a.mp3"), b"x").unwrap();
        let (_, top, more) = contents(&here.mounts);
        assert_eq!(top, vec!["Music/", "PIONEER/", "a.mp3"]);
        assert_eq!(more, 0);
    }

    #[test]
    fn plans() {
        for (gib, spc) in [(1u64, 8u32), (8, 8), (16, 16), (32, 32), (64, 64), (256, 64), (2047, 64)] {
            let p = fat32_plan(gib << 21).unwrap();
            assert_eq!(p.per_cluster, spc, "{gib} GiB");
            assert!(p.clusters >= 65_525 && p.clusters < 0x0FFF_FFF5);
            assert!(p.fat as u64 * 128 >= p.clusters as u64 + 2, "the FAT covers every cluster");
            assert_eq!((p.start + p.reserved as u64 + 2 * p.fat as u64) % 2048, 0, "data on a 1 MiB boundary");
            assert!(p.start + p.reserved as u64 + 2 * p.fat as u64 + p.clusters as u64 * spc as u64 <= gib << 21);
        }
        assert_eq!(fat32_plan(200 << 11).unwrap().per_cluster, 1);
        assert!(fat32_plan(32 << 11).is_err());
        assert!(fat32_plan(u32::MAX as u64 + 1).is_err());
    }

    #[test]
    fn writes_fat32() {
        let sectors = 100u64 << 11; // 100 MiB
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("disk.img");
        let mut f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
        f.set_len(sectors * 512).unwrap();
        // old contents: a GPT header and its copy at the end
        f.seek(SeekFrom::Start(512)).unwrap();
        std::io::Write::write_all(&mut f, b"EFI PART").unwrap();
        f.seek(SeekFrom::Start(sectors * 512 - 512)).unwrap();
        std::io::Write::write_all(&mut f, b"EFI PART").unwrap();

        // every write whole sectors at sector boundaries
        struct Sectors<'a>(&'a mut std::fs::File, u64);
        impl std::io::Write for Sectors<'_> {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                assert!(self.1.is_multiple_of(512) && b.len().is_multiple_of(512), "a write of {} at {}", b.len(), self.1);
                let n = self.0.write(b)?;
                self.1 += n as u64;
                Ok(n)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.0.flush()
            }
        }
        impl Seek for Sectors<'_> {
            fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
                self.1 = self.0.seek(to)?;
                Ok(self.1)
            }
        }
        let p = fat32_plan(sectors).unwrap();
        write_fat32(&mut Sectors(&mut f, 0), sectors, &p, "DJ STICK", 0x1234_5678, 0xCAFE_F00D).unwrap();

        let mut img = Vec::new();
        f.seek(SeekFrom::Start(0)).unwrap();
        f.read_to_end(&mut img).unwrap();
        let u32at = |o: usize| u32::from_le_bytes(img[o..o + 4].try_into().unwrap());
        assert_eq!(&img[510..512], &[0x55, 0xAA]);
        assert_eq!(img[446 + 4], 0x0C);
        assert_eq!(u32at(446 + 8), 2048);
        assert_eq!(u32at(446 + 12) as u64, sectors - 2048);
        assert_eq!(u32at(440), 0xCAFE_F00D);
        assert!(!img[512..1024].starts_with(b"EFI PART") && !img[img.len() - 512..].starts_with(b"EFI PART"), "the old GPT is gone");
        let v = 2048 * 512;
        assert_eq!(&img[v + 82..v + 90], b"FAT32   ");
        assert_eq!(&img[v + 71..v + 82], b"DJ STICK   ");
        assert_eq!(img[v..v + 512], img[v + 6 * 512..v + 7 * 512], "the boot sector's copy");
        assert_eq!(u32at(v + 512), 0x4161_5252);
        let fat = v + p.reserved as usize * 512;
        assert_eq!(u32at(fat), 0x0FFF_FFF8);
        assert_eq!(u32at(fat + 8), 0x0FFF_FFFF);
        assert_eq!(u32at(fat + p.fat as usize * 512 + 8), 0x0FFF_FFFF, "the second FAT");
        let root = fat + 2 * p.fat as usize * 512;
        assert_eq!(&img[root..root + 11], b"DJ STICK   ");
        assert_eq!(img[root + 11], 0x08);

        // and Linux's own checker agrees, when it's here
        if let Some(fsck) = ["/usr/sbin/fsck.fat", "/sbin/fsck.fat"].into_iter().find(|p| std::path::Path::new(p).exists()) {
            let part = dir.path().join("part.img");
            std::fs::write(&part, &img[v..]).unwrap();
            if let Ok(o) = std::process::Command::new(fsck).arg("-n").arg(&part).output() {
                let said = String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
                assert!(o.status.success(), "fsck.fat: {said}");
                assert!(!said.to_lowercase().contains("dirty") && !said.contains("differ"), "fsck.fat: {said}");
            }
        }
    }

    /// (by hand) write FAT32 onto a disk image: DUBPLATE_FAT32_IMAGE=/path/disk.img, made first
    /// with truncate -s 2G
    #[test]
    #[ignore]
    fn fat32_image() {
        let path = std::env::var("DUBPLATE_FAT32_IMAGE").expect("DUBPLATE_FAT32_IMAGE");
        let mut f = std::fs::OpenOptions::new().read(true).write(true).open(path).unwrap();
        let sectors = f.metadata().unwrap().len() / 512;
        let p = fat32_plan(sectors).unwrap();
        println!("{p:?}");
        let (serial, sig) = ids();
        write_fat32(&mut f, sectors, &p, &std::env::var("DUBPLATE_FAT32_LABEL").unwrap_or("DJSTICK".into()), serial, sig).unwrap();
    }
}
