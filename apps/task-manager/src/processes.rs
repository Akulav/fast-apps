//! The processes: what each takes, which app it belongs to, and what is known about its program.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PWSTR, w};

use crate::nt::{self, Buffer};
use fast_common::gpu::{self, Gpus, Use};

/// A number is given to another process after the first has ended; together with the start it is unique.
pub type Id = (u32, i64);

/// What stays the same as long as a process runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    pub path: Arc<str>,
    /// "Google Chrome", from the program's own description.
    pub title: String,
    pub user: String,
    pub command: String,
    pub admin: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Process {
    pub id: Id,
    pub parent: u32,
    pub name: Arc<str>,
    pub threads: u32,
    pub handles: u32,
    /// The part of the whole processor, in percent.
    pub cpu: f32,
    /// The processor time since its start, in 100 ns.
    pub time: u64,
    /// The memory only it uses.
    pub memory: u64,
    pub commit: u64,
    /// Bytes per second.
    pub read: f64,
    pub written: f64,
    /// None if Windows doesn't tell about this one.
    pub network: Option<f64>,
    pub gpu: Option<f32>,
    pub gpu_memory: u64,
    pub suspended: bool,
    pub efficient: bool,
    /// It has a window: the title of the first one.
    pub window: Option<Arc<str>>,
    pub hung: bool,
    /// That window.
    pub handle: isize,
    /// The names of the services in it.
    pub services: Arc<str>,
    /// None until they are read.
    pub facts: Option<Arc<Facts>>,
}

impl Process {
    /// What a person calls it.
    pub fn title(&self) -> &str {
        match &self.facts {
            Some(f) if !f.title.is_empty() => &f.title,
            _ => self.name.strip_suffix(".exe").unwrap_or(&self.name),
        }
    }
    pub fn path(&self) -> &str {
        self.facts.as_ref().map_or("", |f| &f.path)
    }
}

/// What the counters of a process said the last time.
#[derive(Clone, Copy, Default)]
struct Before {
    cycles: u64,
    read: i64,
    written: i64,
    network: Option<u64>,
    seen: u32,
}

struct Open(HANDLE);

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn open(id: u32, access: PROCESS_ACCESS_RIGHTS) -> Option<Open> {
    unsafe { OpenProcess(access, false, id) }.ok().map(Open)
}

pub struct Processes {
    buffer: Buffer,
    before: HashMap<Id, Before>,
    /// Kept open, so that asking about it again is quick. A handle doesn't keep a process from ending.
    handles: HashMap<Id, Option<Open>>,
    facts: HashMap<Id, Arc<Facts>>,
    names: HashMap<Vec<u16>, Arc<str>>,
    cards: HashMap<Id, Use>,
    services: HashMap<u32, Arc<str>>,
    idle: u64,
    looked: Instant,
    looks: u32,
    volumes: Vec<(String, String)>,
    users: HashMap<Vec<u8>, String>,
    titles: HashMap<String, String>,
}

/// The title of a window, whether it still answers, and the window itself.
type Window = (Arc<str>, bool, isize);

/// The windows a person sees, by whose they are. The one on top stands for the others.
fn windows() -> HashMap<u32, Window> {
    unsafe extern "system" fn look(window: HWND, l: LPARAM) -> BOOL {
        let found = unsafe { &mut *(l.0 as *mut HashMap<u32, Window>) };
        unsafe {
            let owned = GetWindow(window, GW_OWNER).is_ok_and(|o| !o.is_invalid());
            let style = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32;
            let (tool, app) = (style & WS_EX_TOOLWINDOW.0 != 0, style & WS_EX_APPWINDOW.0 != 0);
            if !IsWindowVisible(window).as_bool() || (owned && !app) || tool {
                return true.into();
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4);
            const BY_ITSELF: u32 = 1;
            const BY_WINDOWS: u32 = 2; // on another desktop, or an app from the store that sleeps
            if cloaked & (BY_ITSELF | BY_WINDOWS) != 0 {
                return true.into();
            }
            // InternalGetWindowText never waits for the program, not even for one that hangs
            let mut title = [0u16; 256];
            let length = InternalGetWindowText(window, &mut title) as usize;
            if length == 0 {
                return true.into();
            }
            let mut id = 0;
            GetWindowThreadProcessId(window, Some(&mut id));
            // apps from the store live in a window of Windows'
            let mut class = [0u16; 32];
            let class_length = GetClassNameW(window, &mut class) as usize;
            if String::from_utf16_lossy(&class[..class_length]) == "ApplicationFrameWindow"
                && let Ok(inner) = FindWindowExW(Some(window), None, w!("Windows.UI.Core.CoreWindow"), None)
            {
                GetWindowThreadProcessId(inner, Some(&mut id));
            }
            let hung = IsHungAppWindow(window).as_bool();
            let new = || (String::from_utf16_lossy(&title[..length]).into(), hung, window.0 as isize);
            let entry = found.entry(id).or_insert_with(new);
            entry.1 |= hung;
        }
        true.into()
    }
    let mut found = HashMap::new();
    let _ = unsafe { EnumWindows(Some(look), LPARAM(&raw mut found as isize)) };
    found
}

