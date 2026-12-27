//! What Windows starts when the user signs in, and turning it off and on the way Windows' own Task Manager does: the
//! entry stays, and a note next to it says that it is off.

use std::path::{Path, PathBuf};

use fast_common::{registry, shell};
use windows::Win32::Storage::EnhancedStorage::PKEY_Link_TargetParsingPath;
use windows::Win32::Storage::FileSystem::SearchPathW;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use windows::Win32::UI::Shell::*;
use windows::core::{GUID, HSTRING, PWSTR, w};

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
    /// The program, or the folder of an app from the store. Empty if it could not be made out.
    pub program: PathBuf,
    /// The shortcut or file in the startup folder, for those that are there.
    pub file: Option<PathBuf>,
    /// What Windows has its icon under. Empty if there is none.
    pub icon: String,
    /// Where Windows has it from, in words.
    pub place: &'static str,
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
    if let Some(at) = command.to_ascii_lowercase().find(".exe") {
        return command[..at + 4].into();
    }
    command.split_whitespace().next().unwrap_or_default().into()
}

/// The whole path of a program that is only named, such as `rundll32`: where Windows would find it.
fn whole(program: PathBuf) -> PathBuf {
    if program.is_absolute() || program.as_os_str().is_empty() {
        return program;
    }
    let mut path = [0u16; 1024];
    let length = unsafe { SearchPathW(None, &HSTRING::from(program.as_path()), w!(".exe"), Some(&mut path), None) };
    match path.get(..length as usize) {
        Some(found) if !found.is_empty() => String::from_utf16_lossy(found).into(),
        _ => program,
    }
}

/// What a shortcut opens. Needs COM.
fn target(file: &Path) -> Option<PathBuf> {
    unsafe {
        let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(file), None).ok()?;
        let text = item.GetString(&PKEY_Link_TargetParsingPath).ok()?;
        let path = text.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(text.0 as _));
        path.filter(|p| p.is_absolute())
    }
}

/// An even first number means on. Without a note it is on too.
fn is_on(note: Option<Vec<u8>>) -> bool {
    note.and_then(|n| n.first().copied()).is_none_or(|first| first.is_multiple_of(2))
}

fn approved(root: HKEY, place: &str, name: String, title: String, command: String) -> Entry {
    let key = format!("{NOTES}\\{place}");
    let everyone = root == HKEY_LOCAL_MACHINE;
    let on = is_on(registry::bytes_of(root, &key, &name));
    let place = match place {
        "StartupFolder" => "Startup folder",
        "Run32" => "Registry, 32-bit programs",
        _ => "Registry",
    };
    let (program, note) = (whole(program(&command)), Note::Approved { everyone, key, name });
    let icon = program.to_string_lossy().into_owned();
    Entry { title, program, file: None, icon, place, command, on, everyone, note }
}

fn folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = text.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(text.0 as _));
        path
    }
}

/// The folder that everything in it starts from.
pub fn startup_folder() -> Option<PathBuf> {
    folder(&FOLDERID_Startup)
}

/// The whole name of a package, with its version. One of its parts may only hold a language or pictures.
fn full_name(family: &str) -> Option<String> {
    let (name, publisher) = family.rsplit_once('_')?;
    let fits = |p: &String| p.strip_prefix(name).is_some_and(|rest| rest.starts_with('_')) && p.ends_with(publisher);
    let mut all: Vec<_> = registry::names_of(HKEY_CURRENT_USER, REPOSITORY, true).into_iter().filter(fits).collect();
    all.sort_by_key(|p| p.contains("_split."));
    all.into_iter().next()
}

/// The name a package shows, which is written down as a place in its resources.
fn package_name(full: &str) -> Option<String> {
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

/// The apps from the store as the Start menu has them: what Windows calls each, and its name.
fn store_apps() -> Vec<(String, String)> {
    let mut found = Vec::new();
    let take = |text: PWSTR| unsafe {
        let copy = String::from_utf16_lossy(text.as_wide());
        CoTaskMemFree(Some(text.0 as _));
        copy
    };
    let mut read = || unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let (mut some, mut count) = ([const { None }; 32], 0);
            items.Next(&mut some, Some(&mut count))?;
            for item in some.into_iter().flatten() {
                let Ok(id) = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).map(take) else { continue };
                if id.contains('!')
                    && let Ok(name) = item.GetDisplayName(SIGDN_NORMALDISPLAY).map(take)
                {
                    found.push((id, name));
                }
            }
            if count == 0 {
                return windows::core::Result::Ok(());
            }
        }
    };
    let _ = read();
    found
}

/// Needs COM.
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
                let mut entry = approved(root, "StartupFolder", name, title, command);
                // what it opens says more than the shortcut
                if let Some(target) = target(&file.path()) {
                    entry.command = target.display().to_string();
                    entry.program = target;
                }
                entry.icon = file.path().to_string_lossy().into_owned();
                entry.file = Some(file.path());
                found.push(entry);
            }
        }
    }
    let apps = std::cell::LazyCell::new(store_apps);
    for family in registry::names_of(HKEY_CURRENT_USER, PACKAGES, true) {
        let full = std::cell::LazyCell::new(|| full_name(&family));
        for task in registry::names_of(HKEY_CURRENT_USER, &format!("{PACKAGES}\\{family}"), true) {
            let key = format!("{PACKAGES}\\{family}\\{task}");
            let Some(state) = registry::read_number(&key, "State") else { continue };
            let app = apps.iter().find(|a| a.0.strip_prefix(&*family).is_some_and(|rest| rest.starts_with('!')));
            let title = app.map(|a| a.1.clone()).or_else(|| full.as_deref().and_then(package_name));
            let icon = app.map_or(String::new(), |a| format!("shell:AppsFolder\\{}", a.0));
            let title = title.unwrap_or_else(|| family.split('_').next().unwrap_or(&family).into());
            let root = |full: &String| registry::read_text(&format!("{REPOSITORY}\\{full}"), "PackageRootFolder");
            let program = full.as_ref().and_then(root).map(PathBuf::from).unwrap_or_default();
            // 0 and 1: off, 2: on; 3 and 4 are decided by whoever manages the PC
            let on = matches!(state, 2 | 4);
            let command = if program.as_os_str().is_empty() {
                format!("{family}, {task}")
            } else {
                program.display().to_string()
            };
            let (place, note) = ("App from the store", Note::Package(key));
            found.push(Entry { title, command, program, file: None, icon, place, on, everyone: false, note });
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
        assert_eq!(program("rundll32 x"), Path::new("rundll32"));
        assert!(program("  ").as_os_str().is_empty() && whole("".into()).as_os_str().is_empty());
        assert!(whole("rundll32".into()).is_absolute() && whole("rundll32.exe".into()).exists());
        assert_eq!(whole("no such program".into()), Path::new("no such program"));
    }

    #[test]
    fn notes() {
        assert!(is_on(None) && is_on(Some(note(true, 5).into())) && !is_on(Some(note(false, 5).into())));
        assert!(is_on(Some(vec![6, 0])) && is_on(Some(Vec::new())));
    }
}
