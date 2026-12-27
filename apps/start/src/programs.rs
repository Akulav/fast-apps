//! The apps on this PC, how often they are used, and what was opened with them. All of it is Windows' own list and is
//! only read.

use std::collections::HashMap;
use std::sync::Arc;

use fast_common::{query, registry, shell};
use windows::Win32::Foundation::{HWND, PROPERTYKEY};
use windows::Win32::Storage::EnhancedStorage::PKEY_Link_TargetParsingPath;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::IObjectArray;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow, SW_SHOWNORMAL};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, Result, w};

const ASSIST: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\UserAssist";
/// Programs, and shortcuts to them.
const COUNTS: [&str; 2] = ["{CEBFF5CD-ACE2-4F4F-9178-9926F41749EA}", "{F4E57C4B-2036-45F0-A9AB-443BCFE33D9F}"];
const DAY: u64 = 86_400 * 10_000_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    pub name: String,
    /// What Windows calls it: an app's name for the taskbar, or a path.
    pub id: String,
    /// The same with the folder of all apps in front: opens it, and has its icon.
    pub place: Arc<str>,
    /// Its name for searching, and that of its file.
    pub folded: String,
    pub file: String,
    pub used: Used,
    /// Help, a web page or an uninstaller: found when asked for, but not an app.
    pub minor: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Used {
    pub times: u32,
    /// 100 ns since 1601, or 0.
    pub last: u64,
}

impl Used {
    /// Larger for what is used often, and lately.
    pub fn weight(&self, now: u64) -> f32 {
        if self.last == 0 && self.times == 0 {
            return 0.0;
        }
        let days = now.saturating_sub(self.last) as f32 / DAY as f32;
        let often = (1.0 + self.times.min(1000) as f32).log2() + 1.0;
        // half after two weeks; what was never timed counts as long ago
        often * 0.5f32.powf(days.min(365.0) / 14.0)
    }
}

/// Windows hides these names a little: every letter is 13 further.
fn rot13(text: &str) -> String {
    let turn = |c: char, a: u8| ((c as u8 - a + 13) % 26 + a) as char;
    text.chars()
        .map(|c| match c {
            'a'..='z' => turn(c, b'a'),
            'A'..='Z' => turn(c, b'A'),
            _ => c,
        })
        .collect()
}

fn read_use(data: &[u8]) -> Option<Used> {
    let number = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let last = u64::from_le_bytes(data.get(60..68)?.try_into().ok()?);
    // how often it was started, and how often it came to the front
    Some(Used { times: number(4)?.max(number(8)?), last })
}

fn uses() -> HashMap<String, Used> {
    let mut found: HashMap<String, Used> = HashMap::new();
    for kind in COUNTS {
        let key = format!("{ASSIST}\\{kind}\\Count");
        for name in registry::names(&key) {
            let Some(used) = registry::read_bytes(&key, &name).and_then(|d| read_use(&d)) else { continue };
            let entry = found.entry(rot13(&name).to_lowercase()).or_default();
            *entry = Used { times: entry.times.max(used.times), last: entry.last.max(used.last) };
        }
    }
    found
}

/// Takes a text that Windows made and frees it.
unsafe fn take(text: PWSTR) -> String {
    unsafe {
        let copy = String::from_utf16_lossy(text.as_wide());
        CoTaskMemFree(Some(text.0 as _));
        copy
    }
}

fn is_minor(name: &str, id: &str) -> bool {
    let (name, id) = (name.to_lowercase(), id.to_lowercase());
    let end = [".chm", ".htm", ".html", ".url", ".txt", ".rtf", ".pdf", ".md"].iter().any(|e| id.ends_with(e));
    let words = ["uninstall", "readme", "release notes", "documentation", "website"];
    end || id.starts_with("http") || words.iter().any(|w| name.contains(w)) || id.contains("\\unins0")
}

/// "code" for `…\Code.exe`.
fn file_of(id: &str) -> String {
    let name = id.rsplit(['\\', '/']).next().unwrap_or(id);
    match name.rsplit_once('.') {
        Some((stem, end)) if id.contains('\\') && end.len() <= 4 => query::fold(stem),
        _ => String::new(),
    }
}

/// All apps by name. Takes some tens of milliseconds; needs COM.
pub fn list() -> Vec<Program> {
    let used = uses();
    let mut found = Vec::new();
    let mut read = || unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        loop {
            let mut some = [const { None }; 32];
            let mut count = 0;
            items.Next(&mut some, Some(&mut count))?;
            for item in some.into_iter().flatten() {
                let Ok(name) = item.GetDisplayName(SIGDN_NORMALDISPLAY) else { continue };
                let name = take(name);
                let Ok(id) = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING) else { continue };
                let id = take(id);
                found.push(Program {
                    place: format!("shell:AppsFolder\\{id}").into(),
                    folded: query::fold(&name),
                    file: file_of(&id),
                    used: used.get(&id.to_lowercase()).copied().unwrap_or_default(),
                    minor: is_minor(&name, &id),
                    name,
                    id,
                });
            }
            if count == 0 {
                return Ok::<_, windows::core::Error>(());
            }
        }
    };
    let _ = read();
    found.sort_by(|a, b| a.folded.cmp(&b.folded).then_with(|| a.id.cmp(&b.id)));
    found
}

