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
    /// Holds still, but is there: it goes on or stops, and can't be started.
    pub paused: bool,
    /// Between running and stopped.
    pub changing: bool,
    pub can_stop: bool,
}

impl Service {
    pub fn state(&self) -> &'static str {
        match () {
            _ if self.changing => "Changing…",
            _ if self.running => "Running",
            _ if self.paused => "Paused",
            _ => "Stopped",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum By {
    Title,
    Name,
    Process,
    State,
}

/// Those that are equal stay in the order of their names, whichever way the rest goes.
pub fn sort(list: &mut [Service], by: By, down: bool) {
    // what runs comes first
    let rank = |s: &Service| match () {
        _ if s.running => 0,
        _ if s.changing => 1,
        _ if s.paused => 2,
        _ => 3,
    };
    // the running ones have a number, and those come first
    let process = |s: &Service| if s.process == 0 { u32::MAX } else { s.process };
    list.sort_by_cached_key(|s| (s.title.to_lowercase(), s.name.to_lowercase()));
    match by {
        By::Title if !down => {}
        By::Title => list.reverse(),
        By::Name => list.sort_by_cached_key(|s| s.name.to_lowercase()),
        By::Process => list.sort_by_key(process),
        By::State => list.sort_by_key(rank),
    }
    if down {
        match by {
            By::Title => {}
            By::Name => list.reverse(),
            By::Process => list.sort_by_key(|s| std::cmp::Reverse(s.process)),
            By::State => list.sort_by_key(|s| std::cmp::Reverse(rank(s))),
        }
    }
}

/// Those with every word in their name or their title.
pub fn found<'a>(list: &'a [Service], words: &str) -> Vec<&'a Service> {
    let words = words.to_lowercase();
    let has = |s: &Service, w: &str| s.name.to_lowercase().contains(w) || s.title.to_lowercase().contains(w);
    list.iter().filter(|s| words.split_whitespace().all(|w| has(s, w))).collect()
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
                paused: s.dwCurrentState == SERVICE_PAUSED,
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
    /// When it starts from now on.
    Set(When),
}

/// When Windows starts a service.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    WithWindows,
    /// A little after Windows itself.
    Later,
    Needed,
    Never,
}

impl When {
    pub const ALL: [(When, &str); 4] = [
        (When::WithWindows, "Starts with Windows"),
        (When::Later, "Starts soon after Windows"),
        (When::Needed, "Starts when something needs it"),
        (When::Never, "Never starts"),
    ];
}

/// When a service starts, and what is run for it.
pub fn asked(name: &str) -> Option<(When, String)> {
    unsafe {
        let manager = manager(SC_MANAGER_CONNECT).ok()?;
        let service = Handle(OpenServiceW(manager.0, &HSTRING::from(name), SERVICE_QUERY_CONFIG).ok()?);
        // Windows says that no answer is longer than this
        let mut data = vec![0u64; 1024];
        let mut needed = 0;
        QueryServiceConfigW(service.0, Some(data.as_mut_ptr().cast()), 8192, &mut needed).ok()?;
        let config = &*data.as_ptr().cast::<QUERY_SERVICE_CONFIGW>();
        let program = config.lpBinaryPathName.to_string().unwrap_or_default();
        let mut late = SERVICE_DELAYED_AUTO_START_INFO::default();
        let bytes = std::slice::from_raw_parts_mut((&raw mut late).cast::<u8>(), size_of_val(&late));
        let _ = QueryServiceConfig2W(service.0, SERVICE_CONFIG_DELAYED_AUTO_START_INFO, Some(bytes), &mut needed);
        let when = match config.dwStartType {
            SERVICE_AUTO_START if late.fDelayedAutostart.as_bool() => When::Later,
            SERVICE_AUTO_START => When::WithWindows,
            SERVICE_DISABLED => When::Never,
            _ => When::Needed,
        };
        Some((when, program))
    }
}

fn set_when(name: &str, when: When) -> windows::core::Result<()> {
    unsafe {
        let manager = manager(SC_MANAGER_CONNECT)?;
        let service = Handle(OpenServiceW(manager.0, &HSTRING::from(name), SERVICE_CHANGE_CONFIG)?);
        let start = match when {
            When::WithWindows | When::Later => SERVICE_AUTO_START,
            When::Needed => SERVICE_DEMAND_START,
            When::Never => SERVICE_DISABLED,
        };
        let (kind, error) = (ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE), SERVICE_ERROR(SERVICE_NO_CHANGE));
        ChangeServiceConfigW(service.0, kind, start, error, None, None, None, None, None, None, None)?;
        if start == SERVICE_AUTO_START {
            let late = SERVICE_DELAYED_AUTO_START_INFO { fDelayedAutostart: (when == When::Later).into() };
            let late = Some((&raw const late).cast());
            ChangeServiceConfig2W(service.0, SERVICE_CONFIG_DELAYED_AUTO_START_INFO, late)?;
        }
        Ok(())
    }
}

/// Does it and waits for it. Most services want an administrator for it.
pub fn run(name: &str, job: Job) -> Result<(), String> {
    let plain = |e: windows::core::Error| e.message().trim().to_string();
    if let Job::Set(when) = job {
        return set_when(name, when).map_err(plain);
    }
    unsafe {
        let manager = manager(SC_MANAGER_CONNECT).map_err(plain)?;
        let access = match job {
            Job::Start => SERVICE_START,
            Job::Stop => SERVICE_STOP,
            Job::Restart | Job::Set(_) => SERVICE_START | SERVICE_STOP,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_they_start() {
        let (when, program) = asked("EventLog").unwrap();
        assert!(when == When::WithWindows && program.to_lowercase().contains("svchost"), "{when:?} {program}");
        assert!(asked("no such service").is_none());
    }

    #[test]
    fn sorting() {
        let one = |title: &str, name: &str, process: u32| Service {
            title: title.into(),
            name: name.into(),
            process,
            running: process > 0,
            ..Default::default()
        };
        let mut list = [one("beta", "Z", 0), one("Delta", "a", 9), one("alpha", "k", 0), one("Gamma", "b", 4)];
        let mut order = |by, down| {
            sort(&mut list, by, down);
            list.iter().map(|s| s.title.chars().next().unwrap()).collect::<String>()
        };
        assert_eq!((order(By::Title, false), order(By::Title, true)), ("abDG".into(), "GDba".into()));
        assert_eq!((order(By::State, false), order(By::State, true)), ("DGab".into(), "abDG".into()));
        assert_eq!((order(By::Process, false), order(By::Process, true)), ("GDab".into(), "DGab".into()));
        assert_eq!((order(By::Name, false), order(By::Name, true)), ("DGab".into(), "baGD".into()));
    }
}
