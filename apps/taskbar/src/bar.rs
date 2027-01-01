//! The bar itself: Start, the apps, and on the right what one wants to know at a glance.

use std::process::Command as Run;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::sync::{LazyLock, Mutex};

use fast_common::canvas::{Align, CARD, Canvas, Rect, inset, rect};
use fast_common::page::{self, Spot};
use fast_common::pictures::{self, Pictures};
use fast_common::shell::Pixels;
use fast_common::window::{self, App, Button, Buttons, Cx, Event, Item, Options, Poster};
use fast_common::{apps, settings};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result, w};

use crate::pins::{self, Pin};
use crate::status::{self, Network};
use crate::watch::{self, Program, State, Win};
use crate::{KEY, end, own, tip, tray};

/// The bars that want to hear what the watcher sees, and what it saw last, for a bar that comes later.
static BARS: LazyLock<Mutex<(Vec<Poster<Message>>, State)>> = LazyLock::new(Default::default);
const TIME: usize = 1;
const TIP: usize = 2;
/// An app's button, at 96 dpi, and how narrow it may get.
const WIDE: f32 = 44.0;
const NARROW: f32 = 30.0;
/// With the title of the window next to the icon.
const NAMED: f32 = 168.0;
/// More windows than anyone picks from a menu.
const MOST: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Start,
    App(usize),
    /// The apps there is no room for.
    More,
    Peek,
    Language,
    Status,
    Volume,
    Clock,
    Desktop,
}

#[derive(Clone, Debug)]
pub enum Do {
    Show(isize),
    Open(String, bool),
    Pin(Arc<Program>),
    Unpin(String),
    /// To the left or to the right.
    Move(String, bool),
    Close(Vec<isize>),
    /// The program is ended without being asked.
    End(Vec<isize>, String),
    Tasks,
    Settings,
    Own,
}

pub enum Message {
    State(Box<State>),
    Pins(Vec<Pin>),
    Names(Vec<(String, String)>),
    Picture(pictures::Key, Option<Pixels>),
    Chose(Option<Do>),
    /// What other programs have next to the clock, and where to say which one was chosen.
    Icons(Vec<tray::Icon>, Sender<tray::Choice>),
    /// A program could not be ended.
    Stays,
}

type Context<'a> = &'a Cx<Message>;

/// A button: an app that is pinned, or runs, or both.
struct Shown {
    pin: Option<Pin>,
    program: Arc<Program>,
    windows: Vec<Win>,
    icon: Arc<str>,
    name: String,
}

struct Bar {
    /// Which of Windows' own taskbars it lies on. The first is on the main screen.
    at: usize,
    state: State,
    pins: Vec<Pin>,
    shown: Vec<Shown>,
    /// What programs are called, by their place.
    names: Vec<(String, String)>,
    pictures: Pictures,
    arrived: Vec<(pictures::Key, Option<Pixels>)>,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    /// Where it lies now. None while it is hidden.
    placed: Option<RECT>,
    clock: [String; 3],
    seconds: u32,
    /// How many of `shown` have room.
    room: usize,
    /// Where the two islands end and begin, as they were drawn last.
    islands: (f32, f32, f32),
    /// The edges of the Start button, for Fast Start.
    start: (f32, f32),
}

fn hwnd(window: isize) -> HWND {
    HWND(window as _)
}

/// Presses these keys together, for what Windows opens with a shortcut.
fn press(keys: &[VIRTUAL_KEY]) {
    let key = |key: &VIRTUAL_KEY, up: bool| {
        let extended = if matches!(*key, VK_LWIN) { KEYEVENTF_EXTENDEDKEY } else { KEYBD_EVENT_FLAGS(0) };
        let flags = extended | if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) };
        let ki = KEYBDINPUT { wVk: *key, dwFlags: flags, ..Default::default() };
        INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
    };
    let inputs: Vec<INPUT> =
        keys.iter().map(|k| key(k, false)).chain(keys.iter().rev().map(|k| key(k, true))).collect();
    unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

fn bring(window: isize) {
    let window = hwnd(window);
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindowAsync(window, SW_RESTORE);
        }
        // a dialog that is open belongs to the front, not the window it blocks
        let top = GetLastActivePopup(window);
        window::to_front(if IsWindowVisible(top).as_bool() { top } else { window });
    }
}

