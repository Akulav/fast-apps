//! The colours behind every window, if the user wants it so: the wallpaper, as if seen through frosted glass. Otherwise
//! they are `canvas::light_pixels`, and nothing here is done. The glass is made once, when there is
//! another wallpaper, and as small as a stamp, so it takes neither time nor memory. It looks the same whether or not
//! Windows' own transparency is on.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, RwLock};
use std::time::UNIX_EPOCH;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::canvas::{linear, mix};
use crate::theme::Theme;
use crate::{pictures, registry, settings};

pub const SIZE: (usize, usize) = (96, 54);
const COUNT: usize = SIZE.0 * SIZE.1;
/// Where the last one is kept: a few kilobytes, so that a window has it in its first frame.
const KEY: &str = "Software\\Akulav\\Fast Apps";
const NAME: &str = "Frost";

/// Red, green and blue.
type Soft = Vec<[u8; 3]>;

static NOW: RwLock<Option<(u64, Arc<Soft>)>> = RwLock::new(None);
/// Goes up with each new one.
static TURN: AtomicU32 = AtomicU32::new(0);
static MAKING: AtomicBool = AtomicBool::new(false);
static WANTED: AtomicBool = AtomicBool::new(false);

pub fn turn() -> u32 {
    TURN.load(Relaxed)
}

fn wallpaper() -> String {
    let mut path = [0u16; 1024];
    let (size, to) = (path.len() as u32, Some(path.as_mut_ptr().cast()));
    let _ = unsafe { SystemParametersInfoW(SPI_GETDESKWALLPAPER, size, to, Default::default()) };
    let end = path.iter().position(|c| *c == 0).unwrap_or(0);
    String::from_utf16_lossy(&path[..end])
}

/// The colour of a desktop without a picture.
fn plain() -> [u8; 3] {
    let [r, g, b, _] = unsafe { GetSysColor(COLOR_DESKTOP) }.to_le_bytes();
    [r, g, b]
}

/// Changes whenever the wallpaper does.
fn mark(path: &str) -> u64 {
    let file = std::fs::metadata(path).ok();
    let time = file.as_ref().and_then(|f| f.modified().ok()?.duration_since(UNIX_EPOCH).ok());
    let mut hash = DefaultHasher::new();
    (2u8, path, time, file.map(|f| f.len()), plain()).hash(&mut hash);
    hash.finish()
}

fn kept() -> Option<(u64, Soft)> {
    let bytes = registry::read_bytes(KEY, NAME)?;
    let (mark, pixels) = bytes.split_first_chunk::<8>()?;
    let pixels = pixels.as_chunks::<3>().0;
    (pixels.len() == COUNT).then(|| (u64::from_le_bytes(*mark), pixels.to_vec()))
}

fn set(mark: u64, soft: Soft) {
    *NOW.write().unwrap() = Some((mark, Arc::new(soft)));
    TURN.fetch_add(1, Relaxed);
}

/// For the first window that needs it, and only once: without a wallpaper that can be read there is nothing to wait for.
pub fn first(window: HWND) {
    static ASKED: AtomicBool = AtomicBool::new(false);
    if !ASKED.swap(true, Relaxed) {
        look(window);
    }
}

/// Has the one that was made last at once, and looks on a thread of its own if the wallpaper is still the same. The window
/// is drawn again if it isn't.
pub fn look(window: HWND) {
    let wanted = settings::GLASS.on();
    if WANTED.swap(wanted, Relaxed) != wanted {
        TURN.fetch_add(1, Relaxed);
        let _ = unsafe { InvalidateRect(Some(window), None, false) };
    }
    if !wanted {
        // one that isn't seen takes no memory
        *NOW.write().unwrap() = None;
        return;
    }
    if NOW.read().unwrap().is_none()
        && let Some((mark, soft)) = kept()
    {
        set(mark, soft);
    }
    let window = window.0 as isize;
    std::thread::spawn(move || {
        if MAKING.swap(true, Relaxed) {
            return;
        }
        let path = wallpaper();
        let now = mark(&path);
        if NOW.read().unwrap().as_ref().is_none_or(|n| n.0 != now)
            && let Some(soft) = make(&path)
        {
            // another app may have been faster
            if kept().is_none_or(|k| k.0 != now) {
                let bytes: Vec<u8> = now.to_le_bytes().into_iter().chain(soft.iter().flatten().copied()).collect();
                registry::write_bytes(KEY, NAME, &bytes);
            }
            set(now, soft);
            let _ = unsafe { InvalidateRect(Some(HWND(window as _)), None, false) };
        }
        MAKING.store(false, Relaxed);
    });
}

