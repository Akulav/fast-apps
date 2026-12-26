//! A look at a file before it is brought back. What comes from the disk can be broken in any way: only Rust code reads it,
//! and only so much of it.

use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, RwLock};

use fast_recovery::device::{DeviceId, SourceHandle, open_reader};
use fast_recovery::recover::read_prefix;
use fast_recovery::scan::{HitId, Session};

const LARGEST_PICTURE: u64 = 48 << 20;
const SIDE: u32 = 640;

pub enum Look {
    /// Width, height and pixels as the graphics card wants them.
    Picture(u32, u32, Vec<u8>),
    Text(String),
    /// Nothing to show, and why.
    Words(&'static str),
}

type Asked = (Arc<RwLock<Session>>, HitId);

/// Reads on a thread of its own, one file at a time and always the one asked for last.
pub struct Looker(Sender<Asked>);

impl Looker {
    pub fn new(tell: impl Fn(HitId, Look) + Send + 'static) -> Self {
        let (send, asked) = channel::<Asked>();
        std::thread::spawn(move || {
            let mut disk: Option<(DeviceId, SourceHandle)> = None;
            while let Ok(mut next) = asked.recv() {
                while let Ok(newer) = asked.try_recv() {
                    next = newer;
                }
                tell(next.1, look(&next.0, next.1, &mut disk));
            }
        });
        Looker(send)
    }

    pub fn ask(&self, session: &Arc<RwLock<Session>>, id: HitId) {
        let _ = self.0.send((session.clone(), id));
    }
}

fn look(session: &RwLock<Session>, id: HitId, disk: &mut Option<(DeviceId, SourceHandle)>) -> Look {
    let (device, hit, extra, extension) = {
        let session = session.read().unwrap();
        let Some(hit) = session.hits.get(id as usize).copied() else { return Look::Words("") };
        (session.source.device.clone(), hit, session.extra(&hit).cloned(), session.display_ext(&hit))
    };
    if disk.as_ref().is_none_or(|(open, _)| *open != device.id) {
        *disk = open_reader(&device).ok().map(|d| (device.id.clone(), d));
    }
    let Some((_, source)) = disk else { return Look::Words("The disk can’t be read right now.") };
    let picture = ["jpg", "jpeg", "png", "gif", "bmp", "tif", "tiff", "webp", "ico"].contains(&extension.as_str());
    let picture = picture && hit.len <= LARGEST_PICTURE;
    let most = if picture { hit.len as usize } else { 4096 };
    let Ok(bytes) = read_prefix(source, &hit, extra.as_ref(), most) else {
        return Look::Words("This place on the disk can’t be read.");
    };
    if !bytes.is_empty() && bytes.iter().all(|b| *b == 0) {
        return Look::Words("Only zeros are left here: the disk has cleared it.");
    }
    if picture {
        // a decoder that stumbles over broken data must not take the app along
        let shown = catch_unwind(AssertUnwindSafe(|| decode(&bytes))).ok().flatten();
        return shown.unwrap_or(Look::Words("The picture is damaged, or partly overwritten."));
    }
    let text = ["txt", "csv", "md", "json", "xml", "html", "htm", "log", "ini", "rtf", "eml", "svg"];
    if text.contains(&extension.as_str()) {
        let odd = bytes.iter().filter(|b| **b < 32 && !b"\t\r\n".contains(b)).count();
        return if odd * 20 > bytes.len() {
            Look::Words("This doesn’t look like text anymore.")
        } else {
            Look::Text(String::from_utf8_lossy(&bytes).trim_end_matches('\u{FFFD}').to_string())
        };
    }
    Look::Words("No preview for this kind of file.")
}

fn decode(bytes: &[u8]) -> Option<Look> {
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(16_384), Some(16_384));
    limits.max_alloc = Some(256 << 20);
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    reader.limits(limits);
    let Ok(picture) = reader.decode() else {
        // an icon can hold a PNG, which the decoder for icons only takes with transparency
        let start = bytes.windows(8).position(|b| b == b"\x89PNG\r\n\x1a\n")?;
        return if start > 0 && bytes.starts_with(&[0, 0, 1, 0]) { decode(&bytes[start..]) } else { None };
    };
    let small = if picture.width().max(picture.height()) > SIDE { picture.thumbnail(SIDE, SIDE) } else { picture };
    let small = small.to_rgba8();
    let mut pixels = small.to_vec();
    for p in pixels.as_chunks_mut::<4>().0 {
        let part = |c: u8| (c as u32 * p[3] as u32 / 255) as u8;
        *p = [part(p[2]), part(p[1]), part(p[0]), p[3]];
    }
    Some(Look::Picture(small.width(), small.height(), pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures() {
        let samples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../crates/recovery/tests/samples/");
        let read = |name: &str| std::fs::read(format!("{samples}{name}")).unwrap();
        for name in ["bmp.bmp", "gif.gif", "ico.ico", "jpeg.jpg", "png.png", "tiff.tif", "webp.webp"] {
            let Some(Look::Picture(width, height, pixels)) = decode(&read(name)) else { panic!("{name}") };
            assert_eq!(pixels.len() as u32, width * height * 4);
        }
        let bytes = read("bmp.bmp");
        assert!(decode(&bytes[..20]).is_none());
        assert!(decode(&[0; 100]).is_none());
    }
}
