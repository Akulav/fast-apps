//! How far copying, moving and deleting are. Windows does the work and tells a `Reporter`, which stands in for its own
//! progress window; the cards in the corner of ours show it, with buttons to pause and to stop.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fast_common::shell::{self, Taskbar};
use fast_common::text;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::PropertiesSystem::*;
use windows::Win32::UI::Shell::*;
use windows::core::{Ref, Result};
use windows_core::implement;

use crate::archive;
use crate::ops::Op;
use crate::tab::name_of;

/// Shorter work shows nothing.
const SHORT: Duration = Duration::from_millis(400);
/// The window hears of news no more often than this.
const OFTEN: Duration = Duration::from_millis(100);

const RUN: u8 = 0;
const PAUSE: u8 = 1;
const STOP: u8 = 2;

type Tell = Box<dyn Fn() + Send + Sync>;

pub struct Transfer {
    /// "Copying holiday.jpg"
    pub title: String,
    /// Where to, for copying and moving.
    to: String,
    /// Work with an archive can be stopped, but not paused.
    pub can_pause: bool,
    wish: AtomicU8,
    over: AtomicBool,
    now: Mutex<Now>,
    tell: Tell,
}

/// So many of so many.
#[derive(Clone, Copy, Default)]
struct Part {
    done: u64,
    all: u64,
}

impl Part {
    fn share(self) -> Option<f32> {
        (self.all > 0).then(|| (self.done as f64 / self.all as f64).clamp(0.0, 1.0) as f32)
    }
}

struct Now {
    began: Instant,
    said: Option<Instant>,
    points: Part,
    bytes: Part,
    items: Part,
    /// The file it is at.
    file: String,
    speed: Speed,
}

/// Bytes in a second, evened out so that the number can be read.
struct Speed {
    since: Instant,
    from: u64,
    now: f64,
}

impl Speed {
    fn new(at: Instant, from: u64) -> Self {
        Speed { since: at, from, now: 0.0 }
    }

    fn hear(&mut self, at: Instant, done: u64) {
        let time = at.duration_since(self.since).as_secs_f64();
        if time < 0.5 {
            return;
        }
        let new = done.saturating_sub(self.from) as f64 / time;
        self.now = if self.now == 0.0 { new } else { self.now * 0.7 + new * 0.3 };
        (self.since, self.from) = (at, done);
    }
}

/// What a card says.
#[derive(Debug, PartialEq)]
pub struct Words {
    /// None as long as nobody knows.
    pub share: Option<f32>,
    pub where_to: String,
    pub done: String,
    pub left: String,
}

impl Transfer {
    fn with(title: String, to: String, can_pause: bool, tell: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        let began = Instant::now();
        let now = Now {
            began,
            said: None,
            points: Part::default(),
            bytes: Part::default(),
            items: Part::default(),
            file: String::new(),
            speed: Speed::new(began, 0),
        };
        Arc::new(Transfer {
            title,
            to,
            can_pause,
            wish: RUN.into(),
            over: false.into(),
            now: Mutex::new(now),
            tell: Box::new(tell),
        })
    }

    /// For what Windows does. None for what is done in a moment. `tell` is called when there is something new to show.
    pub fn of(op: &Op, tell: impl Fn() + Send + Sync + 'static) -> Option<Arc<Self>> {
        let (doing, files, to) = match op {
            Op::Copy { files, to } => ("Copying", files, Some(to)),
            Op::Move { files, to } => ("Moving", files, Some(to)),
            Op::Delete { files, .. } => ("Deleting", files, None),
            _ => return None,
        };
        Some(Self::with(title(doing, files), to.map(|t| name_of(t)).unwrap_or_default(), true, tell))
    }

    /// For taking a move back.
    pub fn back(files: &[PathBuf], tell: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Self::with(title("Moving back", files), String::new(), true, tell)
    }

    /// For work with an archive, which only says how many percent of it are done.
    pub fn archive(doing: &str, archive: Option<&Path>, tell: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        let title = archive.map_or_else(|| doing.into(), |a| format!("{doing} {}", name_of(a)));
        Self::with(title, String::new(), false, tell)
    }

    pub fn percent(&self, percent: u32) {
        self.hear(|now| now.points = Part { done: percent as u64, all: 100 });
    }