/// The services that run, by their process.
fn services() -> HashMap<u32, Arc<str>> {
    let mut found: HashMap<u32, Vec<String>> = HashMap::new();
    for s in fast_common::services::list(true) {
        found.entry(s.process).or_default().push(s.title);
    }
    found.into_iter().map(|(id, names)| (id, names.join(", ").into())).collect()
}

/// "\Device\HarddiskVolume3" for each letter.
fn volumes() -> Vec<(String, String)> {
    let mask = unsafe { GetLogicalDrives() };
    let letters = (0..26u8).filter(|i| mask >> i & 1 == 1).map(|i| format!("{}:", (b'A' + i) as char));
    let device = |letter: String| {
        let mut text = [0u16; 512];
        let length = unsafe { QueryDosDeviceW(&HSTRING::from(&letter), Some(&mut text)) } as usize;
        let end = text[..length].iter().position(|c| *c == 0)?;
        Some((String::from_utf16_lossy(&text[..end]) + "\\", letter + "\\"))
    };
    letters.filter_map(device).collect()
}

/// So many characters from a place in `data`. The length comes from the program's own file, which may lie:
/// what would lie outside is left out.
fn inside(data: &[u8], at: *const u8, characters: usize) -> Option<Vec<u16>> {
    let from = (at as usize).checked_sub(data.as_ptr() as usize)?;
    let rest = data.get(from..)?.as_chunks::<2>().0;
    Some(rest.iter().take(characters).map(|c| u16::from_le_bytes(*c)).collect())
}

/// The description a program carries in itself.
fn description(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        (size > 0).then_some(())?;
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()).ok()?;
        let (mut found, mut length) = (std::ptr::null_mut(), 0);
        let languages = w!("\\VarFileInfo\\Translation");
        VerQueryValueW(data.as_ptr().cast(), languages, &mut found, &mut length).as_bool().then_some(())?;
        let [language, page] = inside(&data, found.cast(), length as usize / 2)?.first_chunk::<2>().copied()?;
        let name = HSTRING::from(format!("\\StringFileInfo\\{language:04x}{page:04x}\\FileDescription"));
        VerQueryValueW(data.as_ptr().cast(), &name, &mut found, &mut length).as_bool().then_some(())?;
        let text = String::from_utf16_lossy(&inside(&data, found.cast(), length as usize)?);
        Some(text.trim_end_matches('\0').trim().to_string()).filter(|t| !t.is_empty())
    }
}

/// The token's owner, as the bytes of their number, and if it has an administrator's rights.
fn owner(process: &Open) -> Option<(Vec<u8>, bool)> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process.0, TOKEN_QUERY, &mut token).ok()?;
        let token = Open(token);
        let (mut data, mut size) = ([0u64; 32], 0);
        let room = size_of_val(&data) as u32;
        GetTokenInformation(token.0, TokenUser, Some(data.as_mut_ptr().cast()), room, &mut size).ok()?;
        let sid = (*data.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let sid = std::slice::from_raw_parts(sid.0.cast::<u8>(), GetLengthSid(sid) as usize).to_vec();
        let mut raised = TOKEN_ELEVATION::default();
        let to = Some((&raw mut raised).cast());
        let _ = GetTokenInformation(token.0, TokenElevation, to, size_of::<TOKEN_ELEVATION>() as u32, &mut size);
        Some((sid, raised.TokenIsElevated != 0))
    }
}

