//! What Windows tells about all processes at once, in a single call: the same one its own Task Manager makes. Its layout
//! is not documented in full, but has only grown at the end since Windows Vista.

use std::ffi::c_void;

use windows::Win32::Foundation::{HANDLE, NTSTATUS, STATUS_INFO_LENGTH_MISMATCH, UNICODE_STRING};
use windows::core::PWSTR;

windows::core::link!("ntdll.dll" "system" fn NtQuerySystemInformation(class: u32, data: *mut c_void, size: u32, needed: *mut u32) -> NTSTATUS);
windows::core::link!("ntdll.dll" "system" fn NtQueryInformationProcess(process: HANDLE, class: u32, data: *mut c_void, size: u32, needed: *mut u32) -> NTSTATUS);
windows::core::link!("ntdll.dll" "system" fn NtSuspendProcess(process: HANDLE) -> NTSTATUS);
windows::core::link!("ntdll.dll" "system" fn NtResumeProcess(process: HANDLE) -> NTSTATUS);

const PROCESSES: u32 = 5;
const PROCESSOR_TIMES: u32 = 8;
const IDLE_CYCLES: u32 = 83;
const PROCESS_PROGRAM: u32 = 88;
/// Of one process: how much energy it took, and with it how much it sent and received.
const ENERGY: u32 = 76;
const COMMAND_LINE: u32 = 60;

/// SYSTEM_PROCESS_INFORMATION
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RawProcess {
    next: u32,
    pub threads: u32,
    /// The memory only this process uses.
    pub private_memory: i64,
    _faults: [u32; 2],
    /// Counted by the processor itself, and not at every tick of a clock.
    pub cycles: u64,
    pub created: i64,
    pub user: i64,
    pub kernel: i64,
    name: UNICODE_STRING,
    pub priority: i32,
    pub id: usize,
    pub parent: usize,
    pub handles: u32,
    pub session: u32,
    _key: usize,
    _virtual: [usize; 2],
    _page_faults: u32,
    _peak: usize,
    pub working_set: usize,
    _pools: [usize; 4],
    _page_file: [usize; 2],
    pub commit: usize,
    _operations: [i64; 3],
    pub read: i64,
    pub written: i64,
    _other: i64,
}

/// SYSTEM_THREAD_INFORMATION
#[repr(C)]
#[derive(Clone, Copy)]
struct RawThread {
    _times: [i64; 3],
    _wait: u32,
    _start: usize,
    _ids: [usize; 2],
    _priority: [i32; 2],
    _switches: u32,
    state: u32,
    reason: u32,
}

const _: () = assert!(size_of::<RawProcess>() == 256 && size_of::<RawThread>() == 80);

/// The memory a call fills, kept for the next one. Eight bytes each, so that everything in it is aligned.
#[derive(Default)]
pub struct Buffer(Vec<u64>);

fn query(class: u32, buffer: &mut Buffer) -> Option<usize> {
    if buffer.0.is_empty() {
        buffer.0.resize(1 << 16, 0);
    }
    for _ in 0..8 {
        let mut needed = 0;
        let size = buffer.0.len() * 8;
        let done = unsafe { NtQuerySystemInformation(class, buffer.0.as_mut_ptr().cast(), size as u32, &mut needed) };
        if done == STATUS_INFO_LENGTH_MISMATCH {
            // more can have started until the next try
            buffer.0.resize((needed as usize / 8 + 8192).max(buffer.0.len() * 2), 0);
            continue;
        }
        return done.is_ok().then_some((needed as usize).min(size));
    }
    None
}

/// Calls `each` for every process, with its name and if it is suspended. False if Windows gave no list.
pub fn processes(buffer: &mut Buffer, mut each: impl FnMut(&RawProcess, &[u16], bool)) -> bool {
    let Some(length) = query(PROCESSES, buffer) else { return false };
    let start = buffer.0.as_ptr().cast::<u8>();
    let mut at = 0;
    while at + size_of::<RawProcess>() <= length {
        // the buffer is as long as Windows said, and what is read here lies inside
        let raw = unsafe { &*start.add(at).cast::<RawProcess>() };
        let first = at + size_of::<RawProcess>();
        let fit = (length - first) / size_of::<RawThread>();
        let threads = unsafe {
            std::slice::from_raw_parts(start.add(first).cast::<RawThread>(), (raw.threads as usize).min(fit))
        };
        const WAITING: u32 = 5;
        const SUSPENDED: u32 = 5;
        let suspended = !threads.is_empty() && threads.iter().all(|t| t.state == WAITING && t.reason == SUSPENDED);
        let name = match raw.name.Buffer.0 {
            text if text.is_null() => &[][..],
            text => unsafe { std::slice::from_raw_parts(text, raw.name.Length as usize / 2) },
        };
        each(raw, name, suspended);
        if raw.next == 0 {
            break;
        }
        at += raw.next as usize;
    }
    true
}

