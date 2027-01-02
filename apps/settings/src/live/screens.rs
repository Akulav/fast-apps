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

/// How the screens stand now, as Windows' own settings see it: a list of connections, and the sizes and places for them.
struct Plan {
    paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    modes: Vec<DISPLAYCONFIG_MODE_INFO>,
    /// What `SetDisplayConfig` has to know about how it was asked for.
    way: SET_DISPLAY_CONFIG_FLAGS,
}

impl Plan {
    /// With everything newer versions of Windows know about a screen, so that nothing of it is lost when it is set again.
    fn now() -> Option<Plan> {
        let both = (
            QDC_VIRTUAL_MODE_AWARE | QDC_VIRTUAL_REFRESH_RATE_AWARE,
            SDC_VIRTUAL_MODE_AWARE | SDC_VIRTUAL_REFRESH_RATE_AWARE,
        );
        let one = (QDC_VIRTUAL_MODE_AWARE, SDC_VIRTUAL_MODE_AWARE);
        [both, one].into_iter().find_map(|(ask, way)| {
            let (paths, modes) = query(QDC_ONLY_ACTIVE_PATHS | ask)?;
            Some(Plan { paths, modes, way })
        })
    }

    /// Where each picture is, by the card and the number of its source.
    fn places(&mut self) -> impl Iterator<Item = (LUID, u32, &mut DISPLAYCONFIG_SOURCE_MODE)> {
        // only what Windows calls a source has a place
        self.modes.iter_mut().filter(|m| m.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE).map(|m| {
            let (adapter, id) = (m.adapterId, m.id);
            (adapter, id, unsafe { &mut m.Anonymous.sourceMode })
        })
    }

    fn give(&self, what: SET_DISPLAY_CONFIG_FLAGS) -> i32 {
        let flags = SDC_USE_SUPPLIED_DISPLAY_CONFIG | self.way | what;
        unsafe { SetDisplayConfig(Some(&self.paths), Some(&self.modes), flags) }
    }

    /// Takes effect at once for all screens together, and is what Windows comes back to when they are switched off and on.
    fn set(&self) -> Done {
        // first exactly like this, then as near as Windows can get
        for how in [SDC_VALIDATE, SDC_VALIDATE | SDC_ALLOW_CHANGES] {
            if self.give(how) == 0 {
                let change = how & SDC_ALLOW_CHANGES;
                return match self.give(SDC_APPLY | SDC_SAVE_TO_DATABASE | change) {
                    0 => Ok(()),
                    code => Err(format!("Windows did not change it (number {code}).")),
                };
            }
        }
        Err("The screens can’t be like that.".into())
    }
}

fn query(what: QUERY_DISPLAY_CONFIG_FLAGS) -> Option<(Vec<DISPLAYCONFIG_PATH_INFO>, Vec<DISPLAYCONFIG_MODE_INFO>)> {
    // a screen can come between the two questions: then once more
    (0..3).find_map(|_| unsafe {
        let (mut paths, mut modes) = (0, 0);
        (GetDisplayConfigBufferSizes(what, &mut paths, &mut modes) == ERROR_SUCCESS).then_some(())?;
        let mut all = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
        let mut rest = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
        let done = QueryDisplayConfig(what, &mut paths, all.as_mut_ptr(), &mut modes, rest.as_mut_ptr(), None);
        (done == ERROR_SUCCESS).then_some(())?;
        all.truncate(paths as usize);
        rest.truncate(modes as usize);
        Some((all, rest))
    })
}

