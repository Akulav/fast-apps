//! The icons of other programs that the user dragged out from behind the arrow. They stay on the bar, next to it. Only
//! which ones they are is written down: how they look and whom they belong to is what Windows remembers of them. And
//! whether anything is left behind the arrow.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};

use fast_common::registry;
use fast_common::shell::{self, Pixels};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::System::Com::IIDFromString;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GetWindowRect, GetWindowThreadProcessId, HWND_MESSAGE,
};
use windows::core::{BOOL, GUID, HSTRING, w};

use crate::{KEY, tray};

const VALUE: &str = "Beside";
/// More than anyone keeps there.
const MOST: usize = 24;

#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    /// What Windows calls it.
    pub id: String,
    pub name: String,
    pub program: PathBuf,
    pub picture: Option<Pixels>,
}

fn parse(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for id in text.lines().filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_digit())) {
        if !ids.iter().any(|i| i == id) && ids.len() < MOST {
            ids.push(id.into());
        }
    }
    ids
}

pub fn ids() -> Vec<String> {
    parse(&registry::read_text(KEY, VALUE).unwrap_or_default())
}

pub fn save(ids: &[String]) {
    registry::write_text(KEY, VALUE, &ids.join("\n"));
}

/// The order of all of them, after those that are `seen` were put into the order `now`. One that can't be seen stays
/// behind the one it was behind.
pub fn merged(all: &[String], seen: &[&String], now: Vec<String>) -> Vec<String> {
    let mut ids = now;
    for (at, id) in all.iter().enumerate() {
        if seen.contains(&id) || ids.contains(id) {
            continue;
        }
        let before = all[..at].iter().rev().find_map(|b| ids.iter().position(|i| i == b));
        ids.insert(before.map_or(0, |b| b + 1), id.clone());
    }
    ids
}

/// Windows writes its own folders as a number: `{6D809377-…}\App\app.exe`.
fn whole(path: &str) -> PathBuf {
    let whole = path.strip_prefix('{').and_then(|p| p.split_once("}\\")).and_then(|(id, rest)| {
        let id = unsafe { IIDFromString(&HSTRING::from(format!("{{{id}}}"))) }.ok()?;
        Some(shell::known_folder(&id)?.join(rest))
    });
    whole.unwrap_or_else(|| path.into())
}

/// Those that Windows still knows.
pub fn load() -> Vec<Kept> {
    let one = |id: String| {
        let key = format!("{}\\{id}", tray::KNOWN);
        let program = whole(&registry::read_text(&key, "ExecutablePath")?);
        let words = registry::read_text(&key, "InitialTooltip").unwrap_or_default();
        let stem = program.file_stem().unwrap_or_default().to_string_lossy();
        let name = if words.trim().is_empty() { stem.to_string() } else { tray::first_line(&words) };
        let picture = registry::read_bytes(&key, "IconSnapshot").and_then(|p| shell::png_icon(&p));
        Some(Kept { id, name, program, picture })
    };
    ids().into_iter().filter_map(one).collect()
}

/// What runs now.
#[derive(Clone, Default)]
pub struct Now {
    /// The files of all programs, in small letters.
    pub running: HashSet<String>,
    /// Is there an icon that isn't on the bar?
    pub behind: bool,
}

pub fn now() -> Now {
    let processes = processes();
    let behind = behind(&processes);
    Now { running: processes.into_values().collect(), behind }
}

/// How a program tells Windows which icon it means: with a number of its own, or with one of a window's.
#[derive(Clone, Copy, PartialEq)]
enum Mark {
    Own(GUID),
    Window(u32),
}

/// The file of the program, in small letters, and its mark.
fn mark(id: &str) -> Option<(String, Mark)> {
    let key = format!("{}\\{id}", tray::KNOWN);
    let program = registry::read_text(&key, "ExecutablePath")?;
    let own = registry::read_text(&key, "IconGuid").and_then(|g| unsafe { IIDFromString(&HSTRING::from(g)) }.ok());
    let mark = match own {
        Some(own) => Mark::Own(own),
        None => Mark::Window(registry::read_number(&key, "UID")?),
    };
    Some((program.rsplit('\\').next()?.to_lowercase(), mark))
}