fn open(place: String, administrator: bool) {
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let verb = if administrator { w!("runas") } else { w!("open") };
        let folder = std::path::Path::new(&place).parent().map(HSTRING::from).unwrap_or_default();
        let folder = if place.starts_with(pins::APPS) { HSTRING::new() } else { folder };
        let place = HSTRING::from(place);
        windows::Win32::UI::Shell::ShellExecuteW(None, verb, &place, None, &folder, SW_SHOWNORMAL);
    });
}

fn load_pins() -> Message {
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    Message::Pins(pins::load())
}

impl Bar {
    fn new(cx: Context, at: usize) -> Self {
        let poster = cx.poster.clone();
        let bar = Bar {
            at,
            state: State::default(),
            pins: Vec::new(),
            shown: Vec::new(),
            names: Vec::new(),
            pictures: Pictures::new(1, move |key, pixels| {
                poster.post(Message::Picture(key, pixels));
            }),
            arrived: Vec::new(),
            spots: Vec::new(),
            hot: None,
            placed: None,
            clock: status::clock(settings::TASKBAR_SECONDS.on()),
            seconds: 0,
            room: usize::MAX,
            islands: (0.0, 0.0, 0.0),
            start: (0.0, 0.0),
        };
        cx.timer(TIME, 1000);
        cx.poster.run(load_pins);
        let mut bars = BARS.lock().unwrap();
        bars.0.push(cx.poster.clone());
        cx.poster.post(Message::State(Box::new(bars.1.clone())));
        bar
    }

    /// The windows this bar shows: the first one has all of them, the others those of their screen.
    fn arrange(&mut self, cx: Context) {
        let screen = self.state.own.get(self.at).map(|o| o.screen);
        let mine = |w: &&Win| self.at == 0 || Some(w.screen) == screen;
        let mut shown: Vec<Shown> = Vec::new();
        for pin in &self.pins {
            let icon = pin.place.as_str().into();
            let program = Arc::new(Program::default());
            shown.push(Shown { pin: Some(pin.clone()), program, windows: Vec::new(), icon, name: pin.name.clone() });
        }
        let mut unknown = Vec::new();
        for window in self.state.windows.iter().filter(mine) {
            let key = window.program.key();
            let place = shown.iter().position(|s| match &s.pin {
                Some(pin) => pin.is(&window.program),
                None => s.program.key() == key,
            });
            if let Some(at) = place {
                shown[at].program = window.program.clone();
                shown[at].windows.push(window.clone());
                continue;
            }
            let place = pins::place_of(&window.program);
            let name = self.names.iter().find(|n| n.0 == place).map(|n| n.1.clone());
            if name.is_none() && !unknown.contains(&place) {
                unknown.push(place.clone());
            }
            let name = name.unwrap_or_else(|| window.title.clone());
            let (program, windows) = (window.program.clone(), vec![window.clone()]);
            shown.push(Shown { pin: None, program, windows, icon: place.as_str().into(), name });
        }
        self.shown = shown;
        if !unknown.is_empty() {
            cx.poster.run(move || {
                let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                Message::Names(unknown.into_iter().map(|p| (p.clone(), pins::name_of(&p))).collect())
            });
        }
    }

