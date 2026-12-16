//! Folders made and renamed from dubplate's folder browser (Set → Browse…), so a folder for each
//! set doesn't need a trip to Explorer or Finder. Nothing is ever deleted or replaced: a name
//! that's taken is refused, and renaming leaves the library (and anything in or around it) alone.

use crate::paths::{self, dirname, join, normcase, SEP};
use std::io::ErrorKind;

/// A typed name -> the folder name to use, or why it can't be one. What Windows refuses is
/// refused everywhere: the folder may end up on a stick or be opened on a Windows PC.
pub fn check_name(typed: &str) -> Result<String, String> {
    let name = typed.trim().trim_end_matches(['.', ' ']); // Windows drops these itself
    if name.is_empty() {
        return Err("Type a name for the folder.".into());
    }
    if name.contains(['/', '\\']) {
        return Err("A folder name can't have / or \\ in it.".into());
    }
    if let Some(c) = name.chars().find(|c| "<>:\"|?*".contains(*c) || c.is_control()) {
        let c = if c.is_control() { "a control character".to_string() } else { format!("“{c}”") };
        return Err(format!("A folder name can't have {c} in it (Windows doesn't allow it)."));
    }
    if name.starts_with('.') {
        return Err("A name that starts with a dot makes a hidden folder. Try another.".into());
    }
    let first = name.split('.').next().unwrap_or("").trim();
    if crate::copy::RESERVED.iter().any(|r| r.eq_ignore_ascii_case(first)) {
        return Err(format!("Windows keeps “{first}” for itself. Try another name."));
    }
    if name.len() > 240 {
        return Err("That name is too long.".into());
    }
    Ok(name.to_string())
}

/// make the folder `name` in `parent` (which must be there already) -> its path
pub fn make(parent: &str, name: &str) -> Result<String, String> {
    let name = check_name(name)?;
    if parent.trim().is_empty() {
        return Err("Open a drive or folder first.".into());
    }
    let parent = paths::abspath(&paths::expanduser(parent));
    if !paths::isdir(&parent) {
        return Err(format!("“{parent}” isn't there any more."));
    }
    let p = join(&parent, &name);
    match std::fs::create_dir(paths::longp(&p)) {
        Ok(()) => Ok(p),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(format!(
            "There's already {} called “{name}” here.",
            if paths::isdir(&p) { "a folder" } else { "a file" }
        )),
        Err(e) => Err(format!("Couldn't make “{name}”: {e}")),
    }
}

/// `p` is `root` or something in it -> the rest of `p` after `root` ("" for `root` itself)
pub fn under<'a>(p: &'a str, root: &str) -> Option<&'a str> {
    let (np, nr) = (normcase(p), normcase(root));
    let rest = if np.len() == p.len() && nr.len() == root.len() {
        // normcase kept the lengths: a match there is a match at the same place in p
        np.strip_prefix(&nr).and_then(|_| p.get(root.len()..))
    } else {
        p.strip_prefix(root)
    }?;
    (rest.is_empty() || rest.starts_with(SEP) || root.ends_with(SEP)).then_some(rest)
}

/// Rename the folder `path` to `name`, where it is -> its new path. `keep`: folders that mustn't
/// be renamed, nor anything in them or around them (the library); `busy`: folders being copied
/// into right now. What dubplate remembers about what's in the folder follows it.
pub fn rename(path: &str, name: &str, keep: &[String], busy: &[String]) -> Result<String, String> {
    let name = check_name(name)?;
    let from = paths::abspath(&paths::expanduser(path));
    if path.trim().is_empty() || !paths::isdir(&from) {
        return Err(format!("“{from}” isn't there any more."));
    }
    let parent = dirname(&from);
    if parent.is_empty() || parent == from || normcase(&from) == normcase(&paths::home()) {
        return Err("dubplate doesn't rename the top of a drive or your home folder.".into());
    }
    let overlaps = |o: &String| under(o, &from).is_some() || under(&from, o).is_some();
    if let Some(k) = keep.iter().find(|k| overlaps(k)) {
        return Err(format!(
            "dubplate doesn't rename this folder: it holds or is part of your library ({k}), and \
             dubplate never changes your library."
        ));
    }
    if busy.iter().any(overlaps) {
        return Err("dubplate is copying into this folder right now. Rename it once that's done.".into());
    }
    let to = join(parent, &name);
    if to == from {
        return Ok(to);
    }
    let failed = |e: std::io::Error| {
        if e.kind() == ErrorKind::AlreadyExists {
            format!("There's already something called “{name}” next to it.")
        } else {
            format!("Couldn't rename it: {e}")
        }
    };
    if to.to_lowercase() == from.to_lowercase() {
        // only the case changes: Windows and Mac see `to` as there already, so by way of a
        // passing name
        let via = format!("{from}.dubplate-renaming");
        paths::rename_noreplace(&from, &via).map_err(failed)?;
        if let Err(e) = paths::rename_noreplace(&via, &to) {
            let _ = paths::rename_noreplace(&via, &from);
            return Err(failed(e));
        }
    } else {
        paths::rename_noreplace(&from, &to).map_err(failed)?;
    }
    crate::copy::Ledger::moved(&from, &to);
    Ok(to)
}

