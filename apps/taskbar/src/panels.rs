//! Windows opens its panels for the network, the volume and the notifications on the main screen, whichever bar was
//! clicked. They are only windows: once one is open, it is moved to the screen of that bar.

use std::time::{Duration, Instant};

use fast_common::frost;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::watch::class_of;

/// How long Windows may take to open one.
const LONGEST: Duration = Duration::from_millis(2500);

/// The same distance from the lower right corner of another screen, and never beyond its edges.
fn moved(panel: RECT, from: RECT, to: RECT) -> POINT {
    let (w, h) = (panel.right - panel.left, panel.bottom - panel.top);
    POINT {
        x: (to.right - (from.right - panel.right) - w).clamp(to.left, (to.right - w).max(to.left)),
        y: (to.bottom - (from.bottom - panel.bottom) - h).clamp(to.top, (to.bottom - h).max(to.top)),
    }
}

/// Waits for the panel that was just asked for and brings it to the screen `bar` is on. `before` was in front until then.
pub fn bring(before: isize, bar: RECT) {
    std::thread::spawn(move || {
        let to = frost::screen(POINT { x: (bar.left + bar.right) / 2, y: (bar.top + bar.bottom) / 2 });
        let begin = Instant::now();
        while begin.elapsed() < LONGEST {
            let front = unsafe { GetForegroundWindow() };
            let is_panel = || matches!(&*class_of(front), "ControlCenterWindow" | "Windows.UI.Core.CoreWindow");
            if front.0 as isize != before && !front.is_invalid() && is_panel() {
                // on a screen with another scale it changes its size on the way, and has to be put right once more
                for _ in 0..3 {
                    if settle(front, to) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(30));
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}

/// True if it is there already.
fn settle(panel: HWND, to: RECT) -> bool {
    let mut area = RECT::default();
    if unsafe { GetWindowRect(panel, &mut area) }.is_err() {
        return true;
    }
    let middle = POINT { x: (area.left + area.right) / 2, y: (area.top + area.bottom) / 2 };
    let from = frost::screen(middle);
    // one that fills its screen is no panel
    if area.right - area.left >= from.right - from.left {
        return true;
    }
    let at = moved(area, from, to);
    if (at.x, at.y) == (area.left, area.top) {
        return true;
    }
    let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
    unsafe { SetWindowPos(panel, None, at.x, at.y, 0, 0, flags) }.is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_the_other_screen() {
        let screen = |left, top, w, h| RECT { left, top, right: left + w, bottom: top + h };
        let (main, left) = (screen(0, 0, 2560, 1440), screen(-2560, 6, 2560, 1440));
        let panel = RECT { left: 2080, top: 0, right: 2560, bottom: 1380 };
        let at = |from, to| (moved(panel, from, to).x, moved(panel, from, to).y);
        assert_eq!(at(main, left), (-480, 6));
        assert_eq!(at(main, main), (2080, 0), "it is there already");
        // it stays inside of a smaller one
        assert_eq!(at(main, screen(2560, 0, 1280, 720)), (3360, 0));
    }
}
