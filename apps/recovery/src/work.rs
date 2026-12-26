//! What takes long: searching, bringing files back and copying a disk, each told to the window as it goes. Also asking for
//! an administrator, and where notes about searches are kept.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use fast_common::window::{Busy, Poster};
use fast_common::{apps, registry, shell};
use fast_recovery::device::{self, DeviceInfo, DeviceKind};
use fast_recovery::recover::{self, Layout, PartialPolicy};
use fast_recovery::scan::{self, HitId, Phase};
use fast_recovery::{
    ImageEvent, ImageOptions, JobHandle, RecoverEvent, RecoverOptions, ScanEvent, ScanHandle, ScanMode, ScanOptions,
    Session, SourceSpec,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, w};

use crate::{KEY, Message};

pub type Shared = Arc<RwLock<Session>>;

/// How many searches are remembered.
const KEPT: usize = 5;

/// A search that is going on, or that ended.
pub struct Search {
    pub handle: ScanHandle,
    pub phase: Phase,
    pub done: u64,
    pub all: u64,
    pub speed: f64,
    pub left: Option<Duration>,
    pub running: bool,
}

/// The search to end properly when the window closes, and if it has ended.
static CURRENT: Mutex<Option<(ScanHandle, Arc<AtomicBool>)>> = Mutex::new(None);

/// Starts to search. What is found goes straight into the session.
pub fn search(
    poster: &Poster<Message>,
    number: u64,
    source: SourceSpec,
    mode: ScanMode,
    lock: bool,
    resume: Option<Box<Session>>,
) -> (Search, Shared) {
    let mode = resume.as_ref().map_or(mode, |r| r.mode);
    let mut options = ScanOptions { mode, lock, checkpoint_dir: notes(), ..Default::default() };
    if let Some(resume) = resume {
        options.session_id = resume.id.clone();
        options.resume = Some(resume);
    }
    let session = Session::new(options.session_id.clone(), source.clone(), mode);
    let session = Arc::new(RwLock::new(session));
    let (handle, events) = fast_recovery::start_scan(source, options);
    let ended = Arc::new(AtomicBool::new(false));
    *CURRENT.lock().unwrap() = Some((handle.clone(), ended.clone()));
    let (poster, found) = (poster.clone(), session.clone());
    std::thread::spawn(move || {
        for event in events {
            match event {
                ScanEvent::Hits(batch) => {
                    found.write().unwrap().apply(batch);
                    poster.post(Message::Found(number));
                    continue;
                }
                ScanEvent::Fingerprint(print) => {
                    found.write().unwrap().fingerprint = print;
                    continue;
                }
                ScanEvent::SectorMap(_) | ScanEvent::BadRange(_) => continue,
                ScanEvent::Done(_) | ScanEvent::Failed(_) => ended.store(true, Relaxed),
                _ => {}
            }
            poster.post(Message::Search(number, event));
        }
        ended.store(true, Relaxed);
    });
    let search = Search { handle, phase: Phase::Preparing, done: 0, all: 0, speed: 0.0, left: None, running: true };
    (search, session)
}

/// The window is gone: the search writes down how far it came and lets go of the disk.
pub fn end() {
    let Some((handle, ended)) = CURRENT.lock().unwrap().take() else { return };
    handle.cancel();
    let start = Instant::now();
    while !ended.load(Relaxed) && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Files that are brought back, or a disk that is copied.
pub struct Job {
    pub title: String,
    pub handle: JobHandle,
    pub done: u64,
    pub all: u64,
    pub speed: f64,
    pub now: String,
}

/// Can files go to this folder? None if they can.
pub fn objection(source: &DeviceInfo, to: &Path, needed: u64) -> Option<String> {
    let check = recover::check_destination(source, to, needed);
    check.first_blocker().map(|b| format!("{}.", b.text.trim_end_matches('.')))
}

pub fn bring_back(poster: &Poster<Message>, session: &Session, files: Vec<HitId>, to: PathBuf, layout: Layout) -> Job {
    let title = match files.len() {
        1 => "Bringing back 1 file".into(),
        n => format!("Bringing back {} files", fast_common::text::count(n as u64)),
    };
    let options = RecoverOptions {
        dest: to,
        layout,
        partial_policy: PartialPolicy::Suffix,
        write_timestamps: true,
        retries: 2,
        dest_rotational: false,
    };
    let (handle, events) = fast_recovery::start_recovery(session, files, options);
    // the window can be closed: the files still arrive
    let (poster, busy) = (poster.clone(), Busy::start());
    std::thread::spawn(move || {
        let _busy = busy;
        events.into_iter().for_each(|event: RecoverEvent| {
            poster.post(Message::Recover(event));
        });
    });
    Job { title, handle, done: 0, all: 0, speed: 0.0, now: String::new() }
}

pub fn copy_disk(poster: &Poster<Message>, source: SourceSpec, to: PathBuf) -> Job {
    let title = format!("Copying {}", source.device.model);
    let now = to.display().to_string();
    let (handle, events) = fast_recovery::start_imaging(source, to, ImageOptions::default());
    let (poster, busy) = (poster.clone(), Busy::start());
    std::thread::spawn(move || {
        let _busy = busy;
        events.into_iter().for_each(|event: ImageEvent| {
            poster.post(Message::Image(event));
        });
    });
    Job { title, handle, done: 0, all: 0, speed: 0.0, now }
}

// ---- notes about searches ----

/// Where searches are kept, to go on with them later. The launcher and the uninstaller delete it.
pub fn notes() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Akulav\\Fast File Recovery"))
}

