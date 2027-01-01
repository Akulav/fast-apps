//! The search service seen from the apps: is it there, does it run, and the buttons to change that. Starting and
//! stopping need no administrator (the service allows it when it is installed); installing and removing do.

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::w;

use crate::registry::{self, SUITE};
use crate::search::{self, Status};
use crate::update::numbers;
use crate::{apps, shell};

/// The service's name in Windows. Also in the setup script.
pub const NAME: windows::core::PCWSTR = w!("AkulavFastSearch");

/// The oldest service that does all that today's does. Updates of the apps that change nothing in it leave it alone. A test
/// in `apps/search` says when this has to go up.
pub const SINCE: &str = "2.10.0";

/// Does the service have to be replaced by the one that came with the apps?
pub fn is_old(status: &Status) -> bool {
    numbers(&status.version) < numbers(SINCE)
}

/// After an update of the apps: the service follows by itself if it is too old for them. Windows asks for permission, as the
/// service runs as part of Windows, from a folder only administrators can write to. It is asked only once for each version;
/// who says no finds the button on the page about the search. Waits until it is done.
pub fn keep_up() {
    const ASKED: &str = "ServiceAsked";
    let State::Running(status) = state() else { return };
    let asked = || registry::read_text(SUITE, ASKED).is_some_and(|a| numbers(&a) >= numbers(SINCE));
    if !is_old(&status) || crate::window::aside().is_some() || asked() {
        return;
    }
    // the setup starts two programs that both look: the first one does it. Windows frees it when the program ends.
    let first = unsafe { CreateMutexW(None, false, w!("Local\\Akulav.FastApps.Service")) };
    if first.is_err() || unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return;
    }
    registry::write_text(SUITE, ASKED, SINCE);
    let _ = run(Job::Install);
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Missing,
    Stopped,
    /// Between the others.
    Working,
    Running(Status),
}

impl State {
    /// Milliseconds until it is worth asking again: while drives are read, something changes all the time.
    pub fn pause(&self) -> u32 {
        match self {
            State::Running(status) if !status.reading.is_empty() => 200,
            _ => 1000,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Job {
    Install,
    Remove,
    Start,
    Stop,
}

/// A handle of the service manager, closed when dropped.
struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

fn open(access: u32) -> windows::core::Result<Handle> {
    unsafe {
        let manager = Handle(OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?);
        Ok(Handle(OpenServiceW(manager.0, NAME, access)?))
    }
}

pub fn state() -> State {
    // also true for one started by hand in a terminal
    if let Some(status) = search::status() {
        return State::Running(status);
    }
    let Ok(service) = open(SERVICE_QUERY_STATUS) else { return State::Missing };
    let mut status = SERVICE_STATUS::default();
    match unsafe { QueryServiceStatus(service.0, &mut status) } {
        Ok(()) if status.dwCurrentState == SERVICE_STOPPED => State::Stopped,
        Ok(()) => State::Working,
        Err(_) => State::Missing,
    }
}

/// Does it and waits until it is done. Call it from a thread of its own.
pub fn run(job: Job) -> Result<(), String> {
    match job {
        Job::Start => {
            let service = open(SERVICE_START).map_err(|e| e.message())?;
            unsafe { StartServiceW(service.0, None) }.map_err(|e| e.message())?;
            wait(|s| matches!(s, State::Running(_)))
        }
        Job::Stop => {
            let service = open(SERVICE_STOP).map_err(|e| e.message())?;
            let mut status = SERVICE_STATUS::default();
            unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) }.map_err(|e| e.message())?;
            wait(|s| matches!(s, State::Stopped | State::Missing))
        }
        Job::Install | Job::Remove => {
            let program = apps::SEARCH.path().ok_or("fast-search.exe is missing. Install Fast Apps again.")?;
            let word = if job == Job::Install { "install" } else { "remove" };
            match shell::run_elevated(&program, word) {
                Some(0) if job == Job::Install => {
                    let done = wait(|s| matches!(s, State::Running(_)));
                    apps::LAUNCHER.start(["--tray"]); // the icon next to the clock, if it is wanted
                    done
                }
                Some(0) => Ok(()),
                Some(_) => Err("That didn’t work. `fast-search status` in a terminal may say why.".into()),
                None => Err("Windows was not given permission.".into()),
            }
        }
    }
}

fn wait(done: impl Fn(&State) -> bool) -> Result<(), String> {
    for _ in 0..100 {
        if done(&state()) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err("The service did not answer in time.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_old_ones_are_replaced() {
        let old = |version: &str| is_old(&Status { version: version.into(), ..Status::default() });
        assert!(old("2.9.0") && old("1.12.3") && old("?"), "one that can't say its version is old");
        assert!(!old(SINCE) && !old(crate::VERSION) && !old("10.0.0"));
    }
}
