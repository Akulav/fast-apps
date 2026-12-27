//! What Windows starts when the user signs in, and turning it off and on the way Windows' own Task Manager does: the
//! entry stays, and a note next to it says that it is off.

use std::path::{Path, PathBuf};

use fast_common::{registry, shell};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use windows::Win32::UI::Shell::*;
use windows::core::{GUID, HSTRING};

const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_32: &str = "Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Run";
const NOTES: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved";
/// Apps from the store, and those that are packed like them.
const PACKAGES: &str =
    "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel\\SystemAppData";
const REPOSITORY: &str =
    "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel\\Repository\\Packages";

/// Where it is noted if an entry is on.
#[derive(Clone, Debug, PartialEq)]
enum Note {
    Approved { everyone: bool, key: String, name: String },
    Package(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub title: String,
    pub command: String,
    /// The program, if it could be made out.
    pub program: PathBuf,
    pub on: bool,
    /// For all users of the PC: only an administrator changes it.
    pub everyone: bool,
    note: Note,
}

/// The program in a command, with or without quotation marks.
fn program(command: &str) -> PathBuf {
    let command = command.trim();
    if let Some(quoted) = command.strip_prefix('"') {
        return quoted.split('"').next().unwrap_or_default().into();
    }
    // without quotation marks the path may still have spaces in it
    let end = command.to_ascii_lowercase().find(".exe").map_or(command.len(), |at| at + 4);
    command[..end].into()
}

/// An even first number means on. Without a note it is on too.
fn is_on(note: Option<Vec<u8>>) -> bool {
    note.and_then(|n| n.first().copied()).is_none_or(|first| first.is_multiple_of(2))
}

fn approved(root: HKEY, place: &str, name: String, title: String, command: String) -> Entry {
    let key = format!("{NOTES}\\{place}");
    let everyone = root == HKEY_LOCAL_MACHINE;
    let on = is_on(registry::bytes_of(root, &key, &name));
    Entry { title, program: program(&command), command, on, everyone, note: Note::Approved { everyone, key, name } }
}

fn folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = text.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(text.0 as _));
        path
    }
}

/// The name a package shows, which is written down as a place in its resources.
fn package_name(family: &str) -> Option<String> {
    let (name, publisher) = family.rsplit_once('_')?;
    let full = registry::names_of(HKEY_CURRENT_USER, REPOSITORY, true)
        .into_iter()
        .find(|p| p.starts_with(name) && p[name.len()..].starts_with('_') && p.ends_with(publisher))?;
    let source = registry::read_text(&format!("{REPOSITORY}\\{full}"), "DisplayName")?;
    let source = match source {
        s if s.starts_with("ms-resource:") => format!("@{{{full}?{s}}}"),
        s if s.starts_with('@') => s,
        s => return Some(s),
    };
    let mut text = [0u16; 256];
    unsafe { SHLoadIndirectString(&HSTRING::from(source), &mut text, None) }.ok()?;
    Some(String::from_utf16_lossy(&text[..text.iter().position(|c| *c == 0)?])).filter(|t| !t.is_empty())
}

pub fn list() -> Vec<Entry> {
    let mut found = Vec::new();
    for (root, run, place) in
        [(HKEY_CURRENT_USER, RUN, "Run"), (HKEY_LOCAL_MACHINE, RUN, "Run"), (HKEY_LOCAL_MACHINE, RUN_32, "Run32")]
    {
        for name in registry::names_of(root, run, false) {
            let Some(command) = registry::text_of(root, run, &name).filter(|c| !c.trim().is_empty()) else { continue };
            found.push(approved(root, place, name.clone(), name, command));
        }
    }
    for (root, id) in [(HKEY_CURRENT_USER, FOLDERID_Startup), (HKEY_LOCAL_MACHINE, FOLDERID_CommonStartup)] {
        for file in folder(&id).and_then(|f| std::fs::read_dir(f).ok()).into_iter().flatten().flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            if !name.eq_ignore_ascii_case("desktop.ini") {
                let title = Path::new(&name).file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let command = format!("\"{}\"", file.path().display());
                found.push(approved(root, "StartupFolder", name, title, command));
            }
        }
    }
    for family in registry::names_of(HKEY_CURRENT_USER, PACKAGES, true) {
        for task in registry::names_of(HKEY_CURRENT_USER, &format!("{PACKAGES}\\{family}"), true) {
            let key = format!("{PACKAGES}\\{family}\\{task}");
            let Some(state) = registry::read_number(&key, "State") else { continue };
            let title = package_name(&family).unwrap_or_else(|| family.split('_').next().unwrap_or(&family).into());
            // 0 and 1: off, 2: on; 3 and 4 are decided by whoever manages the PC
            let on = matches!(state, 2 | 4);
            let command = format!("{family}, {task}");
            let note = Note::Package(key);
            found.push(Entry { title, command, program: PathBuf::new(), on, everyone: false, note });
        }
    }
    found.sort_by_key(|e| e.title.to_lowercase());
    found
}

/// The note that Windows writes: on, or off since a moment ago.
fn note(on: bool, now: u64) -> [u8; 12] {
    let mut data = [0; 12];
    data[0] = if on { 2 } else { 3 };
    if !on {
        data[4..].copy_from_slice(&now.to_le_bytes());
    }
    data
}

/// False if Windows doesn't allow it.
pub fn set(entry: &Entry, on: bool) -> bool {
    match &entry.note {
        Note::Approved { everyone, key, name } => {
            let root = if *everyone { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
            registry::set_bytes_of(root, key, name, &note(on, shell::now()))
        }
        Note::Package(key) => {
            let state = if on { 2 } else { 1 };
            registry::write_number(key, "State", state);
            registry::read_number(key, "State") == Some(state)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs() {
        assert_eq!(program("\"C:\\My Apps\\a.exe\" --tray"), Path::new("C:\\My Apps\\a.exe"));
        assert_eq!(program("C:\\My Apps\\a.EXE -x"), Path::new("C:\\My Apps\\a.EXE"));
        assert_eq!(program("rundll32 x"), Path::new("rundll32 x"));
    }

    #[test]
    fn notes() {
        assert!(is_on(None) && is_on(Some(note(true, 5).into())) && !is_on(Some(note(false, 5).into())));
        assert!(is_on(Some(vec![6, 0])) && is_on(Some(Vec::new())));
    }
}