/// From where to where something lies, from left to right.
type Span = (i32, i32);

/// How much of Windows' own row comes after the icons: the network, the volume, the clock. Below 0: not known yet.
static REST: AtomicI32 = AtomicI32::new(-1);

/// Windows knows where each icon is, and says so even while its own taskbar is hidden. Not all of them are written down,
/// though: a place in the row that none of ours fills counts as well. Whenever it isn't sure, something is there.
fn behind(processes: &HashMap<u32, String>) -> bool {
    let Some((row, place)) = row() else { return true };
    let runs: HashSet<&String> = processes.values().collect();
    let here = |id: &String| mark(id).filter(|m| runs.contains(&m.0));
    let kept: Vec<_> = ids().iter().filter_map(here).collect();
    let windows = windows();
    let find = |(program, mark): &(String, Mark)| match mark {
        Mark::Own(own) => span(HWND::default(), 0, *own),
        // Explorer has more windows than all others, and no such icons but its own
        Mark::Window(_) if program == "explorer.exe" => None,
        Mark::Window(number) => windows
            .iter()
            .filter(|(_, process)| processes.get(process) == Some(program))
            .find_map(|(window, _)| span(HWND(*window as _), *number, GUID::zeroed())),
    };
    let all = registry::names_of(HKEY_CURRENT_USER, tray::KNOWN, true);
    // an older entry can mean the same icon
    if all.iter().filter_map(here).any(|m| !kept.contains(&m) && find(&m).is_some()) {
        return true;
    }
    let ours: Vec<Span> = kept.iter().filter_map(find).collect();
    if let Some(end) = ours.iter().map(|s| s.1).max() {
        REST.store(row.1 - end, Relaxed);
    }
    let rest = REST.load(Relaxed);
    rest < 0 || has_gap((row.0, row.1 - rest), ours, place)
}

/// Is there room for another icon in the row, which is nearly `place` wide? Also if the row can't be right.
fn has_gap(row: Span, mut ours: Vec<Span>, place: i32) -> bool {
    ours.sort_unstable();
    let mut at = row.0;
    for (left, right) in ours {
        if left < row.0 - place / 2 || left - at > place / 2 {
            return true;
        }
        at = at.max(right);
    }
    row.1 - at > place / 2
}

/// The row with the icons and the clock in Windows' own taskbar, and how wide an icon is there.
fn row() -> Option<(Span, i32)> {
    unsafe {
        let own = FindWindowW(w!("Shell_TrayWnd"), None).ok()?;
        let row = FindWindowExW(Some(own), None, w!("TrayNotifyWnd"), None).ok()?;
        let mut area = RECT::default();
        GetWindowRect(row, &mut area).ok()?;
        (area.right > area.left).then_some(((area.left, area.right), GetDpiForWindow(own) as i32 * 32 / 96))
    }
}

/// Where an icon is, if it is there.
fn span(window: HWND, number: u32, own: GUID) -> Option<Span> {
    let size = size_of::<NOTIFYICONIDENTIFIER>() as u32;
    let icon = NOTIFYICONIDENTIFIER { cbSize: size, hWnd: window, uID: number, guidItem: own };
    let area = unsafe { Shell_NotifyIconGetRect(&icon) }.ok()?;
    Some((area.left, area.right))
}

/// All windows and their processes, also those that are only there for messages: many programs have their icon on one.
fn windows() -> Vec<(isize, u32)> {
    let mut all: Vec<HWND> = Vec::new();
    unsafe extern "system" fn each(window: HWND, l: LPARAM) -> BOOL {
        unsafe { &mut *(l.0 as *mut Vec<HWND>) }.push(window);
        true.into()
    }
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut all as isize)) };
    let (mut last, mut count) = (None, 0);
    // one that goes meanwhile ends the list, or starts it over
    while count < 5000
        && let Ok(window) = unsafe { FindWindowExW(Some(HWND_MESSAGE), last, None, None) }
    {
        all.push(window);
        (last, count) = (Some(window), count + 1);
    }
    let of = |window: HWND| {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
        (window.0 as isize, process)
    };
    all.into_iter().map(of).collect()
}

