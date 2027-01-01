//! Programs that were installed the usual way. Each is removed by the uninstaller it brought, as Windows' settings do it,
//! and nothing else is touched: what stays behind is looked for afterwards (`scan::Trace`) and shown, not deleted.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use fast_common::hive::{self, Place};
use fast_common::shell;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::{GetProcessId, WaitForSingleObject};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{SHOW_WINDOW_CMD, SW_SHOWNORMAL};
use windows::core::{HSTRING, PCWSTR};

use crate::scan::{self, Trace, UNINSTALL, number, text};

pub const GROUP: &str = "Programs you installed";

#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    key: Place,
    pub name: String,
    publisher: String,
    version: String,
    pub size: Option<u64>,
    folder: Option<PathBuf>,
    way: Way,
}

#[derive(Clone, Debug, PartialEq)]
enum Way {
    /// Windows' own installer, and what it calls the program.
    Installer(String),
    /// The program's own, and what it is told.
    Own(PathBuf, String),
}

/// Other programs need them, have a place of their own in this app, or are this app. In small letters.
const NEEDED: &[&str] = &[
    "microsoft visual c++",
    "microsoft windows desktop runtime",
    "microsoft asp.net",
    "microsoft .net",
    "microsoft edge",
    "microsoft onedrive",
    "microsoft update health",
    "windows app runtime",
    "windows software development kit",
    "webview2",
    "fast apps",
];

/// How what is written in the list is carried out. None: it can't be told, or a shop such as Steam does it in its window.
fn way(id: &str, by_installer: bool, command: &str, there: impl Fn(&Path) -> bool) -> Option<Way> {
    let code = |text: &str| {
        let inside = text.strip_prefix('{')?.strip_suffix('}')?;
        (inside.len() == 36 && inside.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')).then(|| text.to_string())
    };
    if by_installer || command.to_ascii_lowercase().contains("msiexec") {
        let told = command.find('{').and_then(|at| command.get(at..at + 38));
        return code(id).or_else(|| code(told?)).map(Way::Installer);
    }
    if command.contains("://") {
        return None;
    }
    let program = scan::program_of(command, there)?;
    let long = program.to_string_lossy().len();
    let rest = match command.trim().strip_prefix('"') {
        Some(rest) => rest.get(long..)?.strip_prefix('"')?,
        None => command.trim().get(long..)?,
    };
    Some(Way::Own(program, rest.trim().to_string()))
}

fn look_at(id: &str, key: Place) -> Option<Program> {
    let is_on = |name| number(&key, name).is_some_and(|n| n != 0);
    if is_on("SystemComponent") || is_on("NoRemove") || text(&key, "ParentKeyName").is_some() {
        return None;
    }
    let name = text(&key, "DisplayName")?;
    let small = name.to_lowercase();
    if NEEDED.iter().any(|n| small.contains(n)) || text(&key, "ReleaseType").is_some_and(|t| t.contains("pdate")) {
        return None;
    }
    let way = way(id, is_on("WindowsInstaller"), &text(&key, "UninstallString")?, Path::exists)?;
    if matches!(&way, Way::Own(program, _) if !program.exists()) {
        return None; // the leftovers have it
    }
    let folder = text(&key, "InstallLocation").map(|f| PathBuf::from(f.trim_matches('"'))).filter(|f| f.is_absolute());
    Some(Program {
        name,
        publisher: text(&key, "Publisher").unwrap_or_default(),
        version: text(&key, "DisplayVersion").unwrap_or_default(),
        size: number(&key, "EstimatedSize").filter(|s| *s > 0).map(|s| s as u64 * 1024),
        folder,
        way,
        key,
    })
}

pub fn list() -> Vec<Program> {
    let lists = scan::both(UNINSTALL).into_iter().flat_map(|l| scan::below(&l));
    let mut all: Vec<Program> = lists.filter_map(|(id, key)| look_at(&id, key)).collect();
    all.sort_by_key(|p| p.name.to_lowercase());
    all.dedup_by(|a, b| a.name == b.name && a.version == b.version && a.way == b.way);
    all
}

impl Program {
    pub fn words(&self) -> String {
        let by = if self.publisher.is_empty() {
            "Nobody says who made it.".into()
        } else {
            format!("By {}.", self.publisher.trim_end_matches('.'))
        };
        if self.version.is_empty() { by } else { format!("{by} Version {}.", self.version) }
    }

    /// What is started to remove it.
    pub fn command(&self) -> String {
        match &self.way {
            Way::Installer(code) => format!("Windows’ installer removes it: {code}"),
            Way::Own(program, rest) => format!("Its own uninstaller opens: {} {rest}", program.display()),
        }
    }
}

/// What was removed since this window was opened.
static TRACES: Mutex<Vec<Trace>> = Mutex::new(Vec::new());

pub fn traces() -> Vec<Trace> {
    TRACES.lock().unwrap().clone()
}

/// The processes that those in `family` have started, and those of these.
fn grow(family: &mut HashSet<u32>) -> HashSet<u32> {
    let mut all = Vec::new();
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return HashSet::new() };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(list, &mut entry).is_ok();
        while more {
            all.push((entry.th32ProcessID, entry.th32ParentProcessID));
            more = Process32NextW(list, &mut entry).is_ok();
        }
        let _ = CloseHandle(list);
    }
    loop {
        let before = family.len();
        family.extend(all.iter().filter(|(_, parent)| family.contains(parent)).map(|(id, _)| *id).collect::<Vec<_>>());
        if family.len() == before {
            break;
        }
    }
    all.into_iter().map(|(id, _)| id).filter(|id| family.contains(id)).collect()
}

