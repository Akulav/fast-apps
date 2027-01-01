//! The icons of programs and apps, loaded on a thread of their own and kept on the graphics card.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};

use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{DeleteObject, HGDIOBJ};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT,
};
use windows::core::HSTRING;

use crate::canvas::{Canvas, Image};
use crate::shell::{Pixels, bitmap_pixels};

/// Something Windows has an icon for (a path, or a name like `shell:AppsFolder\…`), and how large it should be.
pub type Key = (Arc<str>, u32);

/// More than any window shows. Beyond that it starts over.
const MOST: usize = 4000;

/// How many that have no icon are asked for twice: a folder full of them must not take long.
const AGAIN: usize = 20;

type Queue = Arc<(Mutex<Vec<Key>>, Condvar)>;

pub struct Pictures {
    queue: Queue,
    /// None: asked for, or there is none.
    ready: RefCell<HashMap<Key, Option<Image>>>,
}

impl Pictures {
    /// `loaded` is called on another thread: it should send what it gets to the window, for `Pictures::loaded`.
    pub fn new(threads: usize, loaded: impl Fn(Key, Option<Pixels>) + Send + Clone + 'static) -> Self {
        Self::with(threads, load, loaded)
    }

    /// What is in the files, where Windows can show that, and not their icons.
    pub fn previews(threads: usize, loaded: impl Fn(Key, Option<Pixels>) + Send + Clone + 'static) -> Self {
        Self::with(threads, preview, loaded)
    }

    fn with(
        threads: usize,
        load: fn(&str, u32) -> Option<Pixels>,
        loaded: impl Fn(Key, Option<Pixels>) + Send + Clone + 'static,
    ) -> Self {
        let queue = Queue::default();
        for _ in 0..threads {
            let (queue, loaded) = (queue.clone(), loaded.clone());
            std::thread::spawn(move || {
                let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                let mut failed: Vec<Key> = Vec::new();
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
                    let pixels = load(&key.0, key.1);
                    // Windows sometimes has none only because it is still busy, such as after the start: once more then
                    if pixels.is_none() && !failed.contains(&key) && failed.len() < AGAIN {
                        failed.push(key.clone());
                        std::thread::sleep(std::time::Duration::from_millis(60));
                        queue.0.lock().unwrap().insert(0, key);
                        continue;
                    }
                    loaded(key, pixels);
                }
            });
        }
        Pictures { queue, ready: Default::default() }
    }

    /// The picture, if it is there; asks for it otherwise.
    pub fn get(&self, name: &Arc<str>, side: u32) -> Option<Image> {
        let key = (name.clone(), side);
        let mut ready = self.ready.borrow_mut();
        if let Some(image) = ready.get(&key) {
            return image.clone();
        }
        // programs that are built, updated or unpacked again and again have a new path each time
        if ready.len() >= MOST {
            ready.clear();
        }
        ready.insert(key.clone(), None);
        self.queue.0.lock().unwrap().push(key);
        self.queue.1.notify_one();
        None
    }

    pub fn loaded(&self, canvas: &Canvas, key: Key, pixels: Option<Pixels>) {
        let image = pixels.and_then(|(w, h, data)| canvas.image(w, h, &data).ok());
        self.ready.borrow_mut().insert(key, image);
    }

    /// Nothing of it is needed any more, and nothing that waits.
    pub fn clear(&self) {
        self.queue.0.lock().unwrap().clear();
        self.ready.borrow_mut().clear();
    }

    /// Keeps only what is still needed.
    pub fn keep(&self, mut wanted: impl FnMut(&Key) -> bool) {
        self.ready.borrow_mut().retain(|key, _| wanted(key));
    }
}

/// The icon of a program, a file or an app. Needs COM.
pub fn load(name: &str, side: u32) -> Option<Pixels> {
    image(name, side, SIIGBF_ICONONLY)
}

/// What is in a picture, or the icon of anything else. Needs COM.
pub fn preview(name: &str, side: u32) -> Option<Pixels> {
    image(name, side, SIIGBF_RESIZETOFIT)
}

fn image(name: &str, side: u32, how: SIIGBF) -> Option<Pixels> {
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(name), None).ok()?;
        let bitmap = item.GetImage(SIZE { cx: side as i32, cy: side as i32 }, how).ok()?;
        let pixels = bitmap_pixels(bitmap);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        pixels
    }
}
