//! How bright each screen is. Windows itself can't change that for a screen with a cable of its own, but nearly all of them
//! listen: what the buttons on the screen do goes over the cable too. Asking takes a moment, so it is a part of its own.

use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::core::BOOL;

use super::{Done, Live, is_ok, screens, wide, with_now};

const GROUP: &str = "Screens";

extern "system" fn note(monitor: HMONITOR, _: HDC, _: *mut RECT, all: LPARAM) -> BOOL {
    unsafe { (*(all.0 as *mut Vec<HMONITOR>)).push(monitor) };
    true.into()
}

/// Asks the screen with this name for something, over its cable. None if it doesn't listen.
fn ask<R>(device: &str, what: impl Fn(&PHYSICAL_MONITOR) -> Option<R>) -> Option<R> {
    let mut all: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(note), LPARAM(&raw mut all as isize));
        let named = |monitor: &HMONITOR| {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            GetMonitorInfoW(*monitor, &mut info.monitorInfo).as_bool() && wide(&info.szDevice) == device
        };
        let monitor = all.into_iter().find(named)?;
        let mut count = 0;
        GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count).ok()?;
        let mut found = vec![PHYSICAL_MONITOR::default(); count as usize];
        GetPhysicalMonitorsFromHMONITOR(monitor, &mut found).ok()?;
        let answer = found.iter().find_map(what);
        let _ = DestroyPhysicalMonitors(&found);
        answer
    }
}

/// The least, what it is now, and the most.
fn read(screen: &PHYSICAL_MONITOR) -> Option<(u32, u32, u32)> {
    let (mut least, mut now, mut most) = (0, 0, 0);
    // a screen may be busy with the last question
    let asked = (0..3).any(|time| {
        std::thread::sleep(std::time::Duration::from_millis(time * 60));
        unsafe { GetMonitorBrightness(screen.hPhysicalMonitor, &mut least, &mut now, &mut most) != 0 }
    });
    (asked && least < most && (least..=most).contains(&now)).then_some((least, now, most))
}

fn percent((least, now, most): (u32, u32, u32)) -> u32 {
    ((now - least) as f32 * 100.0 / (most - least) as f32).round() as u32
}

pub fn list() -> Vec<Live> {
    let one = |(device, name): (String, String)| {
        let now = percent(ask(&device, read)?).to_string();
        let steps = (0..=10).rev().map(|s| ((s * 10).to_string(), format!("{} %", s * 10))).collect();
        let kind = with_now(steps, &now, || format!("{now} %"));
        let words = "bright dark light backlight dim monitor display ddc";
        Some(Live::new(format!("bright {device}"), GROUP, "Brightness", words, kind).head(name).free())
    };
    screens::names().into_iter().filter_map(one).collect()
}

/// A screen counts in steps of its own.
pub fn near(now: &str, wanted: &str) -> bool {
    matches!((now.parse::<u32>(), wanted.parse::<u32>()), (Ok(a), Ok(b)) if a.abs_diff(b) <= 1)
}

pub fn set(id: &str, value: &str) -> Done {
    let device = id.strip_prefix("bright ").ok_or("There is no such setting.")?;
    let to = value.parse::<u32>().ok().filter(|v| *v <= 100).ok_or("It can’t be set to this.")?;
    let change = |screen: &PHYSICAL_MONITOR| {
        let (least, _, most) = read(screen)?;
        let to = least + ((most - least) as f32 * to as f32 / 100.0).round() as u32;
        Some(unsafe { SetMonitorBrightness(screen.hPhysicalMonitor, to) } != 0)
    };
    is_ok(ask(device, change).ok_or("The screen does not answer.")?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_of_a_screen() {
        assert_eq!((percent((0, 30, 100)), percent((10, 10, 60)), percent((0, 255, 255))), (30, 0, 100));
        assert!(near("49", "50") && !near("40", "50") && !near("", "50"));
        assert!(set("bright x", "101").is_err() && set("x", "1").is_err());
    }
}
