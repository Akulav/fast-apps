//! What runs beside the window: looking at files, erasing, and the list of drives.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fast_common::window::Poster;
use fast_common::{shell, text};
use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};

use crate::erase::{self, Failure, Guard};
use crate::write::{Passes, Progress};
use crate::{Message, disk, space};

/// A file or folder on the list.
#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub folder: bool,
    pub link: bool,
    pub files: u64,
    pub bytes: u64,
    /// How much in it can't even be looked at.
    pub closed: u64,
}

impl Entry {
    /// Is this the other one, or in it?
    pub fn within(&self, other: &Entry) -> bool {
        let small = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
        small(&self.path).starts_with(small(&other.path))
    }
}

#[derive(Default)]
pub struct Added {
    /// Chosen in a dialog and not looked at yet.
    pub asked: Option<PathBuf>,
    pub entries: Vec<Entry>,
    pub refused: Vec<Failure>,
}

impl Added {
    pub fn asked(path: PathBuf) -> Self {
        Added { asked: Some(path), ..Default::default() }
    }
}

/// Counts what is in these files and folders, and refuses those that must stay.
pub fn look(paths: &[PathBuf]) -> Added {
    let mut added = Added::default();
    let (guard, progress) = (Guard::new(), Progress::default());
    for path in paths {
        match erase::allowed(&guard, path) {
            Ok(path) => {
                let found = erase::find_in(path.clone(), &progress);
                added.entries.push(Entry {
                    folder: path.is_dir(),
                    link: path.is_symlink(),
                    path,
                    files: found.files.len() as u64,
                    bytes: found.bytes,
                    closed: found.failures.len() as u64,
                });
            }
            Err(refused) => added.refused.push(refused),
        }
    }
    added
}

#[derive(Clone, Debug)]
pub struct Drive {
    pub about: shell::Drive,
    pub system: String,
    pub turns: bool,
    /// Windows runs from it.
    pub windows: bool,
}

impl Drive {
    /// "Photos (D:)"
    pub fn name(&self) -> String {
        format!("{} ({})", self.about.label, self.about.path.to_string_lossy().trim_end_matches('\\'))
    }
}

/// The drives of this PC that can be written to.
pub fn drives() -> Vec<Drive> {
    let ours = shell::drives().into_iter().filter(|d| disk::writable(&d.path));
    let about = |about: shell::Drive| Drive {
        system: disk::system(&about.path),
        turns: disk::turns(&about.path),
        windows: disk::has_windows(&about.path),
        about,
    };
    ours.map(about).collect()
}

/// What the window shows while it runs.
pub struct Job {
    pub title: String,
    pub files: bool,
    pub progress: Arc<Progress>,
    pub start: Instant,
}

impl Job {
    /// None until that is known.
    pub fn part(&self) -> Option<f32> {
        let all = self.progress.all.load(Relaxed);
        (all > 0).then(|| (self.progress.done.load(Relaxed) as f64 / all as f64).min(1.0) as f32)
    }
}

/// How it went.
pub struct Report {
    pub files: bool,
    pub good: bool,
    pub title: String,
    pub words: String,
    pub failures: Vec<Failure>,
}

/// The work that is going on, for when the window is closed.
static CURRENT: Mutex<Option<(Arc<Progress>, Arc<AtomicBool>)>> = Mutex::new(None);

/// The window is gone: stops, and waits until the free space was given back. If that takes too long, the next start does it.
pub fn end() {
    let Some((progress, ended)) = CURRENT.lock().unwrap().take() else { return };
    progress.stop();
    let start = Instant::now();
    while !ended.load(Relaxed) && start.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn run(
    poster: &Poster<Message>,
    title: String,
    files: bool,
    work: impl FnOnce(&Progress) -> Report + Send + 'static,
) -> Job {
    let (progress, ended) = (Arc::new(Progress::default()), Arc::new(AtomicBool::new(false)));
    *CURRENT.lock().unwrap() = Some((progress.clone(), ended.clone()));
    let inner = progress.clone();
    poster.run(move || {
        // the PC doesn't go to sleep meanwhile; it may once this thread is over
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        let report = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&inner)));
        ended.store(true, Relaxed);
        Message::Finished(report.unwrap_or_else(|_| Report {
            files,
            good: false,
            title: "Something went wrong".into(),
            words: "It ended before it was done. What it had not reached yet is still there.".into(),
            failures: Vec::new(),
        }))
    });
    Job { title, files, progress, start: Instant::now() }
}

pub fn erase(poster: &Poster<Message>, paths: Vec<PathBuf>, passes: Passes, check: bool) -> Job {
    run(poster, "Erasing".into(), true, move |progress| {
        progress.say("Looking at the files", "");
        let found = erase::find(&paths, progress);
        report(erase::erase(found, passes, check, progress))
    })
}

fn report(done: erase::Outcome) -> Report {
    let mut words = match (done.files, done.folders) {
        (0, 0) => "No file was erased.".to_string(),
        (0, folders) => format!("{} removed.", text::plural(folders, "folder")),
        (files, 0) => format!("{}, {}, overwritten and deleted.", text::plural(files, "file"), text::size(done.bytes)),
        (files, folders) => format!(
            "{} in {}, {}, overwritten and deleted.",
            text::plural(files, "file"),
            text::plural(folders, "folder"),
            text::size(done.bytes)
        ),
    };
    if done.stopped {
        words += " A file that was being overwritten when you stopped is still there, but damaged.";
    }
    if done.compressed > 0 {
        words += &format!(
            " Windows had compressed {} of them and writes such files to a new place: overwrite the free space, too.",
            text::count(done.compressed)
        );
    }
    let failed = done.failures.len() as u64;
    if failed > 0 {
        words += &format!(" {} could not be erased:", text::plural(failed, "item"));
    }
    let title = match (done.stopped, failed) {
        (true, _) => "Stopped",
        (_, 0) => "Erased",
        _ if done.files + done.folders == 0 => "Not erased",
        _ => "Not everything was erased",
    };
    let good = !done.stopped && failed == 0;
    Report { files: true, good, title: title.into(), words, failures: done.failures }
}

pub fn wipe(poster: &Poster<Message>, drive: Drive, passes: Passes) -> Job {
    let name = drive.name();
    run(poster, format!("Overwriting the free space of {name}"), false, move |progress| {
        let (good, title, words) = match space::wipe(&drive.about.path, passes, None, progress) {
            Ok(done) if done.stopped => (
                false,
                "Stopped",
                format!("Not all of the free space of {name} was overwritten. The space is free again."),
            ),
            Ok(done) => {
                let mut words = format!("{} on {name} were overwritten and are free again.", text::size(done.bytes));
                let missed = done.left > 16 << 20;
                if missed {
                    words += &format!(" {} could not be filled.", text::size(done.left));
                }
                (!missed, if missed { "Almost all of it" } else { "The free space is clean" }, words)
            }
            Err(e) => (false, "The free space was not cleaned", e.to_string()),
        };
        Report { files: false, good, title: title.into(), words, failures: Vec::new() }
    })
}