/// All processes, and the files of their programs in small letters.
fn processes() -> HashMap<u32, String> {
    let mut all = HashMap::new();
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return all };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(list, &mut entry).is_ok();
        while more {
            let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            all.insert(entry.th32ProcessID, String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase());
            more = Process32NextW(list, &mut entry).is_ok();
        }
        let _ = CloseHandle(list);
    }
    all
}

impl Kept {
    pub fn runs(&self, running: &HashSet<String>) -> bool {
        self.program.file_name().is_some_and(|f| running.contains(&f.to_string_lossy().to_lowercase()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_written_down() {
        assert_eq!(parse("12\n34\n12\n\nx\\..\\y\n-5\n7"), ["12", "34", "7"]);
        assert_eq!(parse(&(0..99).map(|i| format!("{i}\n")).collect::<String>()).len(), MOST);
        assert!(parse("").is_empty());
    }

    #[test]
    fn places_of_those_that_are_closed() {
        let list = |text: &str| text.chars().map(String::from).collect::<Vec<_>>();
        let all = list("abcde");
        let change = |seen: &str, now: &str| {
            let seen = list(seen);
            merged(&all, &seen.iter().collect::<Vec<_>>(), list(now)).concat()
        };
        assert_eq!(change("ace", "ace"), "abcde");
        assert_eq!(change("ace", "eac"), "eabcd", "b and d stay behind a and c");
        assert_eq!(change("ace", "ae"), "abde", "c was taken away");
        assert_eq!(change("ace", "acxe"), "abcdxe", "x is new");
        assert_eq!(change("ace", "acbe"), "acdbe", "b came back just now");
        assert_eq!(change("", ""), "abcde");
    }

    #[test]
    fn folders_of_windows() {
        // the folder with the 64-bit programs
        let path = whole("{6D809377-6AF0-444B-8957-A3773F02200E}\\App\\app.exe");
        assert!(path.is_absolute() && path.ends_with("App\\app.exe"), "{path:?}");
        assert_eq!(whole("C:\\a\\b.exe"), PathBuf::from("C:\\a\\b.exe"));
        for odd in ["{x}\\b.exe", "{", "", "{}\\", "{6D809377}"] {
            assert_eq!(whole(odd), PathBuf::from(odd));
        }
    }

    #[test]
    fn windows_for_messages_count_too() {
        let (all, processes) = (windows(), processes());
        assert!(!all.is_empty() && all.iter().filter(|w| processes.contains_key(&w.1)).count() > all.len() / 2);
        // no such icon
        assert!(span(HWND::default(), 0, GUID::from_u128(0x1234)).is_none());
    }

    #[test]
    fn a_place_that_nobody_fills() {
        let three = || vec![(2274, 2314), (2194, 2234), (2234, 2274)];
        assert!(!has_gap((2195, 2314), three(), 40), "only ours");
        assert!(has_gap((2155, 2314), three(), 40), "one before them");
        assert!(has_gap((2195, 2354), three(), 40), "one after them");
        assert!(has_gap((2195, 2314), vec![(2194, 2234), (2274, 2314)], 40), "one between them");
        assert!(!has_gap((2315, 2314), Vec::new(), 40) && has_gap((2275, 2314), Vec::new(), 40));
        assert!(has_gap((2250, 2314), three(), 40), "that is not their row");
    }

    #[test]
    fn this_one_runs() {
        let program = std::env::current_exe().unwrap();
        let kept = |program| Kept { id: "1".into(), name: "".into(), program, picture: None };
        let running = now().running;
        assert!(kept(program).runs(&running) && !kept("C:\\no such program.exe".into()).runs(&running));
    }
}
