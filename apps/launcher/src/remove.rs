//! Takes one app off this PC, with everything that was set up for it: the program, its shortcuts and settings, and what
//! Windows was told about it. The user's own files are never touched, and the other apps stay.

use std::path::{Path, PathBuf};
use std::time::Duration;

use fast_common::service::{self, Job, State};
use fast_common::{apps, defaults, explorer, registry, resident, shell, update};
use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PWSTR, w};

use crate::{APPS, SEARCH_COMPONENT, tray};

/// Where the setup remembers what it installed. The name comes from the AppId in `installer/fast-apps.iss`.
const SETUP: &str = match option_env!("FAST_APPS_SETUP") {
    Some(key) => key,
    None => "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{7C0D5E1B-3A94-4F2E-9B67-D1A8F04C52E3}_is1",
};
const CLASSES: &str = "Software\\Classes";
const EXPLORER: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer";
const REGISTERED: &str = "Software\\RegisteredApplications";

/// Takes the app with this component's name away. Returns when it is gone.
pub fn remove(component: &str) -> Result<(), String> {
    // a copy built from source is not ours to delete
    let folder = update::installed_in().ok_or("This copy was not installed by the setup.")?;
    let app = APPS.iter().find(|a| a.1 == component).map(|a| &a.0);
    let app = app.or((component == SEARCH_COMPONENT).then_some(&apps::SEARCH)).ok_or("There is no such app.")?;
    let program = folder.join(app.exe);
    if component == SEARCH_COMPONENT {
        if service::state() != State::Missing {
            service::run(Job::Remove)?;
        }
        tray::quit();
    }
    // what stays in the background has no window to close
    for part in [resident::DIALOGS, resident::MENU, resident::TASKBAR].iter().filter(|r| r.app.exe == app.exe) {
        part.quit();
    }
    if app.exe == apps::SETTINGS.exe {
        // Win+I and the desktop's menu open Windows' own settings again
        let _ = std::process::Command::new(&program).arg("--give-back").status();
    }
    close(&program, app.name)?;
    if app.exe == apps::ERASER.exe {
        // what a power cut left behind while it filled the free space
        let _ = std::process::Command::new(&program).arg("--clean").status();
    }
    if app.exe == apps::FILES.exe
        && registry::read_text("Software\\Akulav\\Fast Files", "Shares").is_some_and(|s| !s.is_empty())
    {
        // folders it shared in the network, and the accounts it made for them
        let done = std::process::Command::new(&program).arg("--stop-sharing").status();
        if !done.is_ok_and(|s| s.success()) {
            return Err("It still shares folders, and Windows needs your permission to stop that. Try again.".into());
        }
    }
    if app.exe == apps::NOTEPAD.exe {
        // gives Notepad its place back, and puts what was never saved into the recycle bin
        let _ = std::process::Command::new(&program).arg("--remove").status();
    }
    // the program first: if that fails, the app is still whole
    delete(&program).map_err(|e| format!("{} could not be deleted: {e}", app.exe))?;
    if app.exe == apps::FILES.exe {
        shell::clean_copies(Duration::ZERO); // files looked at in archives
        explorer::give_back();
    }
    for name in [app.name, "Fast Search"] {
        // the shortcut for searching needs both Fast Files and Fast Search
        if (name == app.name || app.exe == apps::FILES.exe)
            && let Some(menu) = shell::known_folder(&FOLDERID_Programs)
        {
            let _ = std::fs::remove_file(menu.join(name).with_extension("lnk"));
        }
    }
    if app.exe == apps::RECOVERY.exe {
        delete_kept(app.name, &["ffrscan", "tmp"]); // its searches (`work::notes` there)
    }
    if [apps::DEBLOAT.exe, apps::REGISTRY.exe].contains(&app.exe) {
        delete_kept(app.name, &["reg"]); // copies of what it took out of the registry
    }
    if app.exe == apps::SETTINGS.exe {
        delete_kept(app.name, &["txt"]); // the names of Windows' settings
    }
    if app.exe == apps::DOCUMENTS.exe {
        delete_index(app.name);
    }
    forget(app, &program);
    remember_choice(component);
    Ok(())
}

/// The files an app kept in its folder. Anything else someone put there stays.
fn delete_kept(app: &str, kinds: &[&str]) {
    let Some(ours) = std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("Akulav")) else { return };
    let folder = ours.join(app);
    for file in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
        if file.path().extension().is_some_and(|e| kinds.iter().any(|k| e == *k)) {
            let _ = std::fs::remove_file(file.path());
        }
    }
    for folder in [folder, ours] {
        let _ = std::fs::remove_dir(folder); // only when it is empty
    }
}