/// playlist files right in `dir`: after a rename they still name songs at the old place
pub fn playlists_in(dir: &str) -> usize {
    std::fs::read_dir(paths::longp(dir)).map_or(0, |rd| {
        rd.flatten()
            .filter(|e| e.path().is_file())
            .filter(|e| {
                let n = e.file_name().to_string_lossy().to_lowercase();
                [".nml", ".m3u8", ".m3u", ".pls", ".xml"].iter().any(|x| n.ends_with(x))
            })
            .count()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::copy::Ledger;

    #[test]
    fn folder_names() {
        assert_eq!(check_name("  Fri 4 Dec. ").unwrap(), "Fri 4 Dec");
        assert_eq!(check_name("Psy / Peak").unwrap_err(), "A folder name can't have / or \\ in it.");
        for bad in ["", " .. ", "a\\b", "Set: peak", "what?", "a\u{7}b", ".hidden", "CON", "nul.set", "x".repeat(241).as_str()] {
            assert!(check_name(bad).is_err(), "{bad:?} should be refused");
        }
        assert!(check_name("Console").is_ok() && check_name("Set #3 (techno)").is_ok());
    }

    #[test]
    fn under_a_folder() {
        let (r, s) = (join("/x", "Sets"), SEP.to_string());
        assert_eq!(under(&r, &r), Some(""));
        assert_eq!(under(&join(&r, "Fri"), &r), Some(format!("{s}Fri").as_str()));
        assert_eq!(under(&join("/x", "Sets 2"), &r), None); // a name that only starts the same
        assert_eq!(under("/x", &r), None);
    }

    #[test]
    fn make_and_rename_folders() {
        let _g = paths::TEST_ENV.lock().unwrap_or_else(|e| e.into_inner());
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("LOCALAPPDATA", tmp.path().join("appdata")); // the memory of copies
        let t = tmp.path().to_string_lossy().into_owned();
        let sets = join(&t, "Sets");
        std::fs::create_dir(&sets).unwrap();

        let fri = make(&sets, "Fri").unwrap();
        assert!(paths::isdir(&fri) && fri == join(&sets, "Fri"));
        assert!(make(&sets, "Fri").unwrap_err().contains("already a folder"));
        assert!(make(&join(&t, "nowhere"), "Fri").is_err());

        // a copy was remembered in Fri: after the rename it's remembered in the new name
        let music = join(&t, "Music");
        std::fs::create_dir(&music).unwrap();
        let src = join(&music, "a.mp3");
        std::fs::write(&src, b"song").unwrap();
        std::fs::write(join(&fri, "a.mp3"), b"song").unwrap();
        Ledger::record(&fri, &[(src.clone(), join(&fri, "a.mp3"))]);
        let to = rename(&fri, "Fri 4 Dec", std::slice::from_ref(&music), &[]).unwrap();
        assert_eq!(to, join(&sets, "Fri 4 Dec"));
        assert!(!paths::exists(&fri) && paths::isfile(&join(&to, "a.mp3")));
        assert_eq!(Ledger::copied(&to, std::slice::from_ref(&src)).get(&src), Some(&join(&to, "a.mp3")));

        // only the case changes
        let to2 = rename(&to, "FRI 4 DEC", &[], &[]).unwrap();
        assert!(paths::isdir(&to2) && to2.ends_with("FRI 4 DEC"));
        // where case doesn't count (Windows) the records keep the old case, which finds the same file
        let copied = Ledger::copied(&to2, std::slice::from_ref(&src)).get(&src).map(|p| paths::normcase(p));
        assert_eq!(copied, Some(paths::normcase(&join(&to2, "a.mp3"))));

        // refused: a name that's taken, the library and anything around it, a folder being
        // copied into
        std::fs::create_dir(join(&sets, "Sat")).unwrap();
        assert!(rename(&to2, "Sat", &[], &[]).unwrap_err().contains("already"));
        std::fs::create_dir(join(&music, "Techno")).unwrap();
        assert!(rename(&join(&music, "Techno"), "Tech", std::slice::from_ref(&music), &[]).is_err());
        assert!(rename(&music, "Songs", std::slice::from_ref(&music), &[]).is_err());
        assert!(rename(&sets, "Old sets", &[], &[join(&to2, "Artist")]).unwrap_err().contains("copying"));
        assert!(paths::isdir(&to2) && paths::isdir(&music));
        assert_eq!(playlists_in(&to2), 0);
    }
}