fn account(sid: &[u8]) -> String {
    let (mut name, mut domain) = ([0u16; 256], [0u16; 256]);
    let (mut length, mut domain_length, mut kind) = (256, 256, SID_NAME_USE::default());
    let sid = PSID(sid.as_ptr() as _);
    let (to, domain) = (Some(PWSTR(name.as_mut_ptr())), Some(PWSTR(domain.as_mut_ptr())));
    let found = unsafe { LookupAccountSidW(None, sid, to, &mut length, domain, &mut domain_length, &mut kind) };
    if found.is_ok() { String::from_utf16_lossy(&name[..length as usize]) } else { String::new() }
}

fn efficient(process: HANDLE) -> bool {
    let mut state = PROCESS_POWER_THROTTLING_STATE { Version: 1, ..Default::default() };
    let size = size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32;
    unsafe { GetProcessInformation(process, ProcessPowerThrottling, (&raw mut state).cast(), size) }.is_ok()
        && state.StateMask & PROCESS_POWER_THROTTLING_EXECUTION_SPEED != 0
}

impl Processes {
    pub fn new() -> Self {
        Processes {
            buffer: Default::default(),
            before: Default::default(),
            handles: Default::default(),
            facts: Default::default(),
            names: Default::default(),
            cards: Default::default(),
            services: Default::default(),
            idle: 0,
            looked: Instant::now(),
            looks: 0,
            volumes: Vec::new(),
            users: Default::default(),
            titles: Default::default(),
        }
    }

    pub fn measure(&mut self, gpus: &Gpus) -> Vec<Process> {
        let seconds = self.looked.elapsed().as_secs_f64().max(0.001);
        self.looked = Instant::now();
        self.looks = self.looks.wrapping_add(1);
        let looks = self.looks;
        let idle: u64 = nt::idle_cycles().iter().sum();
        // a service that was started a moment ago can wait for its name
        if looks % 5 == 1 {
            self.services = services();
        }
        let windows = windows();
        let mut list: Vec<Process> = Vec::with_capacity(400);
        let mut all = idle.saturating_sub(self.idle);
        self.idle = idle;
        let (names, before) = (&mut self.names, &mut self.before);
        let (nothing, facts, services) = (Arc::<str>::from(""), &self.facts, &self.services);
        nt::processes(&mut self.buffer, |raw, name, suspended| {
            if raw.id == 0 {
                return; // the time nobody needs, already counted
            }
            let id = (raw.id as u32, raw.created);
            let b = before.entry(id).or_insert_with(|| Before {
                // one that started since the last look did all of this since then; the first look compares nothing
                cycles: if looks == 1 { raw.cycles } else { 0 },
                read: raw.read,
                written: raw.written,
                ..Default::default()
            });
            let cycles = raw.cycles.saturating_sub(b.cycles);
            all += cycles;
            let rate = |now: i64, before: i64| (now - before).max(0) as f64 / seconds;
            let (read, written) = (rate(raw.read, b.read), rate(raw.written, b.written));
            (b.cycles, b.read, b.written, b.seen) = (raw.cycles, raw.read, raw.written, looks);
            let name = match names.get(name) {
                Some(known) => known.clone(),
                None => {
                    let text: Arc<str> = String::from_utf16_lossy(name).into();
                    names.insert(name.to_vec(), text.clone());
                    text
                }
            };
            let window = windows.get(&id.0);
            list.push(Process {
                id,
                parent: raw.parent as u32,
                name,
                threads: raw.threads,
                handles: raw.handles,
                cpu: cycles as f32, // made a part of the whole below
                time: (raw.user + raw.kernel).max(0) as u64,
                memory: raw.private_memory.max(0) as u64,
                commit: raw.commit as u64,
                read,
                written,
                suspended,
                window: window.map(|w| w.0.clone()),
                hung: window.is_some_and(|w| w.1),
                handle: window.map_or(0, |w| w.2),
                services: services.get(&id.0).unwrap_or(&nothing).clone(),
                facts: facts.get(&id).cloned(),
                ..Default::default()
            });
        });
        let mut cards = HashMap::new();
        for p in &mut list {
            p.cpu = if all > 0 { 100.0 * p.cpu / all as f32 } else { 0.0 };
            // to see the graphics card of a process Windows wants more rights than for the rest
            let handle = self.handles.entry(p.id).or_insert_with(|| {
                open(p.id.0, PROCESS_QUERY_INFORMATION).or_else(|| open(p.id.0, PROCESS_QUERY_LIMITED_INFORMATION))
            });
            let Some(handle) = handle else { continue };
            let bytes = nt::network_bytes(handle.0);
            if let (Some(bytes), Some(b)) = (bytes, self.before.get_mut(&p.id)) {
                let before = b.network.replace(bytes).unwrap_or(bytes);
                p.network = Some(bytes.saturating_sub(before) as f64 / seconds);
            }
            p.efficient = efficient(handle.0);
            // most processes never draw: those that didn't are asked less often
            let turn = p.id.0 / 4 % 8 == looks % 8;
            if (self.cards.contains_key(&p.id) || looks <= 2 || p.window.is_some() || turn)
                && let Some(used) = gpus.of_process(handle.0)
            {
                cards.insert(p.id, used);
            }
        }
        let loads = gpu::loads(&self.cards, &cards, seconds as f32);
        for p in &mut list {
            if let Some((load, memory)) = loads.get(&p.id.0) {
                (p.gpu, p.gpu_memory) = (Some(*load), *memory);
            }
        }
        self.cards = cards;
        self.before.retain(|_, b| b.seen == looks);
        let before = &self.before;
        self.handles.retain(|id, _| before.contains_key(id));
        self.facts.retain(|id, _| before.contains_key(id));
        list
    }

