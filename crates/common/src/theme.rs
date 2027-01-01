//! Light and dark. One choice for all Fast Apps; "System" follows Windows.

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, PostMessageW, RegisterWindowMessageW};
use windows::core::{BOOL, PCSTR, w};

use crate::registry::{self, SUITE};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    System,
    Light,
    Dark,
}

impl Choice {
    pub fn load() -> Self {
        // to look at a program in both without changing the user's choice
        match std::env::var("FAST_APPS_THEME").as_deref() {
            Ok("light") => return Choice::Light,
            Ok("dark") => return Choice::Dark,
            _ => {}
        }
        match registry::read_number(SUITE, "Theme") {
            Some(1) => Choice::Light,
            Some(2) => Choice::Dark,
            _ => Choice::System,
        }
    }

    /// Remembers the choice and tells every open Fast App.
    pub fn save(self) {
        registry::write_number(SUITE, "Theme", self as u32);
        let _ = unsafe { PostMessageW(Some(HWND_BROADCAST), changed_message(), WPARAM(0), LPARAM(0)) };
    }
}

/// The window message that says the choice was changed in one of the apps.
pub fn changed_message() -> u32 {
    static MESSAGE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("Akulav.FastApps.Theme")) })
}

/// Colours as 0xRRGGBB.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub dark: bool,
    /// Behind everything.
    pub background: u32,
    /// What lies over everything else. Cards are `Canvas::card`, which looks the same and lets the background through.
    pub surface: u32,
    /// Buttons, what the mouse is over, what is chosen.
    pub raised: u32,
    pub line: u32,
    pub text: u32,
    pub dim: u32,
    pub accent: u32,
    /// Text and symbols on the accent colour.
    pub on_accent: u32,
    pub good: u32,
    pub bad: u32,
    pub heart: u32,
}

/// A little colour to tell things apart at a glance: symbols and dots, never text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tint {
    Blue,
    Sky,
    Teal,
    Green,
    Yellow,
    Orange,
    Red,
    Pink,
    Violet,
    Grey,
}

impl Tint {
    /// Strong enough for a white symbol on it, in both themes.
    pub fn strong(self) -> u32 {
        match self {
            Tint::Blue => 0x0a7aff,
            Tint::Sky => 0x1f9fe0,
            Tint::Teal => 0x12a5a0,
            Tint::Green => 0x2fb454,
            Tint::Yellow => 0xe5a100,
            Tint::Orange => 0xf7821b,
            Tint::Red => 0xf24a41,
            Tint::Pink => 0xef4576,
            Tint::Violet => 0x8263f5,
            Tint::Grey => 0x7d7d8a,
        }
    }
}

pub const DARK: Theme = Theme {
    dark: true,
    background: 0x1c1b1f,
    surface: 0x2a292e,
    raised: 0x38373c,
    line: 0x3c3b40,
    text: 0xf5f4f6,
    dim: 0xbdbabf,
    accent: 0x60cdff,
    on_accent: 0x00131f,
    good: 0x3ecf8e,
    bad: 0xff6b6b,
    heart: 0xff5c7a,
};

pub const LIGHT: Theme = Theme {
    dark: false,
    background: 0xf3f1f3,
    surface: 0xfdfcfd,
    raised: 0xe4e1e4,
    line: 0xdbd8db,
    text: 0x1a191c,
    dim: 0x555257,
    accent: 0x0067c0,
    on_accent: 0xffffff,
    good: 0x0f7f50,
    bad: 0xc42b2b,
    heart: 0xe0345a,
};

impl Theme {
    pub fn tint(&self, tint: Tint) -> u32 {
        let (dark, light) = match tint {
            Tint::Blue => (0x6aa5ff, 0x2563d9),
            Tint::Sky => (0x4fc3f7, 0x0a76a8),
            Tint::Teal => (0x45cfc0, 0x0b7a70),
            Tint::Green => (0x4fd18b, 0x0f7f50),
            Tint::Yellow => (0xf4cc52, 0x946b00),
            Tint::Orange => (0xffab5c, 0xb75608),
            Tint::Red => (0xff7d7d, 0xc42b2b),
            Tint::Pink => (0xff86b3, 0xbf2f74),
            Tint::Violet => (0xb794ff, 0x7a45d6),
            Tint::Grey => (0xa0a0b2, 0x5a5869),
        };
        if self.dark { dark } else { light }
    }