/// What Fast Documents kept of the documents it read: a folder for each one that was searched. The documents stay.
fn delete_index(app: &str) {
    let Some(ours) = std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("Akulav").join(app)) else {
        return;
    };
    for place in std::fs::read_dir(&ours).into_iter().flatten().flatten() {
        for file in std::fs::read_dir(place.path()).into_iter().flatten().flatten() {
            let name = file.file_name();
            let name = name.to_string_lossy();
            if ["list", "lock"].contains(&&*name) || name.ends_with(".part") || name.ends_with(".new") {
                let _ = std::fs::remove_file(file.path());
            }
        }
        let _ = std::fs::remove_dir(place.path()); // only when it is empty
    }
    delete_kept(app, &[]);
}

/// What the app and Windows wrote down about it.
fn forget(app: &apps::App, program: &Path) {
    let key = format!("Software\\Akulav\\{}", app.name);
    defaults::give(app); // while it is still written down what it opened
    let types = format!("{key}\\Capabilities\\FileAssociations");
    for extension in registry::names(&types) {
        let Some(kind) = registry::read_text(&types, &extension) else { continue };
        registry::delete_value(&format!("{CLASSES}\\{extension}\\OpenWithProgids"), &kind);
        registry::delete_value(&format!("{EXPLORER}\\FileExts\\{extension}\\OpenWithProgids"), &kind);
        let asked = "Software\\Microsoft\\Windows\\CurrentVersion\\ApplicationAssociationToasts";
        registry::delete_value(asked, &format!("{kind}_{extension}"));
        if kind.starts_with("Akulav.") {
            registry::delete_key(&format!("{CLASSES}\\{kind}"));
        }
    }
    registry::delete_value(REGISTERED, app.name);
    registry::delete_key(&key);
    registry::delete_key(&format!("{CLASSES}\\Applications\\{}", app.exe));
    let names = format!("{CLASSES}\\Local Settings\\Software\\Microsoft\\Windows\\Shell\\MuiCache");
    for what in ["FriendlyAppName", "ApplicationCompany"] {
        registry::delete_value(&names, &format!("{}.{what}", program.display()));
    }
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// The next update must not bring it back.
fn remember_choice(component: &str) {
    let (chosen, not) = ("Inno Setup: Selected Components", "Inno Setup: Deselected Components");
    let Some(list) = registry::read_text(SETUP, chosen) else { return };
    let (list, other) = without(&list, &registry::read_text(SETUP, not).unwrap_or_default(), component);
    registry::write_text(SETUP, "Inno Setup: Setup Type", "custom");
    registry::write_text(SETUP, chosen, &list);
    registry::write_text(SETUP, not, &other);
}

/// Moves a name from one list to the other.
fn without(list: &str, other: &str, name: &str) -> (String, String) {
    let parts =
        |l: &str| -> Vec<String> { l.split(',').filter(|p| !p.is_empty() && *p != name).map(String::from).collect() };
    let mut other = parts(other);
    other.push(name.into());
    (parts(list).join(","), other.join(","))
}

/// A program that just ended is held by Windows for a moment longer.
fn delete(program: &Path) -> std::io::Result<()> {
    for _ in 0..30 {
        match std::fs::remove_file(program) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
            done => return done,
        }
    }
    std::fs::remove_file(program)
}

/// Closes the app's windows, as pressing their X does.
fn close(program: &Path, name: &str) -> Result<(), String> {
    for _ in 0..50 {
        let windows = windows_of(program);
        if windows.is_empty() {
            return Ok(());
        }
        for window in windows {
            let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(format!("{name} is still open. Close it and try again."))
}

fn windows_of(program: &Path) -> Vec<HWND> {
    struct Look<'a> {
        program: &'a Path,
        found: Vec<HWND>,
    }
    unsafe extern "system" fn look(window: HWND, l: LPARAM) -> BOOL {
        unsafe {
            let look = &mut *(l.0 as *mut Look);
            if IsWindowVisible(window).as_bool() && owner(window).is_some_and(|p| same(&p, look.program)) {
                look.found.push(window);
            }
        }
        true.into()
    }
    let mut looking = Look { program, found: Vec::new() };
    let _ = unsafe { EnumWindows(Some(look), LPARAM(&raw mut looking as isize)) };
    looking.found
}

fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

/// The program a window belongs to.
fn owner(window: HWND) -> Option<PathBuf> {
    unsafe {
        let mut id = 0;
        GetWindowThreadProcessId(window, Some(&mut id));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
        let (mut path, mut length) = ([0u16; 1024], 1024);
        let read = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length);
        let _ = CloseHandle(process);
        read.ok()?;
        Some(String::from_utf16_lossy(&path[..length as usize]).into())
    }
}

/// `fast-apps.exe --remove <component>`: the same without the window.
pub fn from_command_line(component: &str) {
    if let Err(e) = remove(component) {
        let words = HSTRING::from(e);
        unsafe { MessageBoxW(None, &words, w!("Fast Apps"), MB_OK | MB_ICONINFORMATION) };
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices() {
        let (list, other) = without("launcher,photos,files,search", "videos", "files");
        assert_eq!((list.as_str(), other.as_str()), ("launcher,photos,search", "videos,files"));
        assert_eq!(without("files", "", "files"), (String::new(), "files".into()));
    }
}