    /// Goes where Windows' own taskbar is, or away while something fills the screen or Windows' own is wanted.
    fn place(&mut self, cx: Context) {
        let Some(own) = self.state.own.get(self.at).copied() else { return };
        let hidden = self.state.filled.contains(&own.screen) || (self.at == 0 && self.state.peek);
        let mut area = own.area;
        if let Some((x, y)) = window::aside() {
            area = RECT { left: x, top: y, right: x + area.right - area.left, bottom: y + area.bottom - area.top };
        }
        let wanted = (!hidden).then_some(area);
        // something else may have moved or hidden it
        let visible = unsafe { IsWindowVisible(cx.hwnd) }.as_bool();
        if wanted == self.placed && visible == wanted.is_some() {
            return;
        }
        self.placed = wanted;
        cx.later(move |hwnd| match wanted {
            Some(area) => window::place_popup(hwnd, area),
            None => {
                let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            }
        });
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::State(state) => {
                // a screen came or went, and with it a taskbar: a new start is the simplest
                if !self.state.own.is_empty() && state.own.len() != self.state.own.len() && self.at == 0 {
                    crate::again();
                }
                self.state = *state;
                self.arrange(cx);
                self.place(cx);
            }
            Message::Pins(pins) => {
                self.pins = pins;
                self.arrange(cx);
            }
            Message::Names(names) => {
                self.names.extend(names);
                self.arrange(cx);
            }
            Message::Picture(key, pixels) => self.arrived.push((key, pixels)),
            Message::Icons(icons, chosen) => self.icons_menu(cx, icons, chosen),
            Message::Stays => {
                if let Some(place) = self.placed {
                    let x = place.left + self.left_of(Hit::Clock) as i32;
                    let dark = fast_common::theme::Theme::current().dark;
                    let words = "Windows doesn’t let it be ended. It may run as administrator.";
                    cx.later(move |hwnd| tip::show(hwnd, words, x, place.top - 6, dark));
                }
            }
            Message::Chose(Some(what)) => self.carry_out(cx, what),
            Message::Chose(None) => {
                // the menu took the keyboard: back to where the user was
                let front = self.state.front;
                cx.later(move |_| {
                    // unless a click somewhere else closed it
                    if crate::is_ours(unsafe { GetForegroundWindow() }) {
                        window::to_front(hwnd(front));
                    }
                });
            }
        }
        cx.redraw();
    }

    /// Every bar has to hear of other pins.
    fn change_pins(&self, change: impl FnOnce() + Send + 'static) {
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            change();
            let pins = pins::load();
            for bar in BARS.lock().unwrap().0.iter() {
                bar.post(Message::Pins(pins.clone()));
            }
        });
    }

    fn carry_out(&mut self, cx: Context, what: Do) {
        match what {
            Do::Show(window) => cx.later(move |_| bring(window)),
            Do::Open(place, administrator) => open(place, administrator),
            Do::Pin(program) => self.change_pins(move || pins::add(&program)),
            Do::Unpin(place) => {
                let mut pins = self.pins.clone();
                pins.retain(|p| p.place != place);
                self.change_pins(move || pins::save(&pins));
            }
            Do::Move(place, right) => {
                let mut pins = self.pins.clone();
                if let Some(at) = pins.iter().position(|p| p.place == place) {
                    let to = if right { (at + 1).min(pins.len() - 1) } else { at.saturating_sub(1) };
                    pins.swap(at, to);
                    self.change_pins(move || pins::save(&pins));
                }
            }
            Do::Close(windows) => {
                for window in windows {
                    let _ = unsafe { PostMessageW(Some(hwnd(window)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
                }
            }
            Do::End(windows, path) => {
                let poster = cx.poster.clone();
                std::thread::spawn(move || {
                    if !end::end(&windows, &path) {
                        poster.post(Message::Stays);
                    }
                });
            }
            Do::Tasks => {
                if !apps::TASKS.start(None::<&str>) {
                    let _ = Run::new("taskmgr.exe").spawn();
                }
            }
            Do::Settings => drop(apps::TASKBAR.start(None::<&str>)),
            Do::Own => watch::peek(),
        }
    }

    /// Opens a menu just above the bar.
    fn menu(&self, cx: Context, items: Vec<Item<Do>>, x: f32) {
        let poster = cx.poster.clone();
        let Some(area) = self.placed else { return };
        let at = POINT { x: area.left + x as i32, y: area.top };
        cx.later(move |hwnd| {
            tip::hide(hwnd);
            // or a click next to the menu would not close it
            window::to_front(hwnd);
            poster.post(Message::Chose(fast_common::menu::menu_at(hwnd, items, at)));
        });
    }

    fn left_of(&self, hit: Hit) -> f32 {
        self.spots.iter().find(|s| s.1 == hit).map_or(0.0, |s| s.0.left)
    }

    fn app_clicked(&mut self, cx: Context, at: usize) {
        let Some(app) = self.shown.get(at) else { return };
        match &app.windows[..] {
            [] => open(app.icon.to_string(), false),
            [one] if one.window == self.state.front && !unsafe { IsIconic(one.hwnd()) }.as_bool() => {
                let window = one.hwnd();
                let _ = unsafe { ShowWindowAsync(window, SW_MINIMIZE) };
            }
            [one] => {
                let window = one.window;
                cx.later(move |_| bring(window));
            }
            several => {
                let items = several.iter().take(MOST).map(|w| self.line_of(w)).collect();
                self.menu(cx, items, self.left_of(Hit::App(at)));
            }
        }
    }

    fn line_of(&self, window: &Win) -> Item<Do> {
        let mut title: String = window.title.chars().take(70).collect();
        if title.len() < window.title.len() {
            title.push('…');
        }
        let symbol = if window.window == self.state.front { "\u{E73E}" } else { "\u{E737}" };
        Item::new(title.replace('&', "&&").replace('\t', " "), Do::Show(window.window)).symbol(symbol)
    }

    fn app_menu(&self, cx: Context, at: usize) {
        let Some(app) = self.shown.get(at) else { return };
        let mut items = vec![Item::info(app.name.replace('&', "&&")), Item::line()];
        items.extend(app.windows.iter().take(MOST).map(|w| self.line_of(w)));
        if !app.windows.is_empty() {
            items.push(Item::line());
        }
        let place = app.icon.to_string();
        let words = if app.windows.is_empty() { "Open" } else { "Open another one" };
        items.push(Item::new(words, Do::Open(place.clone(), false)).symbol("\u{E8A7}").when(!place.is_empty()));
        if !place.starts_with(pins::APPS) {
            let administrator = Item::new("Run as administrator", Do::Open(place.clone(), true));
            items.push(administrator.symbol("\u{EA18}").when(!place.is_empty()));
        }
        items.push(Item::line());
        match &app.pin {
            Some(pin) => {
                let last = self.pins.len().saturating_sub(1);
                items.push(Item::new("Move left", Do::Move(pin.place.clone(), false)).symbol("\u{E76B}").when(at > 0));
                items.push(
                    Item::new("Move right", Do::Move(pin.place.clone(), true)).symbol("\u{E76C}").when(at < last),
                );
                items.push(Item::new("Unpin", Do::Unpin(pin.place.clone())).symbol("\u{E77A}"));
            }
            None => {
                items.push(Item::new("Pin", Do::Pin(app.program.clone())).symbol("\u{E718}").when(!place.is_empty()))
            }
        }
        if !app.windows.is_empty() {
            let words = if app.windows.len() > 1 { "Close all windows" } else { "Close window" };
            let windows: Vec<isize> = app.windows.iter().map(|w| w.window).collect();
            let path = app.program.path.clone();
            items.extend([Item::line(), Item::new(words, Do::Close(windows.clone())).symbol("\u{E711}")]);
            if end::can(&path) {
                items.push(Item::new("End task", Do::End(windows, path)).symbol("\u{E71A}"));
            }
        }
        self.menu(cx, items, self.left_of(Hit::App(at)));
    }

    fn own_menu(&self, cx: Context, x: f32) {
        let items = vec![
            Item::new("Task manager", Do::Tasks).symbol("\u{E9D9}"),
            Item::new("Windows’ own taskbar for a moment", Do::Own).symbol("\u{E70E}"),
            Item::line(),
            Item::new("Settings", Do::Settings).symbol("\u{E713}"),
        ];
        self.menu(cx, items, x);
    }

    /// The icons of other programs. A click does what it does on the icon, and so does the right button.
    fn icons_menu(&self, cx: Context, icons: Vec<tray::Icon>, chosen: Sender<tray::Choice>) {
        let Some(area) = self.placed else { return };
        let at = POINT { x: area.left + self.left_of(Hit::Peek) as i32, y: area.top };
        let line = |(at, icon): (usize, tray::Icon)| {
            let picture = icon.picture.as_deref().and_then(fast_common::menu::Picture::from_png);
            Item::new(icon.name.replace('&', "&&").replace('\t', " "), at)
                .symbol(if icon.more { "\u{E70E}" } else { "\u{ECAA}" })
                .picture(picture)
        };
        let items = icons.into_iter().enumerate().map(line).collect();
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            tip::hide(hwnd);
            window::to_front(hwnd);
            let choice = fast_common::menu::menu_either(hwnd, items, at);
            if choice.is_none() {
                poster.post(Message::Chose(None));
            }
            let _ = chosen.send(choice);
        });
    }

    fn more_menu(&self, cx: Context) {
        let hidden = self.shown.iter().skip(self.room);
        let line = |app: &Shown| match &app.windows[..] {
            [] => {
                vec![Item::new(app.name.replace('&', "&&"), Do::Open(app.icon.to_string(), false)).symbol("\u{E8A7}")]
            }
            windows => windows.iter().map(|w| self.line_of(w)).collect(),
        };
        self.menu(cx, hidden.flat_map(line).take(MOST).collect(), self.left_of(Hit::More));
    }

    fn pressed(&mut self, cx: Context, hit: Hit) {
        match hit {
            Hit::Start => press(&[VK_LWIN]),
            Hit::App(at) if unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0 => self.another(at),
            Hit::App(at) => self.app_clicked(cx, at),
            Hit::More => self.more_menu(cx),
            Hit::Peek => {
                let poster = cx.poster.clone();
                tray::open(cx.hwnd.0 as isize, move |icons, chosen| {
                    poster.post(Message::Icons(icons, chosen));
                });
            }
            Hit::Language => press(&[VK_LWIN, VK_SPACE]),
            Hit::Status | Hit::Volume => press(&[VK_LWIN, VK_A]),
            Hit::Clock => press(&[VK_LWIN, VK_N]),
            Hit::Desktop => press(&[VK_LWIN, VK_D]),
        }
    }

    fn another(&self, at: usize) {
        if let Some(app) = self.shown.get(at).filter(|a| !a.icon.is_empty()) {
            open(app.icon.to_string(), false);
        }
    }

    fn words_for(&self, hit: Hit) -> String {
        match hit {
            Hit::App(at) => self.shown.get(at).map_or(String::new(), |app| match &app.windows[..] {
                [one] => one.title.clone(),
                [] => app.name.clone(),
                several => format!("{}: {} windows", app.name, several.len()),
            }),
            Hit::Clock => self.clock[2].clone(),
            Hit::Volume => match self.state.status.volume {
                Some((_, true)) => "The sound is off".into(),
                Some((volume, _)) => format!("Volume {volume} %. The wheel changes it."),
                None => "Nothing to hear it with".into(),
            },
            Hit::Status => {
                let network = match self.state.status.network {
                    Network::None => "Not connected",
                    Network::Cable => "Connected by cable",
                    Network::Wireless => "Connected by Wi-Fi",
                };
                match self.state.status.battery {
                    Some((part, charging)) => {
                        format!("{network} · Battery {part} %{}", if charging { ", charging" } else { "" })
                    }
                    None => network.into(),
                }
            }
            Hit::Peek => "Icons of other programs".into(),
            Hit::Language => "Language of the keyboard".into(),
            Hit::Desktop => "Desktop".into(),
            Hit::Start | Hit::More => String::new(),
        }
    }

    // ---- drawing ----

    /// A symbol or words on the right, from the right. Returns where the next one ends.
    fn item(&mut self, c: &Canvas, right: f32, width: f32, hit: Hit) -> (Rect, f32) {
        let d = c.dpi;
        let area = rect(right - width * d, 4.0 * d, right, c.height - 4.0 * d);
        let hot = c.fade("item", area, self.hot == Some(hit));
        c.round_box(area, 7.0, c.theme.raised, hot);
        self.spots.push((area, hit));
        (area, area.left)
    }

    fn right_side(&mut self, c: &Canvas) -> Result<f32> {
        let (d, t) = (c.dpi, c.theme);
        let mut right = c.width;
        if !settings::TASKBAR_WHOLE.on() {
            right -= 6.0 * d; // the edge of the island
        }
        // a thin strip in the corner, where the mouse can be thrown
        let corner = rect(c.width - 6.0 * d, 0.0, c.width, c.height);
        if self.hot == Some(Hit::Desktop) {
            c.fill(corner, t.raised, 1.0);
        }
        self.spots.push((corner, Hit::Desktop));
        right -= 8.0 * d;

        let [time, date, _] = self.clock.clone();
        let width = c.measure(&time, 12.0, false)?.max(c.measure(&date, 12.0, false)?) / d + 18.0;
        let (area, next) = self.item(c, right, width, Hit::Clock);
        let (middle, inner) = ((area.top + area.bottom) / 2.0, inset(area, 0.0));
        let line = |top: f32| rect(inner.left, middle + top * d, inner.right - 9.0 * d, middle + (top + 17.0) * d);
        c.line_in(&time, line(-17.0), 12.0, false, Align::Right, t.text)?;
        c.line_in(&date, line(0.0), 12.0, false, Align::Right, t.text)?;
        right = next - 2.0 * d;

        let status = self.state.status.clone();
        if let Some((volume, muted)) = status.volume {
            let symbol = match volume {
                _ if muted => "\u{E74F}",
                0 => "\u{E992}",
                1..=33 => "\u{E993}",
                34..=66 => "\u{E994}",
                _ => "\u{E995}",
            };
            let (area, next) = self.item(c, right, 32.0, Hit::Volume);
            c.symbol(symbol, area, 15.0, t.text)?;
            right = next;
        }
        let network = match status.network {
            Network::None => "\u{F384}",
            Network::Cable => "\u{E839}",
            Network::Wireless => "\u{E701}",
        };
        let (area, next) = self.item(c, right, if status.battery.is_some() { 58.0 } else { 32.0 }, Hit::Status);
        let half = if status.battery.is_some() { (area.left + area.right) / 2.0 } else { area.right };
        c.symbol(network, rect(area.left, area.top, half, area.bottom), 15.0, t.text)?;
        if let Some((part, charging)) = status.battery {
            // ten steps of each kind, one after the other in the font; the last of the charging ones is elsewhere
            let step = (part as u32 / 10).min(10);
            let code = match (charging, step) {
                (false, 10) => 0xE83F,
                (false, step) => 0xE850 + step,
                (true, 10) => 0xEA93,
                (true, 9) => 0xE83E,
                (true, step) => 0xE85A + step,
            };
            let symbol = char::from_u32(code).unwrap_or(' ').to_string();
            let ink = if part <= 10 && !charging { t.bad } else { t.text };
            c.symbol(&symbol, rect(half, area.top, area.right, area.bottom), 16.0, ink)?;
        }
        right = next;
        if let Some(language) = &status.language {
            let (area, next) = self.item(c, right, 32.0, Hit::Language);
            c.line_in(language, area, 12.0, false, Align::Centre, t.text)?;
            right = next;
        }
        if self.at == 0 {
            let (area, next) = self.item(c, right, 26.0, Hit::Peek);
            c.symbol("\u{E70E}", area, 10.0, t.dim)?;
            right = next;
        }
        Ok(right)
    }

    fn start_button(&mut self, c: &Canvas, left: f32) -> f32 {
        let (d, t) = (c.dpi, c.theme);
        let area = rect(left, 4.0 * d, left + WIDE * d, c.height - 4.0 * d);
        c.round_box(area, 8.0, t.raised, c.fade("start", area, self.hot == Some(Hit::Start)));
        let (x, y) = (((area.left + area.right) / 2.0).round(), ((area.top + area.bottom) / 2.0).round());
        let (side, gap) = ((8.0 * d).round(), (1.0 * d).round());
        for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            let (a, b) = (x + sx * gap, y + sy * gap);
            let pane = rect(a.min(a + sx * side), b.min(b + sy * side), a.max(a + sx * side), b.max(b + sy * side));
            c.round_box(pane, 2.0, t.accent, 1.0);
        }
        self.start = (area.left, area.right);
        // to the very edge, if it is there
        let spot = rect(if left < 14.0 * d { 0.0 } else { area.left }, 0.0, area.right, c.height);
        self.spots.push((spot, Hit::Start));
        area.right + 2.0 * d
    }

    fn app(&self, c: &Canvas, at: usize, area: Rect, named: bool) -> Result<()> {
        let (d, t, app) = (c.dpi, c.theme, &self.shown[at]);
        let front = app.windows.iter().any(|w| w.window == self.state.front);
        let calling = app.windows.iter().any(|w| self.state.calling.contains(&w.window));
        let id = &app.icon;
        c.round_box(area, 8.0, t.raised, c.fade(("app", id), area, front || self.hot == Some(Hit::App(at))));
        if calling {
            c.round_box(area, 8.0, t.bad, 0.25);
        }
        let side = (24.0 * d).round();
        let left = if named { area.left + 10.0 * d } else { (area.left + area.right - side) / 2.0 }.round();
        let top = ((area.top + area.bottom - side) / 2.0).round();
        let place = rect(left, top, left + side, top + side);
        match self.pictures.get(id, side as u32) {
            Some(image) => c.draw_image(&image, place, 1.0),
            None if id.is_empty() => c.symbol("\u{E737}", place, 16.0, t.dim)?,
            None => {}
        }
        if named {
            let title = app.windows.iter().find(|w| w.window == self.state.front).or(app.windows.first());
            let words = rect(place.right + 8.0 * d, area.top, area.right - 6.0 * d, area.bottom);
            c.line_in(title.map_or(&app.name, |w| &w.title), words, 12.0, false, Align::Left, t.text)?;
        }
        if !app.windows.is_empty() {
            let long = c.fade(("front", id), area, front);
            let several = app.windows.len() > 1;
            let half = (3.0 + 6.0 * long) * d;
            let (x, y) = ((area.left + area.right) / 2.0, area.bottom - 3.0 * d);
            let ink = if calling {
                t.bad
            } else if front {
                t.accent
            } else {
                t.dim
            };
            let line = |from: f32, to: f32| c.round_box(rect(x + from, y, x + to, y + 3.0 * d), 1.5, ink, 1.0);
            line(-half, half);
            if several {
                line(half + 2.0 * d, half + 5.0 * d);
            }
        }
        Ok(())
    }

    fn paint(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        self.spots.clear();
        let whole = settings::TASKBAR_WHOLE.on();
        if whole {
            c.fill(rect(0.0, 0.0, c.width, c.height), t.surface, 1.0);
            c.fill(rect(0.0, 0.0, c.width, 1.0), t.line, 1.0);
        } else {
            let (from, to, next) = self.islands;
            for (left, right) in [(from, to), (next, c.width - 6.0 * d)] {
                if right > left {
                    c.panel(rect(left, 2.0 * d, right, c.height - 2.0 * d), CARD);
                }
            }
        }
        let edge = if whole { 0.0 } else { 6.0 * d };
        let next = self.right_side(c)?;
        let end = next - 6.0 * d - 2.0 * edge;
        let (middle, names) = (settings::TASKBAR_PLACE.on(), settings::TASKBAR_NAMES.on());
        let named = |app: &Shown| names && !app.windows.is_empty();
        let begin = 6.0 * d + edge + (WIDE + 2.0) * d;
        let room = end - begin;
        // first the titles get shorter, then the buttons narrower, and what is left goes into a menu
        let many = self.shown.iter().filter(|a| named(a)).count() as f32;
        let few = self.shown.len() as f32 - many;
        let gap = 2.0 * d;
        let mut title = NAMED * d;
        let mut each = WIDE * d;
        if few * (each + gap) + many * (title + gap) > room {
            title = ((room - few * (each + gap)) / many.max(1.0) - gap).clamp(NARROW * d, title);
        }
        if few * (each + gap) + many * (title + gap) > room {
            each = (room / (few + many) - gap).clamp(NARROW * d, each);
            title = each;
        }
        let width = |app: &Shown| if named(app) { title } else { each };
        let mut used = 0.0;
        self.room = 0;
        for app in &self.shown {
            // the last place is for the button with the rest
            let kept = if self.room + 1 == self.shown.len() { 0.0 } else { NARROW * d };
            if used + width(app) + gap + kept > room {
                break;
            }
            used += width(app) + gap;
            self.room += 1;
        }
        let long = (WIDE + 2.0) * d + used;
        let first = 6.0 * d + edge;
        let left = if middle { ((c.width - long) / 2.0).min(end - long).max(first) } else { first };
        let mut x = self.start_button(c, left.round());
        for at in 0..self.room {
            let wide = width(&self.shown[at]);
            let area = rect(x.round(), 4.0 * d, (x + wide).round(), c.height - 4.0 * d);
            self.app(c, at, area, named(&self.shown[at]) && wide > 70.0 * d)?;
            self.spots.push((rect(area.left - gap / 2.0, 0.0, area.right + gap / 2.0, c.height), Hit::App(at)));
            x += wide + gap;
        }
        if self.room < self.shown.len() {
            let area = rect(x, 4.0 * d, x + (NARROW - 2.0) * d, c.height - 4.0 * d);
            c.round_box(area, 8.0, t.raised, c.fade("more", area, self.hot == Some(Hit::More)));
            c.symbol("\u{E712}", area, 14.0, t.text)?;
            self.spots.push((area, Hit::More));
            x = area.right;
        }
        // they are drawn below what is on them, so where they end is known for the next frame
        let islands = (left.round() - edge, x.round() + edge, next.round() - edge);
        if islands != std::mem::replace(&mut self.islands, islands) && !whole {
            c.keep_moving();
        }
        Ok(())
    }
}

