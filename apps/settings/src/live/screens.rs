//! The screens: size, speed, scale, which way is up, HDR, which one is the main one and what Win+P does. A picture that
//! can't be seen can't be changed back either: what may go wrong is only tried, until the user says that it can stay.

use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::{ERROR_SUCCESS, LUID, POINTL};
use windows::Win32::Graphics::Gdi::*;
use windows::core::{HSTRING, PCWSTR};

use super::{Done, Kind, Live, choices, is_ok, wide, with_now};

const GROUP: &str = "Screens";

struct Screen {
    /// `\\.\DISPLAY1`
    device: String,
    name: String,
    adapter: LUID,
    source: u32,
    target: u32,
}

/// All that show something now.
fn screens() -> Vec<Screen> {
    let (mut paths, mut modes) = (0, 0);
    unsafe {
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) != ERROR_SUCCESS {
            return Vec::new();
        }
        let mut all = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut rest = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        let (paths, modes) = (&mut paths, &mut modes);
        let done = QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, paths, all.as_mut_ptr(), modes, rest.as_mut_ptr(), None);
        if done != ERROR_SUCCESS {
            return Vec::new();
        }
        all.truncate(*paths as usize);
        let mut found: Vec<Screen> = Vec::new();
        for path in all {
            let (adapter, source, target) = (path.sourceInfo.adapterId, path.sourceInfo.id, path.targetInfo.id);
            let mut of = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            of.header = header(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, size_of_val(&of), adapter, source);
            let mut it = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            it.header =
                header(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, size_of_val(&it), path.targetInfo.adapterId, target);
            if DisplayConfigGetDeviceInfo(&mut of.header) != 0 {
                continue;
            }
            let _ = DisplayConfigGetDeviceInfo(&mut it.header);
            let (device, name) = (wide(&of.viewGdiDeviceName), wide(&it.monitorFriendlyDeviceName));
            // two that show the same are one here
            if !found.iter().any(|f| f.device == device) {
                found.push(Screen { device, name, adapter, source, target });
            }
        }
        // by their number: the order of the connections says nothing
        found.sort_by(|a, b| a.device.cmp(&b.device));
        for (at, screen) in found.iter_mut().enumerate() {
            let name = if screen.name.is_empty() { "Screen" } else { &screen.name };
            screen.name = format!("{}: {name}", at + 1);
        }
        found
    }
}

fn header(
    kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
    size: usize,
    adapter: LUID,
    id: u32,
) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: kind, size: size as u32, adapterId: adapter, id }
}

fn mode(device: &str, which: ENUM_DISPLAY_SETTINGS_MODE) -> Option<DEVMODEW> {
    let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
    unsafe { EnumDisplaySettingsW(&HSTRING::from(device), which, &mut mode) }.as_bool().then_some(mode)
}

fn modes(device: &str) -> Vec<DEVMODEW> {
    (0..5000).map_while(|n| mode(device, ENUM_DISPLAY_SETTINGS_MODE(n))).collect()
}

fn size(mode: &DEVMODEW) -> String {
    format!("{} × {}", mode.dmPelsWidth, mode.dmPelsHeight)
}

fn turned(mode: &DEVMODEW) -> i32 {
    unsafe { mode.Anonymous1.Anonymous2.dmDisplayOrientation.0 as i32 }
}

fn place(mode: &DEVMODEW) -> POINTL {
    unsafe { mode.Anonymous1.Anonymous2.dmPosition }
}

/// The scales there are. Windows counts from the one that it recommends for a screen.
const SCALES: [u32; 12] = [100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500];

/// Not in Windows' documentation, but what its own settings use for years.
#[repr(C)]
#[derive(Default)]
struct Scale {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    least: i32,
    now: i32,
    most: i32,
}
#[repr(C)]
#[derive(Default)]
struct NewScale {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    to: i32,
}

fn scale(screen: &Screen) -> Option<Scale> {
    let header = header(DISPLAYCONFIG_DEVICE_INFO_TYPE(-3), size_of::<Scale>(), screen.adapter, screen.source);
    let mut scale = Scale { header, ..Default::default() };
    (unsafe { DisplayConfigGetDeviceInfo(&mut scale.header) } == 0).then_some(())?;
    // where the recommended one stands in the list must fit to the rest
    let fine = (0..SCALES.len() as i32).contains(&-scale.least)
        && (scale.least..=scale.most).contains(&scale.now)
        && scale.most - scale.least < SCALES.len() as i32;
    fine.then_some(scale)
}

/// Can it do HDR, and is that on?
fn hdr(screen: &Screen) -> Option<bool> {
    let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO::default();
    let kind = DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO;
    info.header = header(kind, size_of_val(&info), screen.adapter, screen.target);
    (unsafe { DisplayConfigGetDeviceInfo(&mut info.header) } == 0).then_some(())?;
    let bits = unsafe { info.Anonymous.value };
    (bits & 1 != 0).then_some(bits & 2 != 0)
}

