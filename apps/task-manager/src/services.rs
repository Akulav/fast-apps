//! Windows' services: which there are, starting and stopping them.

use std::time::Duration;

use windows::Win32::System::Services::*;
use windows::core::{HSTRING, PCWSTR};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Service {
    pub name: String,
    pub title: String,
    pub process: u32,
    pub running: bool,
    /// Between running and stopped.
    pub changing: bool,
    pub can_stop: bool,
}

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

fn manager(access: u32) -> windows::core::Result<Handle> {
    unsafe { OpenSCManagerW(None, None, access) }.map(Handle)
}

pub fn list(only_running: bool) -> Vec<Service> {
    let mut found = Vec::new();
    let Ok(manager) = manager(SC_MANAGER_ENUMERATE_SERVICE) else { return found };
    let which = if only_running { SERVICE_ACTIVE } else { SERVICE_STATE_ALL };
    // room for all of them: a PC has some three hundred
    let mut data = vec![0u64; 32 << 10];
    let mut from = 0;
    loop {
        let (mut needed, mut count) = (0, 0);
        let bytes = unsafe { std::slice::from_raw_parts_mut(data.as_mut_ptr().cast::<u8>(), data.len() * 8) };
        let done = unsafe {
            let kind = SC_ENUM_PROCESS_INFO;
            let from = Some(&raw mut from);
            EnumServicesStatusExW(
                manager.0,
                kind,
                SERVICE_WIN32,
                which,
                Some(bytes),
                &mut needed,
                &mut count,
                from,
                None,
            )
        };
        let entries =
            unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<ENUM_SERVICE_STATUS_PROCESSW>(), count as usize) };
        for e in entries {
            let s = &e.ServiceStatusProcess;
            found.push(Service {
                name: unsafe { e.lpServiceName.to_string() }.unwrap_or_default(),
                title: unsafe { e.lpDisplayName.to_string() }.unwrap_or_default(),
                process: s.dwProcessId,
                running: s.dwCurrentState == SERVICE_RUNNING,
                changing: !matches!(s.dwCurrentState, SERVICE_RUNNING | SERVICE_STOPPED | SERVICE_PAUSED),
                can_stop: s.dwControlsAccepted & SERVICE_ACCEPT_STOP != 0,
            });
        }
        // "there is more" comes with a part of the list, and where to go on
        if done.is_ok() || count == 0 {
            return found;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Job {
    Start,
    Stop,
    Restart,
}

/// Does it and waits for it. Most services want an administrator for it.
pub fn run(name: &str, job: Job) -> Result<(), String> {
    let plain = |e: windows::core::Error| e.message().trim().to_string();
    unsafe {
        let manager = manager(SC_MANAGER_CONNECT).map_err(plain)?;
        let access = match job {
            Job::Start => SERVICE_START,
            Job::Stop => SERVICE_STOP,
            Job::Restart => SERVICE_START | SERVICE_STOP,
        };
        let service = OpenServiceW(manager.0, &HSTRING::from(name), access | SERVICE_QUERY_STATUS).map_err(plain)?;
        let service = Handle(service);
        let mut status = SERVICE_STATUS::default();
        if job != Job::Start {
            ControlService(service.0, SERVICE_CONTROL_STOP, &mut status).map_err(plain)?;
            wait(&service, SERVICE_STOPPED)?;
        }
        if job != Job::Stop {
            StartServiceW(service.0, None::<&[PCWSTR]>).map_err(plain)?;
            wait(&service, SERVICE_RUNNING)?;
        }
    }
    Ok(())
}

fn wait(service: &Handle, state: SERVICE_STATUS_CURRENT_STATE) -> Result<(), String> {
    let mut status = SERVICE_STATUS::default();
    for _ in 0..150 {
        if unsafe { QueryServiceStatus(service.0, &mut status) }.is_ok() && status.dwCurrentState == state {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err("The service did not answer in time.".into())
}
