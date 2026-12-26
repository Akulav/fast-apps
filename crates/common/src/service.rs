//! The search service seen from the apps: is it there, does it run, and the buttons to change that. Starting and
//! stopping need no administrator (the service allows it when it is installed); installing and removing do.

use windows::Win32::System::Services::*;
use windows::core::w;

use crate::search::{self, Status};
use crate::{apps, shell};

/// The service's name in Windows. Also in the setup script.
pub const NAME: windows::core::PCWSTR = w!("AkulavFastSearch");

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
