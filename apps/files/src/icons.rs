//! Windows' icons and preview pictures, loaded on other threads and kept on the graphics card.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};

use fast_common::canvas::{Canvas, Image};
use fast_common::shell::{Pixels, bitmap_pixels, icon_pixels};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{DeleteObject, HGDIOBJ};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Controls::IImageList;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::DestroyIcon;
use windows::core::HSTRING;

use crate::archive::INSIDE;
use crate::listing::{IN_THE_CLOUD, Item};

/// Only the icon of its kind: Windows can't look into the file, or would have to download it.
const NOT_HERE: u32 = IN_THE_CLOUD | INSIDE;

/// Preview pictures kept. A screen shows about a hundred.
const KEEP: usize = 800;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    /// The icon of all files with this extension; `large` for the picture view.
    Kind { extension: String, folder: bool, large: bool },
    /// One file's own: a preview, or the icon of a program. The time tells a changed file from its old self.
    Own { path: PathBuf, modified: u64, side: u32 },
}

impl Key {
    pub fn small(item: &Item) -> Key {
        let extension = item.extension();
        let own = matches!(extension.as_str(), "exe" | "lnk" | "ico" | "url" | "scr" | "cur");
        if own && item.attributes & NOT_HERE == 0 {
            Key::Own { path: item.path(), modified: item.modified, side: 32 }
        } else {
            Key::Kind { extension, folder: item.folder, large: false }
        }
    }

    pub fn large(item: &Item, side: u32) -> Key {
        let extension = item.extension();
        if item.folder || item.attributes & NOT_HERE != 0 || plain(&extension) {
            Key::Kind { extension, folder: item.folder, large: true }
        } else {
            Key::Own { path: item.path(), modified: item.modified, side }
        }
    }
}

/// Files that all look the same: asking Windows about each of them takes long and gives nothing.
fn plain(extension: &str) -> bool {
    const PLAIN: &[&str] = &[
        "7z", "bak", "bat", "bin", "bz2", "c", "cab", "cat", "cfg", "cmd", "conf", "cpp", "cs", "css", "csv", "dat",
        "db", "dll", "gz", "h", "hpp", "htm", "html", "inf", "ini", "java", "js", "json", "lib", "log", "map", "md",
        "mui", "nls", "o", "obj", "pdb", "ps1", "py", "rar", "rs", "sh", "sql", "sys", "tar", "tmp", "toml", "txt",
        "xml", "xz", "yaml", "yml", "zip", "zst",
    ];
    extension.is_empty() || PLAIN.binary_search(&extension).is_ok()
}

type Queue = Arc<(Mutex<Vec<Key>>, Condvar)>;

pub struct Icons {
    queue: Queue,
    /// None: asked for, or there is none.
    ready: RefCell<HashMap<Key, (Option<Image>, u64)>>,
    /// Counts drawings, to know what was not seen for long.
    pub frame: u64,
}

impl Icons {
    pub fn new(loaded: impl Fn(Key, Option<Pixels>) + Send + Clone + 'static) -> Self {
        let queue = Queue::default();
        for _ in 0..3 {
            let (queue, loaded) = (queue.clone(), loaded.clone());
            std::thread::spawn(move || {
                let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                loop {
                    let mut waiting = queue.0.lock().unwrap();
                    // the newest first: that is what is on screen now
                    let key = loop {
                        match waiting.pop() {
                            Some(key) => break key,
                            None => waiting = queue.1.wait(waiting).unwrap(),
                        }
                    };
                    drop(waiting);
                    let pixels = load(&key);
                    loaded(key, pixels);
                }
            });
        }
        Icons { queue, ready: Default::default(), frame: 0 }
    }

    /// The picture, if it is there; asks for it otherwise.
    pub fn get(&self, key: Key) -> Option<Image> {
        let mut ready = self.ready.borrow_mut();
        if let Some((image, seen)) = ready.get_mut(&key) {
            *seen = self.frame;
            return image.clone();
        }
        ready.insert(key.clone(), (None, self.frame));
        self.queue.0.lock().unwrap().push(key);
        self.queue.1.notify_one();
        None
    }