/// What Win+P is set to.
fn together() -> Option<i32> {
    let (mut paths, mut modes) = (0, 0);
    let mut now = DISPLAYCONFIG_TOPOLOGY_ID::default();
    unsafe {
        (GetDisplayConfigBufferSizes(QDC_DATABASE_CURRENT, &mut paths, &mut modes) == ERROR_SUCCESS).then_some(())?;
        let mut all = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut rest = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        let (paths, modes, now) = (&mut paths, &mut modes, Some(&raw mut now));
        let done = QueryDisplayConfig(QDC_DATABASE_CURRENT, paths, all.as_mut_ptr(), modes, rest.as_mut_ptr(), now);
        (done == ERROR_SUCCESS).then_some(())?;
    }
    Some(now.0)
}

pub fn list() -> Vec<Live> {
    let (mut all, screens) = (Vec::new(), screens());
    if let (Some(now), true) = (together(), screens.len() > 1) {
        let ways = choices([
            ("1", "Only the first"),
            ("2", "The same on all"),
            ("4", "Each its own"),
            ("8", "Only the second"),
        ]);
        let kind = with_now(ways, &now.to_string(), || "Something else".into());
        all.push(Live::new(
            "together",
            GROUP,
            "Several screens",
            "win p project duplicate extend multiple displays",
            kind,
        ));
        let main = screens
            .iter()
            .find(|s| mode(&s.device, ENUM_CURRENT_SETTINGS).is_some_and(|m| place(&m) == POINTL { x: 0, y: 0 }));
        if let Some(main) = main {
            let which = screens.iter().map(|s| (s.device.clone(), s.name.clone())).collect();
            let kind = Kind::Pick(which, main.device.clone());
            all.push(Live::new("main", GROUP, "The main screen", "primary display monitor", kind));
        }
    }
    for screen in &screens {
        let Some(now) = mode(&screen.device, ENUM_CURRENT_SETTINGS) else { continue };
        let known = modes(&screen.device);
        let mut add = |what: &str, name: &str, words: &str, kind: Kind| {
            let id = format!("{what} {}", screen.device);
            all.push(Live::new(id, GROUP, name, &format!("{words} monitor display"), kind).head(&screen.name));
        };
        let mut sizes: Vec<(u32, u32)> = known.iter().map(|m| (m.dmPelsWidth, m.dmPelsHeight)).collect();
        sizes.sort_by_key(|s| std::cmp::Reverse((s.0 as u64 * s.1 as u64, s.0)));
        sizes.dedup();
        let words = |(w, h): &(u32, u32)| (format!("{w} × {h}"), format!("{w} × {h}"));
        let kind = with_now(sizes.iter().map(words).collect(), &size(&now), || size(&now));
        add("size", "Resolution", "size of the picture pixels", kind);
        let same = |m: &&DEVMODEW| (m.dmPelsWidth, m.dmPelsHeight) == (now.dmPelsWidth, now.dmPelsHeight);
        let mut speeds: Vec<u32> = known.iter().filter(same).map(|m| m.dmDisplayFrequency).filter(|f| *f > 1).collect();
        speeds.sort_unstable_by_key(|s| std::cmp::Reverse(*s));
        speeds.dedup();
        let words = |f: &u32| (f.to_string(), format!("{f} Hz"));
        let speed = now.dmDisplayFrequency.to_string();
        let kind = with_now(speeds.iter().map(words).collect(), &speed, || format!("{speed} Hz"));
        add("speed", "Refresh rate", "pictures in a second hz hertz frequency smooth", kind);
        if let Some(scale) = scale(screen) {
            let words = |at: i32| {
                let percent = SCALES.get((at - scale.least) as usize)?;
                let best = if at == 0 { " (recommended)" } else { "" };
                Some((at.to_string(), format!("{percent} %{best}")))
            };
            let kind = Kind::Pick((scale.least..=scale.most).filter_map(words).collect(), scale.now.to_string());
            add("scale", "Scale", "how large everything is scaling dpi zoom text bigger", kind);
        }
        let ways = choices([("0", "As usual"), ("1", "Turned left"), ("2", "Upside down"), ("3", "Turned right")]);
        add(
            "turn",
            "Orientation",
            "orientation rotate rotation portrait landscape",
            Kind::Pick(ways, turned(&now).to_string()),
        );
        if let Some(on) = hdr(screen) {
            add("hdr", "HDR", "high dynamic range bright colours colors", Kind::Switch(on));
        }
    }
    all
}

/// For now only: after a restart, or with `undo`, it is as before.
fn try_out(device: &str, mode: &DEVMODEW) -> Done {
    let device = HSTRING::from(device);
    unsafe {
        let fits = ChangeDisplaySettingsExW(&device, Some(mode), None, CDS_TEST, None);
        if fits != DISP_CHANGE_SUCCESSFUL {
            return Err("The screen can’t do that.".into());
        }
        is_ok(ChangeDisplaySettingsExW(&device, Some(mode), None, CDS_TYPE(0), None) == DISP_CHANGE_SUCCESSFUL)
    }
}