impl App for Bar {
    type Message = Message;

    fn draw(&mut self, c: &Canvas) -> Result<()> {
        for (key, pixels) in self.arrived.drain(..) {
            self.pictures.loaded(c, key, pixels);
        }
        self.paint(c)
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        match event {
            Event::Message(message) => self.receive(cx, message),
            Event::Move(x, y) => {
                let hot = page::hit(&self.spots, x, y);
                if hot != self.hot {
                    self.hot = hot;
                    cx.later(tip::hide);
                    cx.timer(TIP, 500);
                    cx.redraw();
                }
            }
            Event::Leave => {
                self.hot = None;
                cx.stop_timer(TIP);
                cx.later(tip::hide);
                cx.redraw();
            }
            Event::Down { button: Button::Left, x, y, .. } => {
                cx.stop_timer(TIP);
                cx.later(tip::hide);
                if let Some(hit) = page::hit(&self.spots, x, y) {
                    self.pressed(cx, hit);
                }
            }
            Event::Up { button: Button::Middle, x, y } => match page::hit(&self.spots, x, y) {
                Some(Hit::App(at)) => self.another(at),
                Some(Hit::Volume) => {
                    status_change(status::mute);
                }
                _ => {}
            },
            Event::Up { button: Button::Right, x, y } => {
                cx.stop_timer(TIP);
                match page::hit(&self.spots, x, y) {
                    Some(Hit::App(at)) => self.app_menu(cx, at),
                    Some(Hit::Start) => press(&[VK_LWIN, VK_X]),
                    _ => self.own_menu(cx, x),
                }
            }
            Event::Wheel { by, .. } if self.hot == Some(Hit::Volume) => {
                status_change(move || status::change_volume(by * 0.02));
            }
            Event::Timer(TIP) => {
                cx.stop_timer(TIP);
                let (Some(hit), Some(place)) = (self.hot, self.placed) else { return };
                let spot = self.spots.iter().find(|s| s.1 == hit).map(|s| s.0);
                let words = self.words_for(hit);
                if let Some(spot) = spot.filter(|_| !words.is_empty()) {
                    let x = place.left + ((spot.left + spot.right) / 2.0) as i32;
                    let dark = fast_common::theme::Theme::current().dark;
                    cx.later(move |hwnd| tip::show(hwnd, &words, x, place.top - 6, dark));
                }
            }
            Event::Timer(TIME) => {
                let now = status::clock(settings::TASKBAR_SECONDS.on());
                if now != self.clock {
                    self.clock = now;
                    cx.redraw();
                }
                self.tell_start(cx);
                // the graphics driver keeps what the first pictures needed, unless it is asked for it
                self.seconds += 1;
                if self.seconds == 10 {
                    cx.later(|_| window::rest());
                }
            }
            Event::Settings => cx.redraw(),
            _ => {}
        }
    }