    pub fn current() -> Theme {
        let dark = match Choice::load() {
            Choice::Dark => true,
            Choice::Light => false,
            Choice::System => {
                let key = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
                !registry::read_flag(key, "AppsUseLightTheme", true)
            }
        };
        if dark { DARK } else { LIGHT }
    }

    /// Colours the title bar (Windows 11), its buttons, and the menus.
    pub fn apply(&self, hwnd: HWND) {
        let dark = BOOL::from(self.dark);
        let b = self.background;
        let caption = (b & 0xff) << 16 | b & 0xff00 | b >> 16;
        unsafe {
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), 4);
            let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, (&raw const caption).cast(), 4);
        }
        self.apply_to_menus();
    }

    /// Windows draws right-click menus dark only for apps that ask through uxtheme's unnamed functions 135
    /// (SetPreferredAppMode) and 136 (FlushMenuThemes), there since Windows 10 1903. Explorer does the same.
    pub fn apply_to_menus(&self) {
        unsafe {
            let Ok(uxtheme) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
            let find = |number: usize| GetProcAddress(uxtheme, PCSTR(number as *const u8));
            if let (Some(mode), Some(flush)) = (find(135), find(136)) {
                let mode: extern "system" fn(i32) -> i32 = std::mem::transmute(mode);
                let flush: extern "system" fn() = std::mem::transmute(flush);
                mode(if self.dark { 2 } else { 3 }); // force dark, force light
                flush();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: u32, b: u32) -> f32 {
        let light = |rgb: u32| {
            let c = |shift: u32| crate::canvas::linear((rgb >> shift & 255) as f32 / 255.0);
            0.2126 * c(16) + 0.7152 * c(8) + 0.0722 * c(0) + 0.05
        };
        let (a, b) = (light(a), light(b));
        a.max(b) / a.min(b)
    }

    /// The contrast WCAG asks for in normal text.
    #[test]
    fn readable() {
        for t in [DARK, LIGHT] {
            for behind in [t.background, t.surface, t.raised] {
                assert!(contrast(t.text, behind) >= 7.0, "{t:?}");
                assert!(contrast(t.dim, behind) >= 4.5, "{:x} on {behind:x}: {}", t.dim, contrast(t.dim, behind));
            }
            // and where the light in the corners is brightest
            let lights = crate::canvas::light_pixels(&t).into_iter();
            let lights = lights.map(|p| p[..3].iter().fold(0, |all, c| all << 8 | (c >> 8) as u32));
            // and with any wallpaper behind it, on a card too
            let card = if t.dark { 0.055 } else { 0.66 };
            let frost = crate::frost::tests::worst(&t).into_iter();
            let (veil, share) = crate::canvas::veil(t.dark);
            let over = |c| [c, crate::canvas::mix(c, veil, share)];
            let frost = frost.flat_map(|c| [c, crate::canvas::mix(c, 0xffffff, card)]).flat_map(over);
            for behind in lights.chain(frost) {
                let (text, dim) = (contrast(t.text, behind), contrast(t.dim, behind));
                assert!(text >= 7.0 && dim >= 4.5, "on {behind:x}: {text} {dim}");
            }
            assert!(contrast(t.on_accent, t.accent) >= 4.5);
            for ink in [t.good, t.bad] {
                assert!(contrast(ink, t.surface) >= 4.5);
            }
            use Tint::*;
            for tint in [Blue, Sky, Teal, Green, Yellow, Orange, Red, Pink, Violet, Grey] {
                for behind in [t.background, t.surface, t.raised] {
                    assert!(contrast(t.tint(tint), behind) >= 3.0, "{tint:?} on {behind:x}"); // for symbols
                }
            }
        }
    }
}
