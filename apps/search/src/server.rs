//! Answers the apps' questions over a named pipe. Every connection has a thread; there are never many.
//!
//! The service can see every file, its users can't. So before a name goes out, the folder it is in is opened as the
//! user who asks: only what they could list themselves is shown to them.

use std::collections::HashMap;
use std::fs::File;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use fast_common::query::Query;
use fast_common::search::{self, MAX_REQUEST, PIPE, Reply, Request, Status};
use fast_common::{VERSION, text};
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, RevertToSelf, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Pipes::*;
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::core::{HSTRING, w};

use crate::drives::{Drives, Volume};
use crate::index::Hit;

/// More connections than this wait.
const CONNECTIONS: u32 = 32;
/// Nobody scrolls further than this.
const MOST: usize = 10_000;

/// Who may connect: the system, administrators, and whoever is signed in at this PC. Nobody over the network.
const ACCESS: windows::core::PCWSTR = w!("D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)");

/// Turns text like `ACCESS` into what Windows wants. Never freed: there are two in the program's life.
pub fn security(text: windows::core::PCWSTR) -> windows::core::Result<PSECURITY_DESCRIPTOR> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(text, SDDL_REVISION_1, &mut descriptor, None)? };
    Ok(descriptor)
}

/// Waits for apps, for ever.
pub fn serve(drives: Arc<Drives>) -> windows::core::Result<()> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security(ACCESS)?.0,
        bInheritHandle: false.into(),
    };
    let mut first = FILE_FLAG_FIRST_PIPE_INSTANCE; // fails if another program took the name
    loop {
        let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        let (name, open) = (HSTRING::from(PIPE), PIPE_ACCESS_DUPLEX | first);
        let pipe = unsafe { CreateNamedPipeW(&name, open, mode, CONNECTIONS, 1 << 16, 1 << 16, 0, Some(&attributes)) };
        if pipe.is_invalid() {
            let error = windows::core::Error::from_thread();
            if error.code() != ERROR_PIPE_BUSY.to_hresult() {
                return Err(error);
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            continue;
        }
        first = Default::default();
        let connected = unsafe { ConnectNamedPipe(pipe, None) };
        let pipe = unsafe { File::from_raw_handle(pipe.0) };
        if connected.is_ok() || connected.is_err_and(|e| e.code() == ERROR_PIPE_CONNECTED.to_hresult()) {
            let drives = drives.clone();
            std::thread::spawn(move || talk(pipe, &drives));
        }
    }
}

fn talk(mut pipe: File, drives: &Drives) {
    let mut seen = Seen { pipe: HANDLE(pipe.as_raw_handle()), folders: HashMap::new() };
    while let Ok(message) = search::receive(&mut pipe, MAX_REQUEST) {
        let Some(request) = Request::decode(&message) else { return };
        seen.folders.clear(); // permissions can change
        let reply = answer(request, drives, &mut seen);
        if search::send(&mut pipe, &reply.encode()).is_err() {
            return;
        }
    }
}

/// Which folders the user at the other end may list.
struct Seen {
    pipe: HANDLE,
    folders: HashMap<String, bool>,
}

impl Seen {
    fn may_list(&mut self, folder: &str) -> bool {
        if let Some(known) = self.folders.get(folder) {
            return *known;
        }
        let may = self.try_list(folder);
        self.folders.insert(folder.into(), may);
        may
    }

    fn try_list(&self, folder: &str) -> bool {
        // only what the index knows: drives, never an address on the network
        if !on_a_drive(folder) {
            return false;
        }
        // "\\?\": no limit of 260 characters
        let path = HSTRING::from(format!(r"\\?\{folder}{}", if folder.ends_with(':') { "\\" } else { "" }));
        unsafe {
            if ImpersonateNamedPipeClient(self.pipe).is_err() {
                return false;
            }
            let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
            let flags = FILE_FLAG_BACKUP_SEMANTICS;
            let opened = CreateFileW(&path, FILE_LIST_DIRECTORY.0, share, None, OPEN_EXISTING, flags, None);
            if RevertToSelf().is_err() {
                std::process::abort(); // never go on as somebody else
            }
            opened.map(|h| CloseHandle(h)).is_ok()
        }
    }

    /// May the user see a file's name? They may if they can list the folder it is in.
    fn may_see(&mut self, path: &str) -> bool {
        path.trim_end_matches('\\').rsplit_once('\\').is_none_or(|(folder, _)| self.may_list(folder))
    }
}

/// "C:" or "C:\\folder"
fn on_a_drive(folder: &str) -> bool {
    matches!(folder.as_bytes(), [letter, b':'] | [letter, b':', b'\\', ..] if letter.is_ascii_alphabetic())
}