    pub fn loaded(&self, canvas: &Canvas, key: Key, pixels: Option<Pixels>) {
        let image = pixels.and_then(|(w, h, data)| canvas.image(w, h, &data).ok());
        let mut ready = self.ready.borrow_mut();
        ready.insert(key, (image, self.frame));
        if ready.len() > KEEP {
            let mut seen: Vec<u64> = ready.values().map(|v| v.1).collect();
            let (_, middle, _) = seen.select_nth_unstable(KEEP / 2);
            let oldest = (*middle).min(self.frame.saturating_sub(1));
            ready.retain(|key, v| v.1 > oldest || matches!(key, Key::Kind { .. }));
        }
    }

    /// After drawing: what was scrolled past before its turn came is not needed anymore.
    pub fn forget_unseen(&self) {
        let mut ready = self.ready.borrow_mut();
        self.queue.0.lock().unwrap().retain(|key| {
            let seen = ready.get(key).is_some_and(|v| v.1 == self.frame);
            if !seen {
                ready.remove(key);
            }
            seen
        });
    }

    /// Another folder: what is still waiting is not needed anymore.
    pub fn forget_waiting(&self) {
        let waiting = std::mem::take(&mut *self.queue.0.lock().unwrap());
        let mut ready = self.ready.borrow_mut();
        waiting.iter().for_each(|key| drop(ready.remove(key)));
    }
}

fn load(key: &Key) -> Option<Pixels> {
    match key {
        Key::Kind { extension, folder, large } => unsafe {
            // Windows' list of icons is one for the whole program, and now and then gives none to two at once
            static TURN: Mutex<()> = Mutex::new(());
            let _turn = TURN.lock();
            let name = if *folder { "folder".into() } else { format!("x.{extension}") };
            let attributes = if *folder { FILE_ATTRIBUTE_DIRECTORY } else { FILE_ATTRIBUTE_NORMAL };
            let mut info = SHFILEINFOW::default();
            let size = size_of::<SHFILEINFOW>() as u32;
            // only asks what the extension's icon is: the file does not have to exist
            let flags = SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES;
            (SHGetFileInfoW(&HSTRING::from(name), attributes, Some(&mut info), size, flags) != 0).then_some(())?;
            let list: IImageList = SHGetImageList(if *large { SHIL_JUMBO } else { SHIL_EXTRALARGE } as i32).ok()?;
            let icon = list.GetIcon(info.iIcon, 1).ok()?; // 1: with its transparent parts
            let pixels = icon_pixels(icon);
            let _ = DestroyIcon(icon);
            pixels
        },
        Key::Own { path, side, .. } => unsafe {
            let item: IShellItemImageFactory =
                SHCreateItemFromParsingName(&HSTRING::from(path.as_path()), None).ok()?;
            let size = SIZE { cx: *side as i32, cy: *side as i32 };
            let bitmap = item.GetImage(size, SIIGBF_RESIZETOFIT).ok()?;
            let pixels = bitmap_pixels(bitmap);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            pixels
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_files() {
        assert!(["", "7z", "dll", "txt", "zst"].iter().all(|e| plain(e)));
        assert!(["exe", "jpg", "ts", "mp4", "pdf"].iter().all(|e| !plain(e)));
    }

    #[test]
    fn many_at_once() {
        let load_some = |i: usize| {
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let extension = ["txt", "png", "exe", "zip"][i % 4].to_string();
            (0..20).all(|_| load(&Key::Kind { extension: extension.clone(), folder: i == 5, large: false }).is_some())
        };
        std::thread::scope(|s| {
            let threads: Vec<_> = (0..8).map(|i| s.spawn(move || load_some(i))).collect();
            assert!(threads.into_iter().all(|t| t.join().unwrap()));
        });
    }

    #[test]
    fn windows_has_icons() {
        for (extension, folder, large) in [("", true, false), ("", true, true), ("txt", false, false)] {
            let key = Key::Kind { extension: extension.into(), folder, large };
            let (w, h, data) = load(&key).unwrap();
            assert!(w >= 32 && h >= 32 && data.iter().any(|b| *b != 0), "{key:?}");
        }
        let path = std::env::current_exe().unwrap();
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        assert!(load(&Key::Own { path, modified: 0, side: 64 }).is_some());
    }
}