    /// Reads what was not known yet, for at most this long. True if something was new.
    pub fn learn(&mut self, list: &mut [Process], until: Instant) -> bool {
        let mut new = false;
        for p in list.iter_mut().filter(|p| p.facts.is_none()) {
            if Instant::now() >= until {
                break;
            }
            let facts = Arc::new(self.facts_of(p));
            self.facts.insert(p.id, facts.clone());
            p.facts = Some(facts);
            new = true;
        }
        new
    }

    fn facts_of(&mut self, p: &Process) -> Facts {
        let mut facts = Facts { path: self.path(p.id.0).into(), ..Default::default() };
        if !facts.path.is_empty() {
            let title = self.titles.entry(facts.path.to_string());
            facts.title = title.or_insert_with(|| description(&facts.path).unwrap_or_default()).clone();
        }
        if let Some(Some(handle)) = self.handles.get(&p.id) {
            facts.command = nt::command_line(handle.0).unwrap_or_default();
            if let Some((sid, admin)) = owner(handle) {
                facts.admin = admin;
                facts.user = self.users.entry(sid).or_insert_with_key(|sid| account(sid)).clone();
            }
        }
        facts
    }

    fn path(&mut self, id: u32) -> String {
        let Some(path) = nt::program(id) else { return String::new() };
        for again in [false, true] {
            if again {
                self.volumes = volumes(); // a drive that was not there before
            }
            if let Some((device, letter)) = self.volumes.iter().find(|v| path.starts_with(&v.0)) {
                return format!("{letter}{}", &path[device.len()..]);
            }
        }
        path
    }
}

/// What a row of the list belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    App,
    Background,
    Windows,
}

/// An app with everything it started for itself, or a single process.
#[derive(Clone, Debug)]
pub struct Group {
    pub kind: Kind,
    /// Places in the list of processes. The first is the one the others belong to.
    pub members: Vec<usize>,
}