/// The files in there, newest first.
fn kept() -> Vec<PathBuf> {
    let Some(files) = notes().and_then(|n| std::fs::read_dir(n).ok()) else { return Vec::new() };
    let ours = files.flatten().filter(|f| f.path().extension().is_some_and(|e| e == "ffrscan"));
    let mut files: Vec<_> = ours.filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path()))).collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files.into_iter().map(|f| f.1).collect()
}

pub fn notes_size() -> (usize, u64) {
    let files = kept();
    (files.len(), files.iter().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum())
}

pub fn delete_notes(from: usize) {
    for file in kept().into_iter().skip(from) {
        let _ = std::fs::remove_file(file);
    }
}

/// An earlier search of the same place that was stopped half-way. Forgets the oldest ones.
pub fn stopped(source: &SourceSpec) -> Option<Box<Session>> {
    delete_notes(KEPT);
    let sessions = kept().into_iter().filter_map(|f| scan::load_session(&f).ok());
    let mut same = sessions.filter(|s| {
        !s.finished && !s.scanned.is_empty() && s.source.device.id == source.device.id && s.source.range == source.range
    });
    same.next().map(Box::new)
}

// ---- administrator ----

pub fn elevated() -> bool {
    unsafe { IsUserAnAdmin() }.as_bool()
}

/// What to begin with when the app is started: a disk or an image, and how to search it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Begin {
    pub disk: Option<String>,
    pub image: Option<PathBuf>,
    pub part: Option<u32>,
    pub quick: bool,
    pub unlocked: bool,
    /// Start right away instead of only showing it.
    pub now: bool,
}

impl Begin {
    pub fn read(arguments: impl IntoIterator<Item = String>) -> Self {
        let mut begin = Begin::default();
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            match argument.as_str() {
                "--disk" => begin.disk = arguments.next(),
                "--part" => begin.part = arguments.next().and_then(|n| n.parse().ok()),
                "--quick" => begin.quick = true,
                "--unlocked" => begin.unlocked = true,
                "--start" => begin.now = true,
                path => begin.image = Some(path.into()),
            }
        }
        begin
    }

    /// The same as arguments. An image needs no administrator, so only a disk is ever passed on.
    fn arguments(&self) -> String {
        let mut words = vec!["--start".to_string()];
        words.extend(self.disk.iter().map(|d| format!("--disk {d}")));
        words.extend(self.part.map(|p| format!("--part {p}")));
        words.extend(self.quick.then(|| "--quick".into()));
        words.extend(self.unlocked.then(|| "--unlocked".into()));
        words.join(" ")
    }

    /// Starts the app again as administrator, once Windows has asked. False if the user said no.
    pub fn as_administrator(&self, hwnd: HWND) -> bool {
        let Ok(program) = std::env::current_exe() else { return false };
        let (program, arguments) = (HSTRING::from(program.as_path()), HSTRING::from(self.arguments()));
        let started = unsafe { ShellExecuteW(Some(hwnd), w!("runas"), &program, &arguments, None, SW_SHOWNORMAL) };
        started.0 as usize > 32
    }
}

/// Opens a page or a folder. An administrator's program hands its rights to what it starts, so Explorer does it then.
pub fn open(address: &str) {
    if elevated() {
        let _ = Command::new("explorer.exe").arg(address).spawn();
    } else {
        shell::open(address);
    }
}

pub fn open_folder(folder: &Path) {
    if elevated() || !apps::FILES.start([folder]) {
        open(&folder.to_string_lossy());
    }
}

pub fn open_launcher() {
    match apps::LAUNCHER.path() {
        Some(launcher) if elevated() => open(&launcher.to_string_lossy()),
        _ => apps::open_launcher(),
    }
}

// ---- settings ----

pub fn layout() -> Layout {
    match registry::read_number(KEY, "Folders") {
        Some(1) => Layout::OriginalPaths,
        Some(2) => Layout::Flat,
        _ => Layout::ByType,
    }
}

pub fn save_layout(layout: Layout) {
    registry::write_number(KEY, "Folders", Layout::ALL.iter().position(|l| *l == layout).unwrap_or(0) as u32);
}

/// Every disk of this PC, the one with Windows last: it is the least likely one, and the hardest.
pub fn disks() -> Vec<DeviceInfo> {
    let mut disks = device::list_devices();
    disks.sort_by_key(|d| (d.is_system, !d.removable));
    disks
}

pub fn is_image(device: &DeviceInfo) -> bool {
    device.kind == DeviceKind::ImageFile
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beginning() {
        let read = |words: &str| Begin::read(words.split(' ').map(String::from));
        let begin =
            Begin { disk: Some("PhysicalDrive2".into()), part: Some(3), quick: true, now: true, ..Default::default() };
        assert_eq!(read(&begin.arguments()), begin);
        assert_eq!(read("C:\\a.img").image, Some("C:\\a.img".into()));
    }

    #[test]
    fn layouts() {
        assert_eq!(
            Layout::ALL,
            [Layout::ByType, Layout::OriginalPaths, Layout::Flat],
            "their numbers are in the registry"
        );
    }
}