fn answer(request: Request, drives: &Drives, seen: &mut Seen) -> Reply {
    let volumes: Vec<Arc<Volume>> = drives.all.read().unwrap().clone();
    match request {
        Request::Status => Reply::Status(status(&volumes)),
        Request::Search { query, folder, sort, descending, limit } => {
            let query = Query::parse(&query);
            if query.is_empty() {
                return Reply::Found { total: 0, items: Vec::new() };
            }
            let limit = (limit as usize).min(MOST);
            let locked: Vec<_> = volumes.iter().map(|v| v.index.read().unwrap()).collect();
            let mut total = 0;
            let mut hits: Vec<(usize, Hit)> = Vec::new();
            for (at, index) in locked.iter().enumerate().filter_map(|(i, l)| Some((i, l.as_ref()?))) {
                let below = if folder.is_empty() {
                    None
                } else if let Some(id) = index.folder(&folder) {
                    Some(id)
                } else {
                    continue;
                };
                let found = index.search(&query, below, sort, descending, limit);
                total += found.total;
                hits.extend(found.hits.into_iter().map(|h| (at, h)));
            }
            let index = |at: usize| locked[at].as_ref().unwrap();
            hits.sort_unstable_by(|a, b| index(a.0).compare(&a.1, index(b.0), &b.1, sort, descending));
            hits.truncate(limit);
            let items: Vec<_> = hits.iter().filter_map(|(at, h)| index(*at).item(h)).collect();
            drop(locked); // looking at folders can take a while
            let count = items.len();
            let items: Vec<_> = items.into_iter().filter(|i| seen.may_see(&i.path)).collect();
            Reply::Found { total: total - (count - items.len()) as u64, items }
        }
        Request::Sizes { folder } => {
            if !seen.may_list(folder.trim_end_matches('\\')) {
                return Reply::Failed("You may not look into this folder.".into());
            }
            for volume in &volumes {
                if let Some(index) = &*volume.index.read().unwrap()
                    && let Some(id) = index.folder(&folder)
                {
                    return Reply::Sizes(index.sizes(id));
                }
            }
            Reply::Failed("This folder is not on a drive the service reads.".into())
        }
        Request::Count { folder } => {
            if !seen.may_list(folder.trim_end_matches('\\')) {
                return Reply::Failed("You may not look into this folder.".into());
            }
            for volume in &volumes {
                if let Some(index) = &*volume.index.read().unwrap()
                    && let Some(id) = index.folder(&folder)
                {
                    let (files, folders, size) = index.count(id);
                    return Reply::Count { files, folders, size };
                }
            }
            Reply::Failed("This folder is not on a drive the service reads.".into())
        }
        Request::Tree { folder, limit } => {
            for volume in &volumes {
                if let Some(index) = &*volume.index.read().unwrap()
                    && let Some(id) = index.folder(&folder)
                {
                    let seen = std::cell::RefCell::new(&mut *seen);
                    let allowed = |path: &str| seen.borrow_mut().may_list(path.trim_end_matches('\\'));
                    return match index.tree(id, (limit as usize).min(MOST), allowed) {
                        Some(tree) => Reply::Tree(tree),
                        None => Reply::Failed("This folder is gone.".into()),
                    };
                }
            }
            Reply::Failed("This folder is not on a drive the service reads.".into())
        }
    }
}

fn status(volumes: &[Arc<Volume>]) -> Status {
    let mut s = Status { version: VERSION.into(), memory: memory(), processor: processor(), ..Default::default() };
    for volume in volumes {
        match &*volume.index.read().unwrap() {
            Some(index) => {
                s.files += index.files;
                s.folders += index.folders;
                s.took = s.took.max(volume.took.load(Ordering::Relaxed));
                s.ready.push(volume.name.clone());
            }
            None => {
                s.reading.push(volume.name.clone());
                s.progress.push(volume.progress().unwrap_or(search::UNKNOWN));
            }
        }
    }
    s
}

/// What this program keeps for itself, whether it is in the RAM at the moment or not. The part that is in the RAM (the
/// "working set") says less: it leaves out what was asked for but not touched yet, and what Windows moved elsewhere.
fn memory() -> u64 {
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let read = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
    if read.is_ok() { counters.PagefileUsage as u64 } else { 0 }
}

/// The processor time used so far, in milliseconds.
fn processor() -> u64 {
    let [mut made, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
    let read = unsafe { GetProcessTimes(GetCurrentProcess(), &mut made, &mut ended, &mut kernel, &mut user) };
    let ticks = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    if read.is_ok() { (ticks(kernel) + ticks(user)) / 10_000 } else { 0 }
}

/// For the command line.
pub fn show(items: &[search::Item], total: u64) -> String {
    let mut out = String::new();
    for i in items {
        let size = if i.folder { "folder".into() } else { text::size(i.size) };
        out += &format!("{size:>9}  {:>16}  {}\n", text::date(i.modified), i.path);
    }
    if total > items.len() as u64 {
        out += &format!("… and {} more\n", text::count(total - items.len() as u64));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_drives() {
        assert!(on_a_drive("C:") && on_a_drive("d:\\folder"));
        for other in ["", "C", "C:folder", "\\\\server\\share", "UNC\\server\\share", "GLOBALROOT\\Device", "1:\\x"] {
            assert!(!on_a_drive(other), "{other}");
        }
    }
}
