//! Background work: decoding pictures ahead of time, listing folders, playing animations. Results reach the window
//! as `Message`s, with a posted WM_WAKE to say there are some.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::decode::{self, Frames, Turn};
use crate::gpu::{Device, Texture};
use crate::hdr::Screen;
use crate::shell;

pub const WM_WAKE: u32 = WM_APP;

/// A picture ready to draw.
pub struct Picture {
    pub texture: Texture,
    /// At 100%. The texture can be smaller, see `full`.
    pub size: (f32, f32),
    /// With every pixel of the file. Otherwise as large as a screen needs it, which takes a fraction of the memory.
    pub full: bool,
    pub turn: Turn,
    pub animated: bool,
    pub hdr: bool,
    pub decode_time: Duration,
}

#[derive(Clone, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub modified: Option<SystemTime>,
}

pub enum Message {
    Loaded {
        path: PathBuf,
        result: Result<Picture, String>,
    },
    Listing {
        folder: PathBuf,
        files: Vec<Entry>,
    },
    Update(fast_common::update::State),
    Folders(fast_common::folders::Message),
    Details {
        path: PathBuf,
        rows: Vec<(&'static str, String)>,
    },
    Saved {
        original: PathBuf,
        result: Result<PathBuf, String>,
    },
    Copied {
        path: PathBuf,
        /// As a bitmap for the clipboard, if it can be read.
        picture: Option<Vec<u8>>,
    },
}

#[derive(Default)]
struct Queue {
    wanted: Vec<PathBuf>,
    /// What is of use at all: the current picture and those next to it.
    near: Vec<PathBuf>,
    /// Zoomed in: every pixel of this one is needed, before anything else.
    full: Option<PathBuf>,
    /// Being decoded, or decoded and not yet collected by the window.
    busy: Vec<PathBuf>,
}

pub struct Loader {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    pub device: Arc<OnceLock<Device>>,
    window: Arc<AtomicIsize>,
    send: Sender<Message>,
}

impl Loader {
    pub fn new(send: Sender<Message>, device: Arc<OnceLock<Device>>) -> Self {
        let loader = Loader { queue: Default::default(), device, window: Default::default(), send };
        // decoders use more threads themselves; three files at once keep up with a held arrow key, and each more takes
        // the memory of a whole picture
        for _ in 0..3 {
            let (queue, device, post) = (loader.queue.clone(), loader.device.clone(), loader.poster());
            std::thread::spawn(move || {
                loop {
                    let (path, full) = next(&queue);
                    if let Some(loaded) = load(path, full, &device, &queue.0) {
                        post(loaded);
                    }
                }
            });
        }
        loader
    }

    /// From now on messages also wake this window.
    pub fn attach(&self, hwnd: HWND) {
        self.window.store(hwnd.0 as isize, Ordering::SeqCst);
    }

    pub fn sender(&self) -> Sender<Message> {
        self.send.clone()
    }

    pub fn poster(&self) -> impl Fn(Message) + Send + use<> {
        let (send, window) = (self.send.clone(), self.window.clone());
        move |message| {
            let _ = send.send(message);
            let hwnd = window.load(Ordering::SeqCst);
            if hwnd != 0 {
                let _ = unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_WAKE, WPARAM(0), LPARAM(0)) };
            }
        }
    }

    /// Replaces what should be decoded next, most urgent first. What is not `near` any more is dropped.
    pub fn want(&self, paths: Vec<PathBuf>, near: Vec<PathBuf>) {
        let (queue, ready) = &*self.queue;
        let mut queue = queue.lock().unwrap();
        (queue.wanted, queue.near) = (paths, near);
        ready.notify_all();
    }

    /// The picture that is needed with every pixel, if any.
    pub fn want_full(&self, path: Option<&Path>) {
        let (queue, ready) = &*self.queue;
        let mut queue = queue.lock().unwrap();
        if queue.full.as_deref() != path {
            queue.full = path.map(Path::to_path_buf);
            ready.notify_all();
        }
    }

    /// The window has taken this result; the file may be decoded again.
    pub fn collected(&self, path: &Path) {
        self.queue.0.lock().unwrap().busy.retain(|p| p != path);
    }

    /// Lists the pictures of a folder, in Explorer's name order.
    pub fn list(&self, folder: PathBuf) {
        let post = self.poster();
        std::thread::spawn(move || {
            let files = list(&folder);
            post(Message::Listing { folder, files });
        });
    }

    /// Decodes once more, for the clipboard. `turned`: how far the user has turned it.
    pub fn copy(&self, path: PathBuf, turned: u8) {
        let post = self.poster();
        std::thread::spawn(move || {
            let decoded = decode::decode_file(&path, &|| Screen::SDR).ok();
            let picture = decoded.map(|d| shell::dib(&d, d.turn.then(turned)));
            post(Message::Copied { path, picture });
        });
    }

    pub fn play(&self, path: PathBuf) -> Player {
        let (send, frames) = sync_channel(3);
        let device = self.device.clone();
        std::thread::spawn(move || play(&path, &device, &send));
        Player { frames, due: Instant::now() }
    }
}

