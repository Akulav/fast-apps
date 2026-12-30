//! The name that appears above an icon. Windows' own small window for it, so the bar needs no second one.

use std::cell::RefCell;

use windows::Win32::Foundation::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

thread_local!(static TIP: RefCell<Option<HWND>> = const { RefCell::new(None) });

fn info(owner: HWND, text: &HSTRING) -> TTTOOLINFOW {
    TTTOOLINFOW {
        cbSize: size_of::<TTTOOLINFOW>() as u32,
        uFlags: TTF_TRACK | TTF_ABSOLUTE,
        hwnd: owner,
        uId: 1,
        lpszText: PWSTR(text.as_ptr() as _),
        ..Default::default()
    }
}

fn tell(tip: HWND, message: u32, w: usize, info: &TTTOOLINFOW) {
    unsafe { SendMessageW(tip, message, Some(WPARAM(w)), Some(LPARAM(info as *const _ as isize))) };
}

fn make(owner: HWND, dark: bool) -> Option<HWND> {
    unsafe {
        // Windows knows such a window only once somebody asked for it
        let kinds = INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_BAR_CLASSES };
        let _ = InitCommonControlsEx(&kinds);
        let style = WS_POPUP | WINDOW_STYLE(TTS_NOPREFIX | TTS_ALWAYSTIP);
        let (extended, d) = (WS_EX_TOPMOST | WS_EX_TRANSPARENT, CW_USEDEFAULT);
        let made =
            CreateWindowExW(extended, w!("tooltips_class32"), None, style, d, d, d, d, Some(owner), None, None, None);
        let tip = made.ok()?;
        if dark {
            let _ = SetWindowTheme(tip, w!("DarkMode_Explorer"), PCWSTR::null());
        }
        tell(tip, TTM_ADDTOOLW, 0, &info(owner, &HSTRING::new()));
        Some(tip)
    }
}

/// Shows words above a point of the screen, in the middle over it. Only from `Cx::later`.
pub fn show(owner: HWND, words: &str, x: i32, y: i32, dark: bool) {
    let tip = TIP.with_borrow_mut(|t| {
        *t = t.or_else(|| make(owner, dark));
        *t
    });
    let Some(tip) = tip else { return };
    let words = HSTRING::from(words);
    let info = info(owner, &words);
    unsafe {
        tell(tip, TTM_UPDATETIPTEXTW, 0, &info);
        let place = |x: i32, y: i32| {
            let place = LPARAM((x as u16 as u32 | (y as u16 as u32) << 16) as isize);
            SendMessageW(tip, TTM_TRACKPOSITION, None, Some(place));
        };
        // only once it is there does it know how large it is
        place(x, y - 100);
        tell(tip, TTM_TRACKACTIVATE, 1, &info);
        let mut area = RECT::default();
        if GetWindowRect(tip, &mut area).is_ok() {
            place(x - (area.right - area.left) / 2, y - (area.bottom - area.top));
        }
    }
}

pub fn hide(owner: HWND) {
    if let Some(tip) = TIP.with_borrow(|t| *t) {
        tell(tip, TTM_TRACKACTIVATE, 0, &info(owner, &HSTRING::new()));
    }
}
