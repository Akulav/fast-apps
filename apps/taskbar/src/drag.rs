//! An icon that hangs on the mouse while it is dragged: above everything, and no click ends on it.

use fast_common::shell::Pixels;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

pub struct Ghost {
    window: HWND,
    half: (i32, i32),
}

/// Where on the screen the mouse is, from what a window is told about it.
pub fn mouse(window: HWND, l: LPARAM) -> POINT {
    let mut at = POINT { x: l.0 as i16 as i32, y: (l.0 >> 16) as i16 as i32 };
    let _ = unsafe { ClientToScreen(window, &mut at) };
    at
}

impl Ghost {
    pub fn new((w, h, bgra): &Pixels, at: POINT) -> Option<Ghost> {
        let (w, h) = (*w as i32, *h as i32);
        if !(1..=1024).contains(&w) || !(1..=1024).contains(&h) || bgra.len() != w as usize * h as usize * 4 {
            return None;
        }
        let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        unsafe {
            let window =
                CreateWindowExW(style, w!("Static"), None, WS_POPUP, 0, 0, 0, 0, None, None, None, None).ok()?;
            let ghost = Ghost { window, half: (w / 2, h / 2) };
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // from the top
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            if !bits.is_null() {
                std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits.cast::<u8>(), bgra.len()); // as large as that, see above
            }
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, bitmap.into());
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: 235,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            let (place, size) = (POINT { x: at.x - w / 2, y: at.y - h / 2 }, SIZE { cx: w, cy: h });
            let (from, none) = (POINT::default(), COLORREF(0));
            let shown = UpdateLayeredWindow(
                window,
                None,
                Some(&place),
                Some(&size),
                Some(dc),
                Some(&from),
                none,
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
            let _ = DeleteObject(bitmap.into());
            shown.ok()?;
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
            Some(ghost)
        }
    }

    pub fn follow(&self, at: POINT) {
        let flags = SWP_NOSIZE | SWP_NOACTIVATE;
        let (x, y) = (at.x - self.half.0, at.y - self.half.1);
        let _ = unsafe { SetWindowPos(self.window, Some(HWND_TOPMOST), x, y, 0, 0, flags) };
    }
}

impl Drop for Ghost {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.window) };
    }
}
