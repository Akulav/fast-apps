//! Which of the Fast Apps run now, and how much memory they take.

use std::collections::HashMap;

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

/// The bytes only this process uses. None if Windows doesn't tell.
fn memory(process: u32) -> Option<u64> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let mut about = PROCESS_MEMORY_COUNTERS_EX2::default();
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        let told = GetProcessMemoryInfo(handle, (&raw mut about).cast::<PROCESS_MEMORY_COUNTERS>(), size);
        let _ = CloseHandle(handle);
        told.ok().map(|_| about.PrivateWorkingSetSize as u64)
    }
}

/// For each of these programs that runs: its memory, of all of its processes.
pub fn look(programs: &[&'static str]) -> HashMap<&'static str, u64> {
    let mut found = HashMap::new();
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(list, &mut entry).is_ok();
        while more {
            let long = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&entry.szExeFile[..long]);
            if let Some(program) = programs.iter().find(|p| p.eq_ignore_ascii_case(&name)) {
                *found.entry(*program).or_default() += memory(entry.th32ProcessID).unwrap_or(0);
            }
            more = Process32NextW(list, &mut entry).is_ok();
        }
        let _ = CloseHandle(list);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_very_program() {
        let here = std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().into_owned();
        let here: &'static str = here.leak();
        let found = look(&[here, "no-such-program.exe"]);
        assert!(found.len() == 1 && found[here] > 100_000, "{found:?}");
    }
}