/// All that show something now.
fn screens() -> Vec<Screen> {
    let (all, _) = query(QDC_ONLY_ACTIVE_PATHS).unwrap_or_default();
    let mut found: Vec<Screen> = Vec::new();
    for path in all {
        let (adapter, source, target) = (path.sourceInfo.adapterId, path.sourceInfo.id, path.targetInfo.id);
        let mut of = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        of.header = header(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, size_of_val(&of), adapter, source);
        let mut it = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        it.header =
            header(DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, size_of_val(&it), path.targetInfo.adapterId, target);
        unsafe {
            if DisplayConfigGetDeviceInfo(&mut of.header) != 0 {
                continue;
            }
            let _ = DisplayConfigGetDeviceInfo(&mut it.header);
        }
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

/// The device of each screen and its name, for other parts.
pub fn names() -> Vec<(String, String)> {
    screens().into_iter().map(|s| (s.device, s.name)).collect()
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

/// Left, top, width and height.
type Area = (i32, i32, i32, i32);

fn area(screen: &Screen) -> Option<Area> {
    let mode = mode(&screen.device, ENUM_CURRENT_SETTINGS)?;
    let at = place(&mode);
    Some((at.x, at.y, mode.dmPelsWidth as i32, mode.dmPelsHeight as i32))
}

/// On which side of the main screen another one is.
fn side(main: Area, other: Area) -> &'static str {
    match () {
        _ if other.0 + other.2 <= main.0 => "left",
        _ if other.0 >= main.0 + main.2 => "right",
        _ if other.1 + other.3 <= main.1 => "above",
        _ if other.1 >= main.1 + main.3 => "below",
        _ => "",
    }
}

/// Where the corner of the other one goes. They stay as high or as far to the side as they were if they still touch.
fn beside(main: Area, other: Area, side: &str) -> Option<(i32, i32)> {
    let keep = |at: i32, long: i32, from: i32, to: i32| if at < to && at + long > from { at } else { from };
    let (x, y) = (keep(other.0, other.2, main.0, main.0 + main.2), keep(other.1, other.3, main.1, main.1 + main.3));
    Some(match side {
        "left" => (main.0 - other.2, y),
        "right" => (main.0 + main.2, y),
        "above" => (x, main.1 - other.3),
        "below" => (x, main.1 + main.3),
        _ => return None,
    })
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
    // where the other one of two is, seen from the main one; more than two are easier to move in Windows' own picture
    if let [a, b] = &screens[..]
        && let (Some(one), Some(two)) = (area(a), area(b))
        && one != two
    {
        let (other, main, name) = if (one.0, one.1) == (0, 0) { (two, one, &b.name) } else { (one, two, &a.name) };
        let ways =
            choices([("left", "On the left"), ("right", "On the right"), ("above", "Above"), ("below", "Below")]);
        let kind = with_now(ways, side(main, other), || "Somewhere else".into());
        let words = "arrange position order monitors displays left right";
        all.push(Live::new("beside", GROUP, format!("Where {name} stands"), words, kind));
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

/// The user can see it: it stays, also when a screen was off in between.
pub fn keep() {
    if Plan::now().is_some_and(|now| now.set().is_ok()) {
        return;
    }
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

const GONE: &str = "The screen is gone.";

/// The main one is where the corner of everything is: all others move with it, in one step. The older way, one screen after
/// the other, is not what Windows remembers the screens by, and it was sometimes taken back a moment later.
fn with_main(plan: &mut Plan, screen: &Screen) -> Done {
    let same = |adapter: LUID, id: u32| (adapter, id) == (screen.adapter, screen.source);
    let corner = plan.places().find(|p| same(p.0, p.1)).map(|p| p.2.position).ok_or(GONE)?;
    for (.., mode) in plan.places() {
        mode.position = POINTL { x: mode.position.x - corner.x, y: mode.position.y - corner.y };
    }
    Ok(())
}

fn make_main(device: &str) -> Done {
    let screen = screens().into_iter().find(|s| s.device == device).ok_or(GONE)?;
    let mut plan = Plan::now().ok_or(GONE)?;
    with_main(&mut plan, &screen)?;
    plan.set()
}

/// Puts the other one of two screens on a side of the main one.
fn put_beside(to: &str) -> Done {
    let (all, mut plan) = (screens(), Plan::now().ok_or(GONE)?);
    let areas: Vec<(&Screen, Area)> = all.iter().filter_map(|s| Some((s, area(s)?))).collect();
    let [a, b] = &areas[..] else { return Err("It only works with two screens.".into()) };
    let (main, other) = if (a.1.0, a.1.1) == (0, 0) { (a, b) } else { (b, a) };
    let (x, y) = beside(main.1, other.1, to).ok_or("It can’t be set to this.")?;
    let mut places = plan.places();
    let it = places.find(|p| (p.0, p.1) == (other.0.adapter, other.0.source)).ok_or(GONE)?;
    it.2.position = POINTL { x, y };
    drop(places);
    plan.set()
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
        "beside" => return put_beside(value),
        _ => {}
    }
    let screen = screens().into_iter().find(|s| s.device == device).ok_or(GONE)?;
    let mut now = mode(device, ENUM_CURRENT_SETTINGS).ok_or(GONE)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_to_each_other() {
        let (main, other) = ((0, 0, 2560, 1440), (-1920, 200, 1920, 1080));
        assert_eq!(side(main, other), "left");
        for (to, at) in [("left", (-1920, 200)), ("right", (2560, 200)), ("above", (0, -1080)), ("below", (0, 1440))] {
            let (x, y) = beside(main, other, to).unwrap();
            assert_eq!((x, y), at, "{to}");
            assert_eq!(side(main, (x, y, other.2, other.3)), to);
        }
        assert_eq!((beside(main, other, "behind"), side(main, main)), (None, ""));
    }

    /// Asks Windows if each of the screens could be the main one, and changes nothing.
    #[test]
    fn each_could_be_the_main_one() {
        for screen in screens() {
            let Some(mut plan) = Plan::now() else { continue };
            with_main(&mut plan, &screen).unwrap();
            let main = plan.places().filter(|p| (p.2.position.x, p.2.position.y) == (0, 0)).count();
            assert_eq!(main, 1, "{}", screen.name);
            assert_eq!(plan.give(SDC_VALIDATE), 0, "{}", screen.name);
        }
    }
}