/// Puts the processes of an app together: those of the same program that started each other, and the browser that an
/// app shows its pages with.
pub fn group(list: &[Process], windows_folder: &str) -> Vec<Group> {
    let by_id: HashMap<u32, usize> = list.iter().enumerate().map(|(i, p)| (p.id.0, i)).collect();
    let above = |i: usize| {
        let p = &list[i];
        // the number may belong to someone who came later
        let parent = *by_id.get(&p.parent)?;
        (parent != i && list[parent].id.1 <= p.id.1).then_some(parent)
    };
    let belongs = |child: usize, parent: usize| {
        let (c, p) = (&list[child], &list[parent]);
        let same = c.name == p.name && c.path().eq_ignore_ascii_case(p.path());
        let helper = &*c.name == "msedgewebview2.exe" && &*p.name != "svchost.exe" && &*p.name != "explorer.exe";
        (same && &*c.name != "svchost.exe" && &*c.name != "explorer.exe") || helper
    };
    let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..list.len() {
        let mut top = i;
        for _ in 0..32 {
            match above(top) {
                Some(parent) if belongs(top, parent) => top = parent,
                _ => break,
            }
        }
        groups.entry(top).or_default().push(i);
    }
    let of_windows = |path: &str| {
        let (folder, rest) = path.split_at_checked(windows_folder.len()).unwrap_or_default();
        path.is_empty() || (folder.eq_ignore_ascii_case(windows_folder) && rest.starts_with('\\'))
    };
    let kind = |members: &[usize]| {
        if members.iter().any(|m| list[*m].window.is_some()) {
            Kind::App
        } else if of_windows(list[members[0]].path()) {
            Kind::Windows
        } else {
            Kind::Background
        }
    };
    let whole = |(top, mut members): (usize, Vec<usize>)| {
        members.retain(|m| *m != top);
        members.insert(0, top);
        Group { kind: kind(&members), members }
    };
    let mut groups: Vec<Group> = groups.into_iter().map(whole).collect();
    groups.sort_by_key(|g| list[g.members[0]].id);
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_lies_about_its_name() {
        let data = [b'a', 0, b'b', 0, b'c', 0];
        assert_eq!(inside(&data, data.as_ptr(), 2), Some(vec![97, 98]));
        assert_eq!(inside(&data, data[2..].as_ptr(), 60000), Some(vec![98, 99]));
        assert_eq!(inside(&data[2..], data.as_ptr(), 1), None);
        assert_eq!(inside(&data[..2], data[4..].as_ptr(), 1), None);
    }

    fn process(id: u32, parent: u32, created: i64, path: &str) -> Process {
        let facts = Facts { path: path.into(), ..Default::default() };
        let name = path.rsplit('\\').next().unwrap().into();
        Process { id: (id, created), parent, name, facts: Some(facts.into()), ..Default::default() }
    }

    #[test]
    fn groups() {
        let mut list = vec![
            process(4, 0, 1, "C:\\Windows\\explorer.exe"),
            process(8, 4, 2, "C:\\Apps\\browser.exe"),
            process(12, 8, 3, "C:\\Apps\\browser.exe"),
            process(16, 12, 4, "C:\\Apps\\browser.exe"),
            // its parent ended, and the number went to a younger process
            process(20, 24, 5, "C:\\Apps\\other.exe"),
            process(24, 4, 9, "C:\\Apps\\other.exe"),
            // not in Windows' folder, only called nearly the same
            process(28, 4, 10, "C:\\Windows Tools\\tool.exe"),
        ];
        list[2].window = Some("A page".into());
        let groups = group(&list, "C:\\Windows");
        let shape: Vec<_> = groups.iter().map(|g| (g.kind, g.members.clone())).collect();
        assert_eq!(
            shape,
            [
                (Kind::Windows, vec![0]),
                (Kind::App, vec![1, 2, 3]),
                (Kind::Background, vec![4]),
                (Kind::Background, vec![5]),
                (Kind::Background, vec![6])
            ]
        );
    }

    /// What Windows says about this very process, twice, with work in between.
    #[test]
    fn measures_itself() {
        let (mut processes, gpus) = (Processes::new(), Gpus::default());
        processes.measure(&gpus);
        let start = Instant::now();
        let mut number = 1u64;
        while start.elapsed().as_millis() < 300 {
            number = std::hint::black_box(number.wrapping_mul(31));
        }
        let mut list = processes.measure(&gpus);
        processes.learn(&mut list, Instant::now() + std::time::Duration::from_secs(20));
        let sum: f32 = list.iter().map(|p| p.cpu).sum();
        assert!((0.1..=100.5).contains(&sum), "{sum}");
        let me = list.iter().find(|p| p.id.0 == std::process::id()).unwrap();
        assert!(me.cpu > 0.5 && me.memory > 100_000, "{me:?}");
        assert!(me.path().eq_ignore_ascii_case(&std::env::current_exe().unwrap().to_string_lossy()), "{me:?}");
        assert!(!me.facts.as_ref().unwrap().user.is_empty());
    }
}