    fn draggable(&self, _: f32, _: f32) -> bool {
        false
    }

    fn buttons(&self) -> Buttons {
        Buttons::Hidden
    }
}

impl Bar {
    /// Fast Start looks here for the button that its menu belongs to.
    fn tell_start(&self, cx: Context) {
        let place = self.start.0 as usize | (self.start.1 as usize) << 16;
        let _ = unsafe { SetPropW(cx.hwnd, w!("FastStartButton"), Some(HANDLE(place as _))) };
    }
}

/// Changes the volume on a thread of its own, and shows it at once.
fn status_change(change: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        change();
        watch::look_now();
    });
}

/// Shows a bar on every taskbar of Windows' and runs until it is ended. `hide`: Windows' own go meanwhile.
pub fn run(hide: bool) {
    let count = own::find().len().max(1);
    watch::start(hide, |state| {
        let mut bars = BARS.lock().unwrap();
        bars.1 = state.clone();
        for bar in &bars.0 {
            bar.post(Message::State(Box::new(state.clone())));
        }
    });
    let show = |at: usize| {
        let name = if window::aside().is_some() { "Fast Taskbar Test" } else { "Fast Taskbar Bar" };
        let options = Options { name, key: KEY, size: (1200, 48), smallest: (1, 1), video: false };
        window::run_popup(options, move |cx, _| Bar::new(cx, at))
    };
    for at in 1..count {
        std::thread::spawn(move || show(at));
    }
    show(0)
}