fn make(path: &str) -> Option<Soft> {
    if path.is_empty() {
        return Some(vec![plain(); COUNT]);
    }
    // Windows has a small picture of it already, or makes one
    let (w, h, bgra) = unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let pixels = pictures::preview(path, 384);
        if com {
            CoUninitialize();
        }
        pixels?
    };
    let shape = unsafe { GetSystemMetrics(SM_CXSCREEN) as f32 / GetSystemMetrics(SM_CYSCREEN).max(1) as f32 };
    soften((w as usize, h as usize), &bgra, shape)
}

/// Makes a picture as small as that, cut to the shape of the screen, and blurs it until only its colours are left.
fn soften((w, h): (usize, usize), bgra: &[u8], shape: f32) -> Option<Soft> {
    if w == 0 || h == 0 || bgra.len() != w * h * 4 || !(0.1..10.0).contains(&shape) {
        return None;
    }
    // like Windows fills the screen: nothing empty, and what is too much is cut off on both sides
    let (wide, high) = (w as f32, h as f32);
    let (cw, ch) = if wide / high > shape { (high * shape, high) } else { (wide, wide / shape) };
    let (left, top) = ((wide - cw) / 2.0, (high - ch) / 2.0);
    let span = |at: usize, of: usize, from: f32, long: f32, end: usize| {
        let a = ((from + long * at as f32 / of as f32) as usize).min(end - 1);
        let b = ((from + long * (at + 1) as f32 / of as f32) as usize).clamp(a + 1, end);
        a..b
    };
    let mut soft = Vec::with_capacity(COUNT);
    for y in 0..SIZE.1 {
        for x in 0..SIZE.0 {
            let (mut sum, mut count) = ([0.0f32; 3], 0.0);
            for py in span(y, SIZE.1, top, ch, h) {
                for px in span(x, SIZE.0, left, cw, w) {
                    let p = &bgra[(py * w + px) * 4..][..3];
                    (sum[0], sum[1], sum[2]) = (sum[0] + p[2] as f32, sum[1] + p[1] as f32, sum[2] + p[0] as f32);
                    count += 1.0;
                }
            }
            soft.push(sum.map(|s| s / count));
        }
    }
    // three times a box is as good as a real blur
    for _ in 0..3 {
        soft = blur(&soft, (SIZE.0, SIZE.1), 1, SIZE.0);
        soft = blur(&soft, (SIZE.1, SIZE.0), SIZE.0, 1);
    }
    Some(soft.into_iter().map(|p| p.map(|v| v.round() as u8)).collect())
}

/// One direction: lines of `long`, whose parts are `step` from each other, and the lines `next`.
fn blur(pixels: &[[f32; 3]], (long, lines): (usize, usize), step: usize, next: usize) -> Vec<[f32; 3]> {
    const FAR: isize = 4;
    let mut out = vec![[0.0; 3]; pixels.len()];
    for line in 0..lines {
        for at in 0..long {
            let mut sum = [0.0; 3];
            for by in -FAR..=FAR {
                let from = (at as isize + by).clamp(0, long as isize - 1) as usize;
                let p = pixels[line * next + from * step];
                sum = [sum[0] + p[0], sum[1] + p[1], sum[2] + p[2]];
            }
            out[line * next + at * step] = sum.map(|s| s / (2 * FAR + 1) as f32);
        }
    }
    out
}

fn light([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * linear(r / 255.0) + 0.7152 * linear(g / 255.0) + 0.0722 * linear(b / 255.0)
}

/// How light it may be at most in the dark theme, and must be at least in the light one: all text stays readable.
const DARKEST: f32 = 0.014;
const LIGHTEST: f32 = 0.74;

/// The glass has the colour of the theme, and the wallpaper shines through.
fn tint(p: [f32; 3], t: &Theme) -> [f32; 3] {
    let behind = [16, 8, 0].map(|s| (t.background >> s & 255) as f32);
    let grey = 0.3 * p[0] + 0.59 * p[1] + 0.11 * p[2];
    // a blur takes the life out of colours: a little of it comes back
    let p = p.map(|v| (grey + (v - grey) * 1.6).clamp(0.0, 255.0));
    let through = if t.dark { 0.33 } else { 0.34 };
    let mut c: [f32; 3] = std::array::from_fn(|i| behind[i] + (p[i] - behind[i]) * through);
    // no colour is lost: it only gets darker, or paler
    for _ in 0..40 {
        if t.dark && light(c) > DARKEST {
            c = c.map(|v| v * 0.95);
        } else if !t.dark && light(c) < LIGHTEST {
            c = c.map(|v| v + (255.0 - v) * 0.07);
        } else {
            break;
        }
    }
    c
}

/// Red, green, blue and alpha, in finer steps than a screen has: none of them can be seen once it is stretched. None while
/// no wallpaper is known.
pub fn pixels(t: &Theme) -> Option<Vec<[u16; 4]>> {
    let soft = NOW.read().unwrap().as_ref().filter(|_| WANTED.load(Relaxed))?.1.clone();
    Some(tinted(&soft, t))
}

fn tinted(soft: &[[u8; 3]], t: &Theme) -> Vec<[u16; 4]> {
    let one = |p: &[u8; 3]| {
        let [r, g, b] = tint(p.map(|v| v as f32), t).map(|v| (v * 257.0).round() as u16);
        [r, g, b, u16::MAX]
    };
    soft.iter().map(one).collect()
}

/// The screen at a point.
pub fn screen(at: POINT) -> RECT {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let _ = unsafe { GetMonitorInfoW(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), &mut info) };
    info.rcMonitor
}