/// Starts it, in front, and waits for it and for everything it starts: many uninstallers go on as a copy of themselves.
fn run(
    window: isize,
    program: &str,
    arguments: &str,
    show: SHOW_WINDOW_CMD,
    gone: impl Fn() -> bool,
) -> Result<(), String> {
    const AT_MOST: Duration = Duration::from_secs(30 * 60);
    let (file, told) = (HSTRING::from(program), HSTRING::from(arguments));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        hwnd: windows::Win32::Foundation::HWND(window as _),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(told.as_ptr()),
        nShow: show.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| e.message().trim().to_string())?;
    let mut family = HashSet::from([unsafe { GetProcessId(info.hProcess) }]);
    family.remove(&0);
    let (begun, mut alone) = (Instant::now(), None);
    while begun.elapsed() < AT_MOST {
        unsafe { WaitForSingleObject(info.hProcess, 300) };
        if !grow(&mut family).is_empty() {
            alone = None;
            std::thread::sleep(Duration::from_millis(200));
        } else if gone() || alone.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(4) {
            break; // some take a moment until they have cleared the list
        } else {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    let _ = unsafe { CloseHandle(info.hProcess) };
    Ok(())
}

/// Has the program removed, and waits until that is done. What it left can be found afterwards.
pub fn remove(window: isize, program: &Program) -> Result<(), String> {
    let gone = || !hive::exists(&program.key);
    if gone() {
        return Ok(());
    }
    match &program.way {
        // the user said yes already: it only shows how far it is
        Way::Installer(code) => run(window, "msiexec.exe", &format!("/x {code} /qb"), SW_SHOWNORMAL, gone)?,
        // the user may write there: what stands there must not get an administrator's rights unasked
        Way::Own(..) if program.key.root == hive::USER && shell::elevated() => {
            return Err("Open Fast Debloat without an administrator’s rights for this one.".into());
        }
        Way::Own(path, rest) => run(window, &path.to_string_lossy(), rest, SW_SHOWNORMAL, gone)?,
    }
    if !gone() {
        return Err("It is still there. Its uninstaller was closed, or wants Windows to restart first.".into());
    }
    let id = program.key.name();
    let trace = Trace::new(&program.name, &program.publisher, id, program.folder.as_deref());
    TRACES.lock().unwrap().push(trace);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    #[test]
    fn how_it_is_removed() {
        const CODE: &str = "{0123ABCD-0000-1111-2222-0123456789AB}";
        let none = |_: &Path| false;
        assert_eq!(way(CODE, true, "", none), Some(Way::Installer(CODE.into())));
        let told = format!("MsiExec.exe /I{CODE}");
        assert_eq!(way("Thing", false, &told, none), Some(Way::Installer(CODE.into())));
        // nothing that isn't a code is ever passed on
        assert_eq!(way("Thing", true, "MsiExec.exe /I{x\" /qn & calc.exe ü üüüüüüüüüüüüüüüüüüü}", none), None);
        let own = |path: &str, rest: &str| Some(Way::Own(path.into(), rest.into()));
        assert_eq!(way("T", false, "\"C:\\A b\\un.exe\" /x \"y z\"", none), own("C:\\A b\\un.exe", "/x \"y z\""));
        assert_eq!(
            way("T", false, "C:\\A b\\un.exe /x", |p| p == Path::new("C:\\A b\\un.exe")),
            own("C:\\A b\\un.exe", "/x")
        );
        assert_eq!(way("T", false, "\"C:\\Steam\\steam.exe\" steam://uninstall/10", none), None);
        assert_eq!(way("T", false, "rundll32 x.dll,Run", none), None);
    }

    /// Only looks.
    #[test]
    fn of_this_pc() {
        for program in list() {
            assert!(!program.name.is_empty() && hive::exists(&program.key));
            assert!(!program.name.starts_with("Fast Apps"), "it doesn't offer to remove itself");
        }
    }

    /// With a program of its own, which only waits and then goes.
    #[test]
    fn waits_for_what_it_starts() {
        let begun = Instant::now();
        let gone = || begun.elapsed() > Duration::from_millis(1500);
        // a process that starts another one and ends at once
        run(0, "cmd.exe", "/c start /b ping -n 3 127.0.0.1", SW_HIDE, gone).unwrap();
        assert!(begun.elapsed() > Duration::from_millis(1500) && begun.elapsed() < Duration::from_secs(20));
    }
}