    fn hear(&self, news: impl FnOnce(&mut Now)) {
        let mut now = self.now.lock().unwrap();
        news(&mut now);
        let at = Instant::now();
        let bytes = now.bytes.done;
        now.speed.hear(at, bytes);
        if at.duration_since(now.began) < SHORT || now.said.is_some_and(|s| at.duration_since(s) < OFTEN) {
            return;
        }
        now.said = Some(at);
        drop(now);
        (self.tell)();
    }

    /// Is it long enough to be shown?
    pub fn shows(&self) -> bool {
        !self.over.load(Relaxed) && self.now.lock().unwrap().said.is_some()
    }

    pub fn finish(&self) {
        self.over.store(true, Relaxed);
    }

    pub fn is_over(&self) -> bool {
        self.over.load(Relaxed)
    }

    pub fn paused(&self) -> bool {
        self.wish.load(Relaxed) == PAUSE
    }

    /// Pauses, or goes on.
    pub fn pause(&self) {
        let _ = self.wish.compare_exchange(PAUSE, RUN, Relaxed, Relaxed).is_ok()
            || self.wish.compare_exchange(RUN, PAUSE, Relaxed, Relaxed).is_ok();
        // the time it stood still says nothing about how fast it is
        let mut now = self.now.lock().unwrap();
        now.speed = Speed::new(Instant::now(), now.bytes.done);
    }

    /// Keeps Windows waiting while it is paused. (Saying so with PDOPS_PAUSED makes it give up instead.)
    fn hold(&self) {
        while self.paused() {
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn stop(&self) {
        self.wish.store(STOP, Relaxed);
        if !self.can_pause {
            archive::stop_all();
        }
    }

    pub fn words(&self) -> Words {
        let now = self.now.lock().unwrap();
        let share = now.bytes.share().or(now.points.share()).or(now.items.share());
        let where_to = match (self.to.as_str(), now.file.as_str()) {
            ("", file) => file.into(),
            (to, "") => format!("to {to}"),
            (to, file) => format!("to {to}  ·  {file}"),
        };
        let done = if now.bytes.all > 0 {
            format!("{} of {}", text::size(now.bytes.done), text::size(now.bytes.all))
        } else if now.items.all > 0 {
            format!("{} of {}", text::count(now.items.done), text::count(now.items.all))
        } else {
            share.map_or("Getting ready…".into(), |s| format!("{:.0} %", s * 100.0))
        };
        let speed = now.speed.now;
        let left = match self.wish.load(Relaxed) {
            STOP => "Stopping…".into(),
            PAUSE => "Paused".into(),
            _ if speed < 1.0 || now.bytes.all == 0 => String::new(),
            _ => {
                let seconds = now.bytes.all.saturating_sub(now.bytes.done) as f64 / speed;
                format!("{}/s  ·  {}", text::size(speed as u64), time_left(seconds))
            }
        };
        Words { share, where_to, done, left }
    }
}

fn title(doing: &str, files: &[PathBuf]) -> String {
    match files {
        [one] => format!("{doing} {}", name_of(one)),
        many => format!("{doing} {} items", text::count(many.len() as u64)),
    }
}

fn time_left(seconds: f64) -> String {
    match seconds {
        s if s < 5.0 => "a few seconds left".into(),
        s if s < 55.0 => format!("{:.0} seconds left", (s / 5.0).ceil() * 5.0),
        s if s < 90.0 => "a minute left".into(),
        s if s < 3570.0 => format!("{:.0} minutes left", s / 60.0),
        s if s < 360_000.0 => format!("{:.0} h {:.0} min left", (s / 3600.0).floor(), (s % 3600.0 / 60.0).floor()),
        _ => "a long time left".into(),
    }
}

/// What Windows talks to instead of its own progress window. Its questions still come from Windows.
#[implement(IOperationsProgressDialog, Agile = false)]
pub struct Reporter(pub Arc<Transfer>);

impl IOperationsProgressDialog_Impl for Reporter_Impl {
    fn StartProgressDialog(&self, _: HWND, _: u32) -> Result<()> {
        Ok(())
    }
    fn StopProgressDialog(&self) -> Result<()> {
        Ok(())
    }
    fn SetOperation(&self, _: SPACTION) -> Result<()> {
        Ok(())
    }
    fn SetMode(&self, _: u32) -> Result<()> {
        Ok(())
    }
    fn UpdateProgress(&self, point: u64, points: u64, byte: u64, bytes: u64, item: u64, items: u64) -> Result<()> {
        self.0.hear(|now| {
            now.points = Part { done: point, all: points };
            now.bytes = Part { done: byte, all: bytes };
            now.items = Part { done: item, all: items };
        });
        self.0.hold();
        Ok(())
    }
    fn UpdateLocations(&self, _: Ref<IShellItem>, _: Ref<IShellItem>, item: Ref<IShellItem>) -> Result<()> {
        if let Some(item) = item.as_ref() {
            let name = unsafe { item.GetDisplayName(SIGDN_NORMALDISPLAY)? };
            let file = unsafe { name.to_string() }.unwrap_or_default();
            unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(name.0 as _)) };
            self.0.hear(|now| now.file = file);
        }
        Ok(())
    }
    fn ResetTimer(&self) -> Result<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> Result<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> Result<()> {
        Ok(())
    }
    fn GetMilliseconds(&self, elapsed: *mut u64, remaining: *mut u64) -> Result<()> {
        let time = self.0.now.lock().unwrap().began.elapsed().as_millis() as u64;
        unsafe {
            if let Some(elapsed) = elapsed.as_mut() {
                *elapsed = time;
            }
            if let Some(remaining) = remaining.as_mut() {
                *remaining = 0;
            }
        }
        Ok(())
    }
    fn GetOperationStatus(&self) -> Result<PDOPSTATUS> {
        self.0.hold();
        Ok(if self.0.wish.load(Relaxed) == STOP { PDOPS_CANCELLED } else { PDOPS_RUNNING })
    }
}