/// The one colour it has at a point of the screen, for what can't have more than one, such as a menu.
pub fn colour_at(t: &Theme, at: POINT) -> u32 {
    let now = NOW.read().unwrap().clone().filter(|_| WANTED.load(Relaxed));
    let Some((_, soft)) = now else { return t.surface };
    let screen = screen(at);
    let part = |at: i32, from: i32, to: i32, of: usize| {
        let part = (at - from) as f32 / (to - from).max(1) as f32;
        ((part * of as f32) as usize).min(of - 1)
    };
    let (x, y) = (part(at.x, screen.left, screen.right, SIZE.0), part(at.y, screen.top, screen.bottom, SIZE.1));
    let [r, g, b] = tint(soft[y * SIZE.0 + x].map(|v| v as f32), t).map(|v| v.round() as u32);
    // what lies over the rest is a little lighter
    mix(r << 16 | g << 8 | b, 0xffffff, if t.dark { 0.05 } else { 0.55 })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::theme::{DARK, LIGHT};

    /// What the worst wallpapers look like behind a window.
    pub fn worst(t: &Theme) -> Vec<u32> {
        let step = |i: usize| (i * 255 / 4) as u8;
        let soft: Vec<[u8; 3]> = (0..125).map(|i| [step(i / 25), step(i / 5 % 5), step(i % 5)]).collect();
        tinted(&soft, t).iter().map(|p| p[..3].iter().fold(0, |all, c| all << 8 | (*c >> 8) as u32)).collect()
    }

    #[test]
    fn only_colours_are_left() {
        // left half red, right half blue
        let (w, h) = (200, 100);
        let bgra: Vec<u8> =
            (0..w * h).flat_map(|i| if i % w < w / 2 { [0, 0, 255, 255] } else { [255, 0, 0, 255] }).collect();
        let soft = soften((w, h), &bgra, 16.0 / 9.0).unwrap();
        assert_eq!(soft.len(), COUNT);
        let (left, middle, right) = (soft[0], soft[SIZE.0 / 2], soft[SIZE.0 - 1]);
        assert!(left[0] > 250 && right[2] > 250, "{left:?} {right:?}");
        assert!((100..156).contains(&middle[0]) && (100..156).contains(&middle[2]), "{middle:?}");
        // no step anyone could see as an edge
        assert!(soft[..SIZE.0].windows(2).all(|p| p[0][0].abs_diff(p[1][0]) < 32));
        for (size, data, shape) in [((0, 5), 0, 1.0), ((5, 5), 99, 1.0), ((1, 1), 4, f32::NAN), ((1, 1), 4, 0.0)] {
            assert!(soften(size, &vec![0; data], shape).is_none());
        }
        // as small as one pixel, and much longer than wide
        assert!(soften((1, 1), &[9; 4], 1.8).is_some() && soften((3, 700), &vec![9; 8400], 1.8).is_some());
    }

    #[test]
    fn any_wallpaper_is_fine() {
        for t in [DARK, LIGHT] {
            let white = tint([255.0; 3], &t);
            let black = tint([0.0; 3], &t);
            assert!(if t.dark { light(white) <= DARKEST } else { light(black) >= LIGHTEST });
            // and it can still be seen which one it is
            let (red, blue) = (tint([255.0, 30.0, 30.0], &t), tint([30.0, 30.0, 255.0], &t));
            assert!(red[0] > red[2] + 12.0 && blue[2] > blue[0] + 12.0, "{red:?} {blue:?}");
        }
    }
}