/// The next file to decode, and if every pixel of it is needed.
fn next(queue: &(Mutex<Queue>, Condvar)) -> (PathBuf, bool) {
    let (queue, ready) = queue;
    let mut queue = queue.lock().unwrap();
    loop {
        let Queue { wanted, full, busy, .. } = &mut *queue;
        if let Some(path) = full.take_if(|p| !busy.contains(p)) {
            busy.push(path.clone());
            return (path, true);
        }
        if let Some(i) = wanted.iter().position(|p| !busy.contains(p)) {
            let path = wanted.remove(i);
            busy.push(path.clone());
            return (path, false);
        }
        queue = ready.wait(queue).unwrap();
    }
}

/// `None` if the user has gone on meanwhile.
fn load(path: PathBuf, full: bool, device: &OnceLock<Device>, queue: &Mutex<Queue>) -> Option<Message> {
    let start = Instant::now();
    let mut smaller = false;
    let decoded = decode::decode_file(&path, &|| device.wait().screen()).map(|mut d| {
        // what was drawn for the screen, and what plays, has its size already
        if !full && !d.animated && d.size == (d.pixels.width as f32, d.pixels.height as f32) {
            d.pixels = d.pixels.shrunk(shell::largest_screen());
            smaller = d.size.0 != d.pixels.width as f32;
        }
        d
    });
    {
        let mut queue = queue.lock().unwrap();
        if !queue.near.contains(&path) {
            queue.busy.retain(|p| *p != path);
            return None;
        }
    }
    let result = decoded.and_then(|d| {
        let decode_time = start.elapsed();
        let texture = device.wait().upload(&d.pixels).map_err(|_| "The picture does not fit in graphics memory.")?;
        Ok(Picture {
            texture,
            size: d.size,
            full: !smaller,
            turn: d.turn,
            animated: d.animated,
            hdr: d.hdr,
            decode_time,
        })
    });
    Some(Message::Loaded { path, result })
}

fn list(folder: &Path) -> Vec<Entry> {
    let Ok(dir) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<Entry> = dir
        .flatten()
        .filter(|e| decode::is_picture(Path::new(&e.file_name())))
        .filter_map(|e| {
            let meta = e.metadata().ok()?; // comes with the listing on Windows: no extra disk access
            (!meta.is_dir()).then(|| Entry { path: e.path(), modified: meta.modified().ok() })
        })
        .collect();
    fast_common::shell::sort_by_name(&mut files, |f| f.path.file_name().unwrap_or_default());
    files
}

/// An animation being played: a thread stays a few frames ahead, so memory use does not depend on its length.
pub struct Player {
    frames: Receiver<(Texture, Duration)>,
    due: Instant,
}

impl Player {
    /// The frame to show now, if it is time for a new one, and how long to wait before asking again.
    pub fn poll(&mut self) -> (Option<Texture>, Duration) {
        let now = Instant::now();
        let mut current = None;
        while self.due <= now {
            match self.frames.try_recv() {
                Ok((texture, delay)) => {
                    current = Some(texture);
                    self.due += delay;
                }
                Err(_) => {
                    self.due = now; // the decoder is behind: carry on from here
                    return (current, Duration::from_millis(5));
                }
            }
        }
        (current, self.due - now)
    }
}

fn play(path: &Path, device: &OnceLock<Device>, send: &SyncSender<(Texture, Duration)>) {
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    let device = device.wait();
    loop {
        let Some(frames) = Frames::new(&bytes) else {
            return;
        };
        let mut any = false;
        for (pixels, delay) in frames {
            let Ok(texture) = device.upload(&pixels) else {
                return;
            };
            if send.send((texture, delay)).is_err() {
                return; // another picture is shown now
            }
            any = true;
        }
        if !any {
            return;
        }
    }
}