/// The user can see it: it stays.
pub fn keep() {
    for screen in screens() {
        if let Some(mode) = mode(&screen.device, ENUM_CURRENT_SETTINGS) {
            let device = HSTRING::from(screen.device);
            unsafe { ChangeDisplaySettingsExW(&device, Some(&mode), None, CDS_UPDATEREGISTRY | CDS_NORESET, None) };
        }
    }
}

/// Everything as it was before it was tried out.
pub fn undo() {
    unsafe { ChangeDisplaySettingsExW(PCWSTR::null(), None, None, CDS_TYPE(0), None) };
}

/// The main one is where the corner of everything is: all others move with it.
fn make_main(device: &str) -> Done {
    let all: Vec<(String, DEVMODEW)> = screens()
        .into_iter()
        .filter_map(|s| Some((s.device.clone(), mode(&s.device, ENUM_CURRENT_SETTINGS)?)))
        .collect();
    let corner = all.iter().find(|a| a.0 == device).map(|a| place(&a.1)).ok_or("The screen is gone.")?;
    for (name, mut mode) in all {
        let (at, main) = (place(&mode), name == device);
        mode.Anonymous1.Anonymous2.dmPosition = POINTL { x: at.x - corner.x, y: at.y - corner.y };
        mode.dmFields = DM_POSITION;
        let flags = CDS_UPDATEREGISTRY | CDS_NORESET | if main { CDS_SET_PRIMARY } else { CDS_TYPE(0) };
        let done = unsafe { ChangeDisplaySettingsExW(&HSTRING::from(name), Some(&mode), None, flags, None) };
        is_ok(done == DISP_CHANGE_SUCCESSFUL)?;
    }
    undo(); // takes what was written down just now
    Ok(())
}

pub fn set(id: &str, value: &str) -> Done {
    let (what, device) = id.split_once(' ').unwrap_or((id, ""));
    match what {
        "together" => {
            let way = match value {
                "1" => SDC_TOPOLOGY_INTERNAL,
                "2" => SDC_TOPOLOGY_CLONE,
                "4" => SDC_TOPOLOGY_EXTEND,
                "8" => SDC_TOPOLOGY_EXTERNAL,
                _ => return Err("It can’t be set to this.".into()),
            };
            return is_ok(unsafe { SetDisplayConfig(None, None, way | SDC_APPLY) } == 0);
        }
        "main" => return make_main(value),
        _ => {}
    }
    let screen = screens().into_iter().find(|s| s.device == device).ok_or("The screen is gone.")?;
    let mut now = mode(device, ENUM_CURRENT_SETTINGS).ok_or("The screen is gone.")?;
    match what {
        "size" => {
            let known = modes(device);
            let fits = known.iter().filter(|m| size(m) == value);
            // the same speed if it can, otherwise the fastest
            let same = fits.clone().find(|m| m.dmDisplayFrequency == now.dmDisplayFrequency);
            let to = same.or_else(|| fits.max_by_key(|m| m.dmDisplayFrequency)).ok_or("The screen can’t do that.")?;
            (now.dmPelsWidth, now.dmPelsHeight) = (to.dmPelsWidth, to.dmPelsHeight);
            now.dmDisplayFrequency = to.dmDisplayFrequency;
            now.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
            try_out(device, &now)
        }
        "speed" => {
            now.dmDisplayFrequency = value.parse().map_err(|_| "It can’t be set to this.")?;
            now.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
            try_out(device, &now)
        }
        "turn" => {
            let to: i32 = value.parse().map_err(|_| "It can’t be set to this.")?;
            if (to - turned(&now)) % 2 != 0 {
                (now.dmPelsWidth, now.dmPelsHeight) = (now.dmPelsHeight, now.dmPelsWidth);
            }
            now.Anonymous1.Anonymous2.dmDisplayOrientation = DEVMODE_DISPLAY_ORIENTATION(to as _);
            now.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYORIENTATION;
            try_out(device, &now)
        }
        "scale" => {
            let to = value.parse().map_err(|_| "It can’t be set to this.")?;
            let mut new = NewScale { to, ..Default::default() };
            new.header =
                header(DISPLAYCONFIG_DEVICE_INFO_TYPE(-4), size_of::<NewScale>(), screen.adapter, screen.source);
            is_ok(unsafe { DisplayConfigSetDeviceInfo(&new.header) } == 0)
        }
        "hdr" => {
            let mut new = DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE::default();
            let kind = DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE;
            new.header = header(kind, size_of_val(&new), screen.adapter, screen.target);
            new.Anonymous.value = (value == "1") as u32;
            is_ok(unsafe { DisplayConfigSetDeviceInfo(&new.header) } == 0)
        }
        _ => Err("There is no such setting.".into()),
    }
}

/// Could the picture be gone after that?
pub fn is_risky(id: &str) -> bool {
    ["size ", "speed ", "turn "].iter().any(|r| id.strip_prefix("screens:").is_some_and(|i| i.starts_with(r)))
}