/// Opens an app, a file or a page. Needs COM, and may show Windows' own message if it can't.
pub fn open(place: &str, arguments: &str, administrator: bool) {
    let (file, arguments) = (HSTRING::from(place), HSTRING::from(arguments));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC, // our thread may end right after
        lpVerb: if administrator { w!("runas") } else { PCWSTR::null() },
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let _ = ShellExecuteExW(&mut info);
    }
}

/// The program behind an app, where there is one.
pub fn target(place: &str) -> Option<String> {
    unsafe {
        let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(place), None).ok()?;
        let key: *const PROPERTYKEY = &PKEY_Link_TargetParsingPath;
        Some(take(item.GetString(key).ok()?)).filter(|p| p.contains('\\'))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub name: String,
    pub path: String,
}

/// What was opened with an app lately, as its button in the taskbar shows it.
pub fn documents(id: &str, most: u32) -> Vec<Document> {
    let read = || unsafe {
        let lists: IApplicationDocumentLists = CoCreateInstance(&ApplicationDocumentLists, None, CLSCTX_INPROC_SERVER)?;
        lists.SetAppID(&HSTRING::from(id))?;
        let array: IObjectArray = lists.GetList(ADLT_RECENT, most)?;
        let mut found = Vec::new();
        for i in 0..array.GetCount()? {
            // some apps put links there: those are left out
            let Ok(item) = array.GetAt::<windows::core::IUnknown>(i).and_then(|i| i.cast::<IShellItem>()) else {
                continue;
            };
            let Ok(path) = item.GetDisplayName(SIGDN_FILESYSPATH) else { continue };
            let path = take(path);
            let Ok(name) = item.GetDisplayName(SIGDN_NORMALDISPLAY) else { continue };
            found.push(Document { name: take(name), path });
        }
        Result::Ok(found)
    };
    read().unwrap_or_default()
}

/// The files that were opened last, the newest first.
pub fn recent(most: usize) -> Vec<Document> {
    let Some(folder) = std::env::var_os("APPDATA") else { return Vec::new() };
    let folder = std::path::Path::new(&folder).join("Microsoft\\Windows\\Recent");
    let mut links: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    links.sort_by_key(|l| std::cmp::Reverse(l.0));
    let name = |p: &std::path::Path| p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    // folders and settings leave links there too
    let file = |n: &str| n.rsplit_once('.').is_some_and(|(_, end)| (1..6).contains(&end.len()));
    links.truncate(200);
    let documents = links.into_iter().map(|l| Document { name: name(&l.1), path: l.1.to_string_lossy().into_owned() });
    documents.filter(|d| file(&d.name)).take(most).collect()
}

/// Windows' own window about an app or a file.
pub fn properties(hwnd: HWND, place: &str) {
    let file = HSTRING::from(place);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        hwnd,
        lpVerb: w!("properties"),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    let _ = unsafe { ShellExecuteExW(&mut info) };
}

/// The most used ones first, without those that are left out.
pub fn favourites<'a>(all: &'a [Program], without: &[String], most: usize) -> Vec<&'a Program> {
    let now = shell::now();
    let mut some: Vec<_> = all.iter().filter(|p| !p.minor && !without.contains(&p.id)).collect();
    let weight = |p: &Program| p.used.weight(now);
    some.retain(|p| weight(p) > 0.0);
    some.sort_by(|a, b| weight(b).total_cmp(&weight(a)));
    some.truncate(most);
    some
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(rot13("P:\\Hfref\\Uryvhz.rkr"), "C:\\Users\\Helium.exe");
        assert_eq!(file_of("{1AC14E77}\\mspaint.exe"), "mspaint");
        assert_eq!(file_of("Microsoft.VisualStudioCode"), "");
        assert!(is_minor("Uninstall Lumen", "E:\\Lumen\\unins000.exe") && is_minor("Help", "C:\\x\\ISetup.CHM"));
        assert!(!is_minor("Helium", "Helium"));
    }

    #[test]
    fn usage() {
        let mut data = vec![0u8; 72];
        data[4] = 3;
        data[8] = 9;
        data[60..68].copy_from_slice(&(100 * DAY).to_le_bytes());
        let used = read_use(&data).unwrap();
        assert_eq!(used, Used { times: 9, last: 100 * DAY });
        assert!(read_use(&data[..60]).is_none());
        // often long ago counts less than a few times lately
        let old = Used { times: 200, last: 10 * DAY };
        assert!(Used { times: 4, last: 99 * DAY }.weight(100 * DAY) > old.weight(100 * DAY));
        assert_eq!(Used::default().weight(DAY), 0.0);
    }
}