/// Fills a list with one entry per processor.
fn per_processor<T: Copy + Default>(class: u32) -> Vec<T> {
    let count = unsafe { windows::Win32::System::Threading::GetActiveProcessorCount(0xffff) } as usize;
    let mut list = vec![T::default(); count.max(1)];
    let (size, mut needed) = (size_of_val(&list[..]) as u32, 0);
    let done = unsafe { NtQuerySystemInformation(class, list.as_mut_ptr().cast(), size, &mut needed) };
    // with more than 64 processors only those of this group are told
    list.truncate(if done.is_ok() { needed as usize / size_of::<T>() } else { 0 });
    list
}

/// The cycles each processor had nothing to do.
pub fn idle_cycles() -> Vec<u64> {
    per_processor(IDLE_CYCLES)
}

/// SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION: in 100 ns. The kernel's time includes the idle one.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Times {
    pub idle: i64,
    pub kernel: i64,
    pub user: i64,
    _more: [i64; 2],
    _interrupts: u32,
}

pub fn processor_times() -> Vec<Times> {
    per_processor(PROCESSOR_TIMES)
}

/// The program of any process, also of those that can't be opened, as "\Device\HarddiskVolume3\…".
pub fn program(id: u32) -> Option<String> {
    #[repr(C)]
    struct Ask {
        id: usize,
        name: UNICODE_STRING,
    }
    let mut text = vec![0u16; 1024];
    let name = UNICODE_STRING { Length: 0, MaximumLength: 2048, Buffer: PWSTR(text.as_mut_ptr()) };
    let mut ask = Ask { id: id as usize, name };
    let size = size_of::<Ask>() as u32;
    let done = unsafe { NtQuerySystemInformation(PROCESS_PROGRAM, (&raw mut ask).cast(), size, &mut 0) };
    done.is_ok().then(|| String::from_utf16_lossy(&text[..ask.name.Length as usize / 2])).filter(|t| !t.is_empty())
}

/// How a process was started.
pub fn command_line(process: HANDLE) -> Option<String> {
    let (mut data, mut needed) = (vec![0u64; 512], 0);
    for _ in 0..2 {
        let size = data.len() * 8;
        let done = unsafe {
            NtQueryInformationProcess(process, COMMAND_LINE, data.as_mut_ptr().cast(), size as u32, &mut needed)
        };
        if done.is_ok() {
            let text = unsafe { &*data.as_ptr().cast::<UNICODE_STRING>() };
            (!text.Buffer.is_null()).then_some(())?;
            let text = unsafe { std::slice::from_raw_parts(text.Buffer.0, text.Length as usize / 2) };
            return Some(String::from_utf16_lossy(text));
        }
        data.resize(needed as usize / 8 + 1, 0);
    }
    None
}

/// The bytes a process sent and received since it started.
pub fn network_bytes(process: HANDLE) -> Option<u64> {
    let (mut data, mut needed) = ([0u64; 128], 0);
    let size = size_of_val(&data) as u32;
    // PROCESS_ENERGY_VALUES grew over the years: tries the sizes from the newest down
    for size in [size, 0x1b0, 0x110] {
        let done = unsafe { NtQueryInformationProcess(process, ENERGY, data.as_mut_ptr().cast(), size, &mut needed) };
        if done.is_ok() {
            return Some(data[11].wrapping_add(data[12]));
        }
    }
    None
}

pub fn suspend(process: HANDLE, on: bool) -> bool {
    unsafe { if on { NtSuspendProcess(process) } else { NtResumeProcess(process) } }.is_ok()
}
