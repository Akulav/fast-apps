//! Fast Search as a Windows service: installing it, removing it, and running as one.
//!
//! The service runs as the system, so its program must not be where an ordinary program could replace it. Installing
//! copies it from the user's folder to `C:\Program Files\Akulav\Fast Search`, which only administrators can change.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use fast_common::service::NAME;
use windows::Win32::Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, NO_ERROR};
use windows::Win32::Security::DACL_SECURITY_INFORMATION;
use windows::Win32::System::Services::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::{drives, indexer, server};

type Res<T> = Result<T, String>;

fn said(what: &str) -> impl Fn(windows::core::Error) -> String + '_ {
    move |e| format!("{what}: {}", e.message())
}

pub struct Handle(pub SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

/// Who may do what: the system and administrators everything; whoever is signed in may look, start and stop.
const ACCESS: PCWSTR = w!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;LCRPWPLO;;;IU)");

fn folder() -> Res<PathBuf> {
    let programs = std::env::var_os("ProgramW6432").or(std::env::var_os("ProgramFiles"));
    Ok(PathBuf::from(programs.ok_or("Windows doesn’t say where programs go.")?).join("Akulav").join("Fast Search"))
}

fn manager() -> Res<Handle> {
    let access = SC_MANAGER_CONNECT | SC_MANAGER_CREATE_SERVICE;
    let manager = unsafe { OpenSCManagerW(None, None, access) };
    manager.map(Handle).map_err(said("This needs an administrator"))
}

/// The installed service, if there is one.
fn existing(manager: &Handle) -> Res<Option<Handle>> {
    match unsafe { OpenServiceW(manager.0, NAME, SERVICE_ALL_ACCESS) } {
        Ok(service) => Ok(Some(Handle(service))),
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(None),
        Err(e) => Err(said("The service can’t be opened")(e)),
    }
}

pub fn stop(service: &Handle) -> Res<()> {
    let mut status = SERVICE_STATUS::default();
    let _ = unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) }; // fails if it doesn't run
    for _ in 0..100 {
        unsafe { QueryServiceStatus(service.0, &mut status) }.map_err(said("The service doesn’t answer"))?;
        if status.dwCurrentState == SERVICE_STOPPED {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("The service doesn’t stop.".into())
}

/// Installs the service, or brings an installed one up to date, and starts it.
pub fn install() -> Res<()> {
    let manager = manager()?;
    let known = existing(&manager)?;
    if let Some(service) = &known {
        stop(service)?;
    }
    let folder = folder()?;
    let program = folder.join("fast-search.exe");
    let this = std::env::current_exe().map_err(|e| e.to_string())?;
    if this != program {
        std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        // its process may take a moment to end after the service stopped
        let copy = || std::fs::copy(&this, &program);
        let mut copied = copy();
        for _ in 0..50 {
            if copied.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            copied = copy();
        }
        copied.map_err(|e| format!("{}: {e}", program.display()))?;
    }
    let service = match known {
        Some(service) => service,
        None => {
            let command = HSTRING::from(format!("\"{}\" service", program.display()));
            let (kind, start, error) = (SERVICE_WIN32_OWN_PROCESS, SERVICE_AUTO_START, SERVICE_ERROR_NORMAL);
            let (none, shown) = (PCWSTR::null(), w!("Fast Search"));
            let access = SERVICE_ALL_ACCESS;
            let made = unsafe {
                CreateServiceW(
                    manager.0, NAME, shown, access, kind, start, error, &command, none, None, none, none, none,
                )
            };
            Handle(made.map_err(said("The service can’t be created"))?)
        }
    };
    configure(&service).map_err(said("The service can’t be set up"))?;
    unsafe { StartServiceW(service.0, None) }.map_err(said("The service doesn’t start"))?;
    // ours works without that too
    if let Err(why) = indexer::turn_off(&manager) {
        println!("Windows’ own index is still on: {why}");
    }
    Ok(())
}

fn configure(service: &Handle) -> windows::core::Result<()> {
    let mut words: Vec<u16> = "Keeps the names of all files in memory, so that Fast Files and Fast Disk Space can \
                               search and add up at once. Made by Akulav.\0"
        .encode_utf16()
        .collect();
    let description = SERVICE_DESCRIPTIONW { lpDescription: PWSTR(words.as_mut_ptr()) };
    // all it needs of the system's rights: reading a drive as a whole comes with the account itself
    let mut rights: Vec<u16> = "SeChangeNotifyPrivilege\0SeImpersonatePrivilege\0\0".encode_utf16().collect();
    let privileges = SERVICE_REQUIRED_PRIVILEGES_INFOW { pmszRequiredPrivileges: PWSTR(rights.as_mut_ptr()) };
    let mut again = SC_ACTION { Type: SC_ACTION_RESTART, Delay: 60_000 };
    let failures = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 24 * 3600,
        cActions: 1,
        lpsaActions: &mut again,
        ..Default::default()
    };
    let set = |what, value: *const std::ffi::c_void| unsafe { ChangeServiceConfig2W(service.0, what, Some(value)) };
    set(SERVICE_CONFIG_DESCRIPTION, (&raw const description).cast())?;
    set(SERVICE_CONFIG_REQUIRED_PRIVILEGES_INFO, (&raw const privileges).cast())?;
    set(SERVICE_CONFIG_FAILURE_ACTIONS, (&raw const failures).cast())?;
    unsafe { SetServiceObjectSecurity(service.0, DACL_SECURITY_INFORMATION, server::security(ACCESS)?) }
}

