//! Windows' own search index, a service that keeps names and contents of files in a database on the disk. While ours is
//! installed nobody needs it, so it is turned off, and turned on again when ours is removed. Both need an administrator,
//! and happen while one is there anyway.

use windows::Win32::Foundation::{ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Services::*;
use windows::core::{PCWSTR, Result, w};

use crate::service::{Handle, stop};

const NAME: PCWSTR = w!("WSearch");
const KEY: PCWSTR = w!("SOFTWARE\\Akulav\\Fast Search");
/// How Windows started it before.
const BEFORE: PCWSTR = w!("WindowsIndexer");

fn remembered() -> Option<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    let into = Some((&raw mut value).cast());
    let read = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, KEY, BEFORE, RRF_RT_REG_DWORD, None, into, Some(&mut size)) };
    (read == ERROR_SUCCESS).then_some(value)
}

fn remember(start: u32) -> Result<()> {
    let value = Some((&raw const start).cast());
    unsafe { RegSetKeyValueW(HKEY_LOCAL_MACHINE, KEY, BEFORE, REG_DWORD.0, value, 4) }.ok()
}

fn forget() {
    let done = |e: WIN32_ERROR| e == ERROR_SUCCESS;
    unsafe {
        if done(RegDeleteKeyValueW(HKEY_LOCAL_MACHINE, KEY, BEFORE)) {
            // both hold nothing else; with another key inside they stay
            let _ = RegDeleteKeyW(HKEY_LOCAL_MACHINE, KEY);
            let _ = RegDeleteKeyW(HKEY_LOCAL_MACHINE, w!("SOFTWARE\\Akulav"));
        }
    }
}

/// None if this Windows doesn't have it.
fn open(manager: &Handle) -> Option<Handle> {
    let access = SERVICE_QUERY_CONFIG | SERVICE_CHANGE_CONFIG | SERVICE_QUERY_STATUS | SERVICE_START | SERVICE_STOP;
    unsafe { OpenServiceW(manager.0, NAME, access) }.ok().map(Handle)
}

fn how_it_starts(service: &Handle) -> Result<SERVICE_START_TYPE> {
    // the texts are behind the structure. Windows never needs more than 8 KB, and wants it in line for pointers.
    let mut buffer = [0u64; 1024];
    let (config, mut size) = (buffer.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>(), 0);
    unsafe {
        QueryServiceConfigW(service.0, Some(config), size_of_val(&buffer) as u32, &mut size)?;
        Ok((*config).dwStartType)
    }
}

fn start_as(service: &Handle, start: SERVICE_START_TYPE) -> Result<()> {
    let (same, none) = (SERVICE_NO_CHANGE, PCWSTR::null());
    unsafe {
        let same_kind = ENUM_SERVICE_TYPE(same);
        let same_error = SERVICE_ERROR(same);
        ChangeServiceConfigW(service.0, same_kind, start, same_error, none, none, None, none, none, none, none)
    }
}

/// Stops it, and it doesn't start with Windows anymore. One that was off already stays the user's own business.
pub fn turn_off(manager: &Handle) -> std::result::Result<(), String> {
    let Some(service) = open(manager) else { return Ok(()) };
    let work = || {
        let start = how_it_starts(&service)?;
        if start != SERVICE_DISABLED {
            // first of all: whatever happens now, it can be turned on again
            remember(start.0)?;
            start_as(&service, SERVICE_DISABLED)?;
        }
        Result::Ok(())
    };
    work().map_err(|e| e.message())?;
    stop(&service)
}

/// As it was before `turn_off`, if that did anything.
pub fn turn_on(manager: &Handle) -> std::result::Result<(), String> {
    let Some(before) = remembered().map(SERVICE_START_TYPE) else { return Ok(()) };
    if let Some(service) = open(manager) {
        // somebody turned it on themselves meanwhile: that counts
        if how_it_starts(&service).map_err(|e| e.message())? == SERVICE_DISABLED {
            start_as(&service, before).map_err(|e| e.message())?;
            if before == SERVICE_AUTO_START {
                let _ = unsafe { StartServiceW(service.0, None) }; // or else with Windows
            }
        }
    }
    forget();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only looks: this needs no administrator.
    #[test]
    fn reads_how_a_service_starts() {
        unsafe {
            let manager = Handle(OpenSCManagerW(None, None, SC_MANAGER_CONNECT).unwrap());
            let service = Handle(OpenServiceW(manager.0, w!("RpcSs"), SERVICE_QUERY_CONFIG).unwrap());
            assert_eq!(how_it_starts(&service).unwrap(), SERVICE_AUTO_START);
        }
    }
}