/// The bar on the window's button in the taskbar, for all of them together.
pub fn on_taskbar(hwnd: HWND, transfers: &[Arc<Transfer>]) {
    let shown: Vec<_> = transfers.iter().filter(|t| t.shows()).collect();
    let shares: Vec<f32> = shown.iter().filter_map(|t| t.words().share).collect();
    let share = shares.iter().sum::<f32>() / shares.len().max(1) as f32;
    let bar = match (shown.is_empty(), shares.is_empty()) {
        (true, _) => Taskbar::Nothing,
        _ if shown.iter().all(|t| t.paused()) => Taskbar::Paused(share),
        (_, true) => Taskbar::Busy,
        _ => Taskbar::Part(share),
    };
    shell::on_taskbar(hwnd, bar);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        let op = Op::Copy { files: vec!["C:\\a\\b.txt".into()], to: "D:\\c".into() };
        let t = Transfer::of(&op, || ()).unwrap();
        assert_eq!((t.title.as_str(), t.words().done.as_str()), ("Copying b.txt", "Getting ready…"));
        t.hear(|now| now.bytes = Part { done: 1 << 20, all: 4 << 20 });
        assert!(!t.shows(), "short work shows nothing");
        t.now.lock().unwrap().speed.now = 1024.0 * 1024.0;
        let words = t.words();
        assert_eq!((words.share, words.where_to.as_str()), (Some(0.25), "to c"));
        assert_eq!((words.done.as_str(), words.left.as_str()), ("1.0 MB of 4.0 MB", "1.0 MB/s  ·  a few seconds left"));
        t.pause();
        assert!(t.paused() && t.words().left == "Paused");
        t.pause();
        assert!(!t.paused());
        t.stop();
        t.pause(); // too late
        assert!(!t.paused() && t.words().left == "Stopping…");
        assert!(Transfer::of(&Op::Rename { file: "a".into(), name: "b".into() }, || ()).is_none());
        let many = Op::Delete { files: vec!["a".into(), "b".into()], forever: true };
        assert_eq!(Transfer::of(&many, || ()).unwrap().title, "Deleting 2 items");
    }

    #[test]
    fn times() {
        let all = [2.0, 31.0, 60.0, 600.0, 7300.0, 1e9].map(time_left);
        let right = [
            "a few seconds left",
            "35 seconds left",
            "a minute left",
            "10 minutes left",
            "2 h 1 min left",
            "a long time left",
        ];
        assert_eq!(all, right);
    }

    #[test]
    fn even_speed() {
        let start = Instant::now();
        let mut speed = Speed::new(start, 0);
        speed.hear(start + Duration::from_millis(100), 999);
        assert_eq!(speed.now, 0.0); // too soon to say
        speed.hear(start + Duration::from_secs(1), 1000);
        speed.hear(start + Duration::from_secs(2), 1000);
        assert_eq!(speed.now.round(), 700.0);
    }
}