/// Stops the service and removes it and its program. Nothing of it stays.
pub fn remove() -> Res<()> {
    let manager = manager()?;
    if let Err(why) = indexer::turn_on(&manager) {
        println!("Windows’ own index is still off: {why}");
    }
    if let Some(service) = existing(&manager)? {
        stop(&service)?;
        unsafe { DeleteService(service.0) }.map_err(said("The service can’t be removed"))?;
    }
    let folder = folder()?;
    let program = folder.join("fast-search.exe");
    for _ in 0..50 {
        match std::fs::remove_file(&program) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(100)),
            _ => break,
        }
    }
    // only if they are empty: other things may be in there
    let _ = std::fs::remove_dir(&folder);
    let _ = folder.parent().map(std::fs::remove_dir);
    if program.exists() { Err(format!("{} can’t be deleted.", program.display())) } else { Ok(()) }
}

// ---- running as the service ----

/// Windows' handle of our status, once it gave us one.
static STATUS: OnceLock<isize> = OnceLock::new();

fn report(state: SERVICE_STATUS_CURRENT_STATE) {
    let running = state == SERVICE_RUNNING;
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if running { SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN } else { 0 },
        dwWin32ExitCode: NO_ERROR.0,
        ..Default::default()
    };
    if let Some(handle) = STATUS.get() {
        let _ = unsafe { SetServiceStatus(SERVICE_STATUS_HANDLE(*handle as _), &status) };
    }
}

unsafe extern "system" fn control(code: u32, _: u32, _: *mut std::ffi::c_void, _: *mut std::ffi::c_void) -> u32 {
    if code == SERVICE_CONTROL_STOP || code == SERVICE_CONTROL_SHUTDOWN {
        // everything is in memory and nothing is written: there is nothing to finish
        report(SERVICE_STOP_PENDING);
        // a moment later: whoever asked gets an answer first
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(50));
            report(SERVICE_STOPPED);
            std::process::exit(0);
        });
    }
    NO_ERROR.0
}

unsafe extern "system" fn main(_: u32, _: *mut PWSTR) {
    let Ok(handle) = (unsafe { RegisterServiceCtrlHandlerExW(NAME, Some(control), None) }) else { return };
    let _ = STATUS.set(handle.0 as isize);
    report(SERVICE_RUNNING);
    let _ = server::serve(drives::follow());
    // the pipe's name is taken: Windows notes it and tries again later
    std::process::exit(1);
}

/// Called by Windows, never by hand.
pub fn run() -> Res<()> {
    let mut name: Vec<u16> = "AkulavFastSearch\0".encode_utf16().collect();
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: PWSTR(name.as_mut_ptr()), lpServiceProc: Some(main) },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }.map_err(said("Only Windows starts the service this way"))
}

#[cfg(test)]
mod tests {
    /// Whoever changes the service sees this fail, and decides: does the one that runs on everybody's PC have to be
    /// replaced? Then `SINCE` becomes the version this is released with. In any case the number here is the new one.
    #[test]
    fn a_changed_service_gets_a_new_number() {
        const KNOWN: u32 = 0x63c5_ee49;
        let sources = [
            include_str!("drives.rs"),
            include_str!("index.rs"),
            include_str!("indexer.rs"),
            include_str!("ntfs.rs"),
            include_str!("server.rs"),
            include_str!("service.rs").split("#[cfg(test)]").next().unwrap(),
            include_str!("walk.rs"),
            include_str!("../../../crates/common/src/query.rs"),
            include_str!("../../../crates/common/src/search.rs"),
        ];
        // how the lines end, and where they are broken, makes no difference
        let letters = sources.iter().flat_map(|s| s.bytes()).filter(|b| !b.is_ascii_whitespace());
        let now = letters.fold(0x811c_9dc5u32, |all, b| (all ^ b as u32).wrapping_mul(0x0100_0193));
        assert_eq!(now, KNOWN, "see service::SINCE in crates/common: {now:#x}");
    }
}
