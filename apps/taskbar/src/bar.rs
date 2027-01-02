//! The bar itself: Start, the apps, and on the right what one wants to know at a glance.

use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::process::Command as Run;
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use fast_common::canvas::{Align, CONTROL, Canvas, Image, Rect, inset, rect};
use fast_common::page::{self, Spot};
use fast_common::pictures::{self, Pictures};
use fast_common::shell::Pixels;
use fast_common::window::{self, App, Button, Buttons, Cx, Event, Item, Options, Poster};
use fast_common::{apps, menu, settings};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result, w};

use crate::drag::Ghost;
use crate::kept::{self, Kept, Now};
use crate::pins::{self, Pin};
use crate::status::{self, Network};
use crate::usage::{self, Usage};
use crate::watch::{self, Program, State, Win};
use crate::{KEY, end, flyout, own, panels, tip, tray};

/// The bars that want to hear what the watcher sees, and what it saw last, for a bar that comes later.
static BARS: LazyLock<Mutex<(Vec<Poster<Message>>, State)>> = LazyLock::new(Default::default);
/// The bar on the main screen: Windows' own taskbar there knows the icons of other programs, for every bar.
static FIRST: AtomicIsize = AtomicIsize::new(0);
/// When Windows was last asked which of them there are.
static ASKED: Mutex<Option<Instant>> = Mutex::new(None);
const TIME: usize = 1;
const TIP: usize = 2;
/// An app's button, at 96 dpi, and how narrow it may get.
const WIDE: f32 = 44.0;
const NARROW: f32 = 30.0;
/// With the title of the window next to the icon.
const NAMED: f32 = 168.0;
/// So many seconds after the start the icons for the menus are loaded. Windows sometimes answers with a blank sheet when it
/// is asked for the same icon by many at once, and the bar itself needs them first.
const CALM: u32 = 2;
/// An icon that was dragged out of the arrow's window.
const BESIDE: f32 = 30.0;
/// More windows than anyone picks from a menu.
const MOST: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Start,
    App(usize),
    /// The apps there is no room for.
    More,
    Peek,
    /// One of the icons next to the arrow.
    Kept(usize),
    Usage,
    Language,
    Status,
    Volume,
    Clock,
    Desktop,
}

/// A button that is held, and may be dragged.
struct Drag {
    /// It is an app's. Otherwise an icon next to the arrow.
    app: bool,
    /// The app's key, or what Windows calls the icon: others may come and go meanwhile.
    key: String,
    /// Where the mouse went down, where it is, and how far from the left edge of the button that was.
    from: (f32, f32),
    x: f32,
    grab: f32,
    /// Far enough to be no click.
    moved: bool,
    /// Above or below the bar.
    out: bool,
    ghost: Option<Ghost>,
}

#[derive(Clone, Debug)]
pub enum Do {
    Show(isize),
    Open(String, bool),
    Pin(Arc<Program>),
    Unpin(String),
    Close(Vec<isize>),
    /// The program is ended without being asked.
    End(Vec<isize>, String),
    Tasks,
    /// The small numbers on the right, or no longer.
    Usage,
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
    /// Something is held over the bar, at this place on the screen.
    Over(Option<i32>),
    /// An icon was dragged onto the bar.
    Keep(String, i32),
    Beside(Vec<Kept>, Now),
    Running(Now),
    Usage(Option<Usage>),
    /// The buttons were put into another order on one of the bars.
    Order(Vec<String>),
    /// Icons for the menus.
    Small(Vec<(Arc<str>, Pixels)>),
    /// Something went wrong.
    Words(String),
}

type Context<'a> = &'a Cx<Message>;

/// A button: an app that is pinned, or runs, or both.
struct Shown {
    pin: Option<Pin>,
    program: Arc<Program>,
    windows: Vec<Win>,
    icon: Arc<str>,
    name: String,
    /// What it is known by, also when it is not there for a while.
    key: String,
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
    /// The mouse button is down on it.
    held: Option<Hit>,
    /// The edges of the Start button, for Fast Start.
    start: (f32, f32),
    dpi: f32,
    /// The order the user has dragged the buttons into, by their keys. What isn't in it comes last.
    order: Vec<String>,
    drag: Option<Drag>,
    /// Where the app that is dragged would be dropped.
    to: usize,
    /// Icons of other programs that stay here, whether or not these run.
    kept: Vec<Kept>,
    /// Those whose programs run, and how they look. Only they are shown.
    beside: Vec<Kept>,
    looks: Vec<Option<(Image, f32)>>,
    /// The programs that run, for those icons.
    running: HashSet<String>,
    /// Is an icon behind the arrow? There is no arrow otherwise.
    behind: bool,
    usage: Option<Usage>,
    /// What it was before, for the graphs.
    past: VecDeque<Usage>,
    /// An icon is held over the bar here.
    coming: Option<f32>,
    /// Where those icons end on the right.
    beside_end: f32,
    /// The icons of apps for the menus, and which ones were asked for.
    small: HashMap<Arc<str>, Arc<Pixels>>,
    asked: HashSet<Arc<str>>,
}

/// A number for something that moves, whatever its place is.
fn id(what: &str, key: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    (what, key).hash(&mut hash);
    hash.finish()
}

/// Where a button goes that is dragged with its middle at `middle`, between others that are this wide, from `left` on. They
/// make room once it covers half of them.
fn slot(widths: &[f32], own: f32, left: f32, middle: f32) -> usize {
    let (mut at, mut to) = (left, 0);
    for (i, wide) in widths.iter().enumerate() {
        if middle > at + (wide + own) / 2.0 {
            to = i + 1;
        }
        at += wide;
    }
    to
}

/// Brings the buttons into the order the user wants. One that isn't in it stands next to its like, or at the end.
fn in_order(mut shown: Vec<Shown>, order: &[String]) -> Vec<Shown> {
    if order.is_empty() {
        return shown;
    }
    let place = |s: &Shown| order.iter().position(|o| *o == s.key);
    let new: Vec<Shown> = shown.extract_if(.., |s| place(s).is_none()).collect();
    shown.sort_by_key(place);
    for app in new {
        let like = shown.iter().rposition(|s| s.icon == app.icon);
        shown.insert(like.map_or(shown.len(), |l| l + 1), app);
    }
    shown
}

/// Every few seconds, for all bars at once: which programs run, and if an icon is behind the arrow.
fn look_beside() {
    let mut asked = ASKED.lock().unwrap();
    if asked.is_some_and(|a| a.elapsed() < Duration::from_millis(4500)) {
        return;
    }
    *asked = Some(Instant::now());
    std::thread::spawn(|| {
        let now = kept::now();
        for bar in BARS.lock().unwrap().0.iter() {
            bar.post(Message::Running(now.clone()));
        }
    });
}

fn load_beside() -> Message {
    Message::Beside(kept::load(), kept::now())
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
            held: None,
            start: (0.0, 0.0),
            dpi: unsafe { GetDpiForWindow(cx.hwnd) }.max(96) as f32 / 96.0,
            order: Vec::new(),
            drag: None,
            to: 0,
            kept: Vec::new(),
            beside: Vec::new(),
            looks: Vec::new(),
            running: HashSet::new(),
            behind: false,
            usage: None,
            past: VecDeque::new(),
            coming: None,
            beside_end: 0.0,
            small: HashMap::new(),
            asked: HashSet::new(),
        };
        if at == 0 {
            FIRST.store(cx.hwnd.0 as isize, Relaxed);
        }
        cx.poster.run(load_beside);
        cx.timer(TIME, 1000);
        cx.poster.run(load_pins);
        let mut bars = BARS.lock().unwrap();
        bars.0.push(cx.poster.clone());
        cx.poster.post(Message::State(Box::new(bars.1.clone())));
        bar
    }

    /// The windows this bar shows: unless the user wants it otherwise, the first one has all of them, the others those of
    /// their screen.
    fn arrange(&mut self, cx: Context) {
        let screen = self.state.own.get(self.at).map(|o| o.screen);
        let all = match settings::TASKBAR_SCREENS.value() {
            1 => true,
            2 => self.state.own.len() < 2,
            _ => self.at == 0,
        };
        let mine = |w: &&Win| all || Some(w.screen) == screen;
        let mut shown: Vec<Shown> = Vec::new();
        for pin in &self.pins {
            let icon = pin.place.as_str().into();
            let program = Arc::new(Program::default());
            let (name, key) = (pin.name.clone(), pin.place.clone());
            shown.push(Shown { pin: Some(pin.clone()), program, windows: Vec::new(), icon, name, key });
        }
        let apart = settings::TASKBAR_APART.on();
        let mut unknown = Vec::new();
        for window in self.state.windows.iter().filter(mine) {
            let key = window.program.key();
            let like = |s: &Shown| match &s.pin {
                Some(pin) => pin.is(&window.program),
                None => s.program.key() == key,
            };
            if let Some(at) = shown.iter().position(like) {
                let first = &mut shown[at];
                if !apart || first.windows.is_empty() {
                    first.program = window.program.clone();
                    first.windows.push(window.clone());
                    continue;
                }
                let app = Shown {
                    pin: first.pin.clone(),
                    program: window.program.clone(),
                    windows: vec![window.clone()],
                    icon: first.icon.clone(),
                    name: first.name.clone(),
                    key: format!("{}\n{}", first.key, window.window),
                };
                let last = shown.iter().rposition(like).unwrap_or(at);
                shown.insert(last + 1, app);
                continue;
            }
            let place = pins::place_of(&window.program);
            let name = self.names.iter().find(|n| n.0 == place).map(|n| n.1.clone());
            if name.is_none() && !unknown.contains(&place) {
                unknown.push(place.clone());
            }
            let name = name.unwrap_or_else(|| window.title.clone());
            let (program, windows) = (window.program.clone(), vec![window.clone()]);
            shown.push(Shown { pin: None, program, windows, icon: place.as_str().into(), name, key: place });
        }
        self.shown = in_order(shown, &self.order);
        if self.seconds >= CALM {
            self.load_small(cx);
        }
        if !unknown.is_empty() {
            cx.poster.run(move || {
                let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                Message::Names(unknown.into_iter().map(|p| (p.clone(), pins::name_of(&p))).collect())
            });
        }
    }

    /// The icons of new apps for the menus.
    fn load_small(&mut self, cx: Context) {
        let side = (menu::PICTURE * self.dpi).round() as u32;
        let icons = self.shown.iter().map(|s| &s.icon).filter(|i| !i.is_empty());
        let new: Vec<Arc<str>> = icons.filter(|i| !self.asked.contains(*i)).cloned().collect();
        if !new.is_empty() {
            self.asked.extend(new.iter().cloned());
            cx.poster.run(move || {
                let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                Message::Small(
                    new.into_iter()
                        .filter_map(|i| {
                            let pixels = pictures::load(&i, side).or_else(|| pictures::load(&i, side))?;
                            Some((i, pixels))
                        })
                        .collect(),
                )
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
            Message::Icons(icons, chosen) => self.show_icons(cx, icons, chosen),
            Message::Words(words) => {
                if let Some(place) = self.placed {
                    let x = place.left + self.left_of(Hit::Clock) as i32;
                    let dark = fast_common::theme::Theme::current().dark;
                    cx.later(move |hwnd| tip::show(hwnd, &words, x, place.top - 6, dark));
                }
            }
            Message::Small(icons) => {
                self.small.extend(icons.into_iter().map(|(name, pixels)| (name, Arc::new(pixels))));
                return;
            }
            Message::Over(x) => {
                let left = self.placed.map_or(0, |p| p.left);
                self.coming = x.map(|x| (x - left) as f32);
            }
            Message::Keep(id, x) => {
                let at = self.beside_slot((x - self.placed.map_or(0, |p| p.left)) as f32, self.beside.len());
                let mut ids: Vec<String> = self.beside.iter().map(|k| k.id.clone()).collect();
                ids.insert(at, id);
                self.keep(ids);
            }
            Message::Beside(beside, running) => {
                self.looks.clear();
                (self.kept, self.running, self.behind) = (beside, running.running, running.behind);
                self.beside = self.running_ones();
            }
            Message::Running(Now { running, behind }) => {
                self.running = running;
                let beside = self.running_ones();
                if beside == self.beside && behind == self.behind {
                    return;
                }
                self.looks.clear();
                (self.beside, self.behind) = (beside, behind);
            }
            Message::Usage(usage) => {
                match usage {
                    Some(usage) => {
                        self.past.push_back(usage);
                        if self.past.len() > usage::PAST {
                            self.past.pop_front();
                        }
                    }
                    None => self.past.clear(),
                }
                // a graph moves on even when nothing changed
                if usage == self.usage && (usage.is_none() || settings::TASKBAR_USAGE_LOOK.value() != 2) {
                    return;
                }
                self.usage = usage;
            }
            Message::Order(order) => {
                self.order = order;
                self.arrange(cx);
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

    /// An icon goes when its program does, and has its place again when that is back.
    fn running_ones(&self) -> Vec<Kept> {
        self.kept.iter().filter(|k| k.runs(&self.running)).cloned().collect()
    }

    /// Other icons of other programs stay on the bar, or in another order.
    fn keep(&mut self, ids: Vec<String>) {
        // those that can't be seen now keep their places
        let all: Vec<String> = self.kept.iter().map(|k| k.id.clone()).collect();
        let seen: Vec<&String> = self.beside.iter().map(|k| &k.id).collect();
        let ids = kept::merged(&all, &seen, ids);
        // in the right order at once; what is new needs a moment
        self.looks.clear();
        self.beside.retain(|k| ids.contains(&k.id));
        self.beside.sort_by_key(|k| ids.iter().position(|i| *i == k.id));
        // every bar has them
        std::thread::spawn(move || {
            kept::save(&ids);
            let (beside, now) = (kept::load(), kept::now());
            for bar in BARS.lock().unwrap().0.iter() {
                bar.post(Message::Beside(beside.clone(), now.clone()));
            }
        });
    }

    /// Which place between the icons next to the arrow a point belongs to, if there are so many of them.
    fn beside_slot(&self, x: f32, count: usize) -> usize {
        let wide = BESIDE * self.dpi;
        let left = self.beside_end - (count + 1) as f32 * wide;
        (((x - left) / wide).floor().max(0.0) as usize).min(count)
    }

    /// Puts a button at another place, and remembers that.
    fn move_app(&mut self, from: usize, to: usize) {
        if from == to || from >= self.shown.len() || to >= self.shown.len() {
            return;
        }
        let app = self.shown.remove(from);
        self.shown.insert(to, app);
        self.order = self.shown.iter().map(|s| s.key.clone()).collect();
        for (at, bar) in BARS.lock().unwrap().0.iter().enumerate() {
            if at != self.at {
                bar.post(Message::Order(self.order.clone()));
            }
        }
        let mut pins: Vec<Pin> = Vec::new();
        for pin in self.shown.iter().filter_map(|s| s.pin.as_ref()) {
            if !pins.contains(pin) {
                pins.push(pin.clone());
            }
        }
        if pins != self.pins {
            self.pins = pins.clone();
            self.change_pins(move || pins::save(&pins));
        }
    }

    /// The mouse moved while something is held. True if that is dragged now.
    fn dragged(&mut self, cx: Context, x: f32, y: f32) -> bool {
        let Some(drag) = &mut self.drag else { return false };
        let far = flyout::FAR * self.dpi;
        let bar = self.placed.unwrap_or_default();
        let mouse = POINT { x: bar.left + x as i32, y: bar.top + y as i32 };
        drag.x = x;
        if !drag.moved && ((x - drag.from.0).abs() > far || (y - drag.from.1).abs() > far * 2.0) {
            drag.moved = true;
            cx.stop_timer(TIP);
            cx.later(tip::hide);
            let picture = self.beside.iter().find(|k| !drag.app && k.id == drag.key).and_then(|k| k.picture.as_ref());
            drag.ghost = picture.and_then(|p| Ghost::new(p, mouse));
        }
        let high = (bar.bottom - bar.top) as f32;
        drag.out = y < -8.0 * self.dpi || y > high + 8.0 * self.dpi;
        if let Some(ghost) = &drag.ghost {
            ghost.follow(mouse);
            self.coming = (!drag.out).then_some(x);
        }
        cx.redraw();
        true
    }

    /// The button is up: it was a click, or what was dragged stays here.
    fn dropped(&mut self, cx: Context, drag: Drag, x: f32, y: f32) {
        self.coming = None;
        if !drag.moved {
            if let Some(hit @ (Hit::App(_) | Hit::Kept(_))) = page::hit(&self.spots, x, y)
                && self.key_of(hit) == Some(&drag.key)
            {
                self.pressed(cx, hit);
            }
        } else if drag.app {
            if let Some(from) = self.shown.iter().position(|s| s.key == drag.key) {
                self.move_app(from, self.to);
            }
        } else {
            let mut ids: Vec<String> = self.beside.iter().map(|k| k.id.clone()).filter(|i| *i != drag.key).collect();
            if !drag.out {
                ids.insert(self.beside_slot(x, ids.len()), drag.key);
            }
            self.keep(ids);
        }
    }

    fn key_of(&self, hit: Hit) -> Option<&String> {
        match hit {
            Hit::App(at) => Some(&self.shown.get(at)?.key),
            Hit::Kept(at) => Some(&self.beside.get(at)?.id),
            _ => None,
        }
    }

    fn kept_clicked(&self, cx: Context, at: usize, right: bool) {
        let Some(kept) = self.beside.get(at) else { return };
        let (name, poster) = (kept.name.clone(), cx.poster.clone());
        cx.later(tip::hide);
        tray::click_kept(FIRST.load(Relaxed), kept.id.clone(), right, move || {
            poster.post(Message::Words(format!("{name} has no icon there now. It may not be running.")));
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
            Do::Close(windows) => {
                for window in windows {
                    let _ = unsafe { PostMessageW(Some(hwnd(window)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
                }
            }
            Do::End(windows, path) => {
                let poster = cx.poster.clone();
                std::thread::spawn(move || {
                    if !end::end(&windows, &path) {
                        let words = "Windows doesn’t let it be ended. It may run as administrator.";
                        poster.post(Message::Words(words.into()));
                    }
                });
            }
            Do::Usage => settings::TASKBAR_USAGE.set(!settings::TASKBAR_USAGE.on() as u32),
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
                let items = several.iter().take(MOST).map(|w| self.line_of(app, w)).collect();
                self.menu(cx, items, self.left_of(Hit::App(at)));
            }
        }
    }

    fn line_of(&self, app: &Shown, window: &Win) -> Item<Do> {
        let mut title: String = window.title.chars().take(70).collect();
        if title.len() < window.title.len() {
            title.push('…');
        }
        Item::new(title.replace('&', "&&").replace('\t', " "), Do::Show(window.window))
            .symbol("\u{E737}")
            .picture(self.small.get(&app.icon).cloned())
            .marked(window.window == self.state.front)
    }

    fn app_menu(&self, cx: Context, at: usize) {
        let Some(app) = self.shown.get(at) else { return };
        // the windows say which app it is, and without any the first line does
        let mut items: Vec<Item<Do>> = app.windows.iter().take(MOST).map(|w| self.line_of(app, w)).collect();
        if !app.windows.is_empty() {
            items.push(Item::line());
        }
        let place = app.icon.to_string();
        let (words, picture) = match app.windows[..] {
            [] => (format!("Open {}", app.name.replace('&', "&&")), self.small.get(&app.icon).cloned()),
            _ => ("Open another one".into(), None),
        };
        let open = Item::new(words, Do::Open(place.clone(), false)).symbol("\u{E8A7}").picture(picture);
        items.push(open.when(!place.is_empty()));
        if !place.starts_with(pins::APPS) {
            let administrator = Item::new("Run as administrator", Do::Open(place.clone(), true));
            items.push(administrator.symbol("\u{EA18}").when(!place.is_empty()));
        }
        items.push(Item::line());
        match &app.pin {
            Some(pin) => items.push(Item::new("Unpin", Do::Unpin(pin.place.clone())).symbol("\u{E77A}")),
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
            Item::new("Show how busy the PC is", Do::Usage).symbol("\u{E9D2}").marked(settings::TASKBAR_USAGE.on()),
            Item::line(),
            Item::new("Settings", Do::Settings).symbol("\u{E713}"),
        ];
        self.menu(cx, items, x);
    }

    /// The icons of other programs. A click does what it does on the icon, and so does the right button.
    fn show_icons(&self, cx: Context, icons: Vec<tray::Icon>, chosen: Sender<tray::Choice>) {
        let Some(area) = self.placed else { return };
        let middle = self.spots.iter().find(|s| s.1 == Hit::Peek).map_or(0.0, |s| (s.0.left + s.0.right) / 2.0);
        let poster = cx.poster.clone();
        let ids: Vec<Option<String>> = icons.iter().map(|i| i.id.clone()).collect();
        cx.later(move |hwnd| {
            tip::hide(hwnd);
            let to = poster.clone();
            let over = Box::new(move |x| {
                to.post(Message::Over(x));
            });
            let choice = match flyout::choose(hwnd, icons, area.left + middle as i32, area, over) {
                flyout::Done::Click(at, right) => Some((at, right)),
                flyout::Done::Keep(at, x) => {
                    if let Some(id) = ids.into_iter().nth(at).flatten() {
                        poster.post(Message::Keep(id, x));
                    }
                    None
                }
                flyout::Done::Closed => None,
            };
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
                let item = Item::new(app.name.replace('&', "&&"), Do::Open(app.icon.to_string(), false));
                vec![item.symbol("\u{E8A7}").picture(self.small.get(&app.icon).cloned())]
            }
            windows => windows.iter().map(|w| self.line_of(app, w)).collect(),
        };
        self.menu(cx, hidden.flat_map(line).take(MOST).collect(), self.left_of(Hit::More));
    }

    fn pressed(&mut self, cx: Context, hit: Hit) {
        match hit {
            Hit::Start => press(&[VK_LWIN]),
            Hit::App(at) if unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0 => self.another(at),
            Hit::App(at) => self.app_clicked(cx, at),
            Hit::More => self.more_menu(cx),
            Hit::Kept(at) => self.kept_clicked(cx, at, false),
            Hit::Peek => {
                let poster = cx.poster.clone();
                let here = self.beside.iter().map(|k| k.id.clone()).collect();
                tray::open(FIRST.load(Relaxed), here, move |icons, chosen| {
                    poster.post(Message::Icons(icons, chosen));
                });
            }
            Hit::Usage => self.carry_out(cx, Do::Tasks),
            Hit::Language => press(&[VK_LWIN, VK_SPACE]),
            Hit::Status | Hit::Volume => self.panel(VK_A),
            Hit::Clock => self.panel(VK_N),
            Hit::Desktop => press(&[VK_LWIN, VK_D]),
        }
    }

    /// One of Windows' panels, on the screen of this bar.
    fn panel(&self, key: VIRTUAL_KEY) {
        let front = unsafe { GetForegroundWindow() }.0 as isize;
        press(&[VK_LWIN, key]);
        if let Some(place) = self.placed.filter(|_| self.state.own.len() > 1) {
            panels::bring(front, place);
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
            Hit::Kept(at) => self.beside.get(at).map_or(String::new(), |k| k.name.clone()),
            Hit::Usage => self.usage.map_or(String::new(), |u| u.words()),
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
        c.round_box(area, CONTROL, c.theme.text, 0.1 * hot);
        self.spots.push((area, hit));
        (area, area.left)
    }

    fn right_side(&mut self, c: &Canvas) -> Result<f32> {
        let (d, t) = (c.dpi, c.theme);
        let mut right = c.width;
        // a thin strip in the corner, where the mouse can be thrown
        let corner = rect(c.width - 6.0 * d, 0.0, c.width, c.height);
        if self.hot == Some(Hit::Desktop) {
            c.fill(corner, t.text, 0.2);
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
        self.beside_end = right;
        right = self.beside(c, right);
        if self.behind {
            let (area, next) = self.item(c, right, 26.0, Hit::Peek);
            c.symbol("\u{E70E}", area, 10.0, t.dim)?;
            right = next;
        }
        if let Some(usage) = self.usage {
            right = self.usage_cells(c, right, usage)?;
        }
        Ok(right)
    }

    /// Small: there to be looked at, not to be seen. Only what is nearly full is red.
    fn usage_cells(&mut self, c: &Canvas, right: f32, usage: Usage) -> Result<f32> {
        let (d, t) = (c.dpi, c.theme);
        let cells = usage.cells();
        let count = cells.len() as f32;
        let look = settings::TASKBAR_USAGE_LOOK.value();
        let width = match look {
            1 => 104.0,
            2 => count * 50.0 + 6.0,
            _ => count * 36.0 + 6.0,
        };
        let (area, next) = self.item(c, right - 4.0 * d, width, Hit::Usage);
        let middle = ((area.top + area.bottom) / 2.0).round();
        // a box, by how far it is from the left and from the middle
        let place = |x: f32, y: f32, wide: f32, high: f32| {
            let (left, top) = (area.left + x * d, middle + y * d);
            rect(left, top, left + wide * d, top + high * d)
        };
        for (at, cell) in cells.iter().enumerate() {
            let (line, part) = (at as f32, cell.part as f32 / 100.0);
            let full = cell.part >= 90;
            let ink = if full {
                t.bad
            } else if t.dark {
                cell.inks.0
            } else {
                cell.inks.1
            };
            let words = if full { t.bad } else { t.text };
            match look {
                1 => {
                    let high = 12.0;
                    let top = (line - count / 2.0) * high;
                    let (from, long) = (36.0, 36.0);
                    c.line_in(cell.name, place(8.0, top, 28.0, high), 9.0, false, Align::Left, t.dim)?;
                    c.round_box(place(from, top + 4.0, long, 4.0), 2.0, t.text, 0.14);
                    // at least its round end, or a little would look like nothing
                    let filled = if cell.part == 0 { 0.0 } else { (long * part).max(4.0) };
                    c.round_box(place(from, top + 4.0, filled, 4.0), 2.0, ink, 1.0);
                    let number = place(from + long, top, 24.0, high);
                    c.line_in(&format!("{}", cell.part), number, 9.5, full, Align::Right, words)?;
                }
                2 => {
                    let left = 3.0 + line * 50.0;
                    let frame = place(left + 2.0, -17.0, 46.0, 34.0);
                    c.round_box(frame, 5.0, t.text, 0.06);
                    let past: Vec<u32> = self.past.iter().filter_map(|u| Some(u.cells().get(at)?.part)).collect();
                    let first = usage::PAST - past.len().min(usage::PAST);
                    let along = |i: usize| (first + i) as f32 / (usage::PAST - 1) as f32;
                    let line: Vec<(f32, f32)> =
                        past.iter().enumerate().map(|(i, v)| (along(i), *v as f32 / 100.0)).collect();
                    c.graph(place(left + 3.0, 0.0, 44.0, 16.0), &line, ink, 1.25, 0.4)?;
                    c.line_in(cell.name, place(left + 6.0, -16.0, 24.0, 14.0), 8.5, false, Align::Left, t.dim)?;
                    let number = place(left + 20.0, -16.0, 24.0, 14.0);
                    c.line_in(&format!("{}", cell.part), number, 10.0, true, Align::Right, words)?;
                }
                _ => {
                    let left = 3.0 + line * 36.0;
                    let (ring, radius) = ((area.left + (left + 18.0) * d, middle - 5.0 * d), 12.5 * d);
                    c.arc(ring, radius, 1.0, 2.75, t.text, 0.13)?;
                    if cell.part > 0 {
                        c.arc(ring, radius, part, 2.75, ink, 1.0)?;
                    }
                    let number = place(left, -13.0, 36.0, 16.0);
                    c.line_in(&format!("{}", cell.part), number, 10.0, true, Align::Centre, words)?;
                    c.line_in(cell.name, place(left, 9.0, 36.0, 10.0), 7.5, false, Align::Centre, t.dim)?;
                }
            }
        }
        Ok(next)
    }

    /// The icons of other programs that stay here, with room for the one that is held over them.
    fn beside(&mut self, c: &Canvas, end: f32) -> f32 {
        let d = c.dpi;
        while self.looks.len() < self.beside.len() {
            let picture = self.beside[self.looks.len()].picture.as_ref();
            let look = picture.and_then(|(w, h, p)| Some((c.image(*w, *h, p).ok()?, flyout::lightness(p))));
            self.looks.push(look);
        }
        let dragged = self.drag.as_ref().filter(|d| d.moved && !d.app).map(|d| d.key.as_str());
        let here: Vec<usize> = (0..self.beside.len()).filter(|i| Some(&*self.beside[*i].id) != dragged).collect();
        let gap = self.coming.map(|x| self.beside_slot(x, here.len()));
        let wide = BESIDE * d;
        let count = here.len() + gap.is_some() as usize;
        let left = end - count as f32 * wide;
        let cell = |x: f32| rect(x.round(), 4.0 * d, (x + wide).round(), c.height - 4.0 * d);
        if let Some(gap) = gap {
            let x = c.slide(id("gap", ""), left + gap as f32 * wide, 400.0 * d);
            c.round_box(inset(cell(x), 1.0 * d), CONTROL, c.theme.accent, 0.3);
        }
        for (place, at) in here.into_iter().enumerate() {
            let place = place + gap.is_some_and(|g| place >= g) as usize;
            let (kept, hit) = (&self.beside[at], Hit::Kept(at));
            let to = left + place as f32 * wide;
            let area = cell(c.slide(id("beside", &kept.id), to, 400.0 * d));
            let hot = c.fade_of(id("beside hot", &kept.id), self.hot == Some(hit));
            let held = c.fade_of(id("beside held", &kept.id), self.held == Some(hit));
            c.round_box(area, CONTROL, c.theme.text, 0.1 * hot);
            let middle = ((area.left + area.right) / 2.0, (area.top + area.bottom) / 2.0);
            let half = 8.0
                * d
                * (1.0 + 0.06 * hot - 0.14 * held)
                * (0.6 + 0.4 * c.arrives(id("beside new", &kept.id), self.seconds == 0));
            match &self.looks[at] {
                Some(look) => flyout::draw_icon(c, look, middle, half, 1.0),
                None => drop(c.symbol("\u{ECAA}", area, 15.0, c.theme.text)),
            }
            self.spots.push((cell(to), hit));
        }
        left
    }

    fn start_button(&mut self, c: &Canvas, left: f32) -> f32 {
        let (d, t) = (c.dpi, c.theme);
        let there = rect(left, 4.0 * d, left + WIDE * d, c.height - 4.0 * d);
        let slid = c.slide(id("start", ""), left, 400.0 * d).round();
        let area = rect(slid, there.top, slid + there.right - there.left, there.bottom);
        c.round_box(area, CONTROL, t.text, 0.1 * c.fade_of(id("start hot", ""), self.hot == Some(Hit::Start)));
        let (x, y) = (((area.left + area.right) / 2.0).round(), ((area.top + area.bottom) / 2.0).round());
        let (side, gap) = ((8.0 * d).round(), (1.0 * d).round());
        for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            let (a, b) = (x + sx * gap, y + sy * gap);
            let pane = rect(a.min(a + sx * side), b.min(b + sy * side), a.max(a + sx * side), b.max(b + sy * side));
            c.round_box(pane, 2.0, t.accent, 1.0);
        }
        let area = there; // what a click means doesn't wait for the picture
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
        let part = |what: &str, on: bool| c.fade_of(id(what, &app.key), on);
        let lifted = self.drag.as_ref().is_some_and(|d| d.moved && d.app && d.key == app.key);
        let hot = part("hot", lifted || self.hot == Some(Hit::App(at)));
        let held = part("held", !lifted && self.held == Some(Hit::App(at)));
        let new = c.arrives(id("new", &app.key), self.seconds == 0);
        c.round_box(area, CONTROL, t.text, 0.07 * hot + 0.1 * part("open", front) + 0.08 * part("lifted", lifted));
        if calling {
            c.round_box(area, CONTROL, t.bad, 0.25);
        }
        let side = (24.0 * d).round();
        let left = if named { area.left + 10.0 * d } else { (area.left + area.right - side) / 2.0 }.round();
        let top = ((area.top + area.bottom - side) / 2.0).round();
        let place = rect(left, top, left + side, top + side);
        // it comes a little closer under the mouse, and gives way when it is pressed
        let lively = inset(place, side * (0.09 * held - 0.05 * hot + 0.25 * (1.0 - new)));
        match self.pictures.get(&app.icon, side as u32) {
            Some(image) => c.draw_image(&image, lively, new),
            None if app.icon.is_empty() => c.symbol("\u{E737}", place, 16.0, t.dim)?,
            None => {}
        }
        if named {
            let title = app.windows.iter().find(|w| w.window == self.state.front).or(app.windows.first());
            let words = rect(place.right + 8.0 * d, area.top, area.right - 6.0 * d, area.bottom);
            c.line_in(title.map_or(&app.name, |w| &w.title), words, 12.0, false, Align::Left, t.text)?;
        }
        if !app.windows.is_empty() {
            let several = app.windows.len() > 1;
            let half = (3.0 + 6.0 * part("front", front)) * part("runs", true) * d;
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
        self.dpi = d;
        self.spots.clear();
        // frosted glass from side to side, with a thin light edge
        c.frosted(rect(0.0, 0.0, c.width, c.height), 0.0);
        c.fill(rect(0.0, 0.0, c.width, 1.0), t.text, 0.1);
        let next = self.right_side(c)?;
        let end = next - 6.0 * d;
        let (middle, names) = (settings::TASKBAR_PLACE.on(), settings::TASKBAR_NAMES.on());
        let named = |app: &Shown| names && !app.windows.is_empty();
        let begin = 6.0 * d + (WIDE + 2.0) * d;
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
        let first = 6.0 * d;
        let left = if middle { ((c.width - long) / 2.0).min(end - long).max(first) } else { first };
        let mut x = self.start_button(c, left.round());
        // the one that is dragged goes with the mouse, and the others make room for it
        let mut row: Vec<usize> = (0..self.room).collect();
        let drag = self.drag.as_ref().filter(|d| d.moved && d.app);
        let dragged = drag.and_then(|g| {
            let at = row.iter().position(|i| self.shown[*i].key == g.key)?;
            Some((at, (g.x - g.grab).clamp(x - 8.0 * d, (end - width(&self.shown[at])).max(x))))
        });
        if let Some((at, left)) = dragged {
            row.retain(|i| *i != at);
            let widths: Vec<f32> = row.iter().map(|i| width(&self.shown[*i]) + gap).collect();
            let own = width(&self.shown[at]) + gap;
            self.to = slot(&widths, own, x, left + own / 2.0);
            row.insert(self.to, at);
        }
        let mut last = None;
        for at in row {
            let wide = width(&self.shown[at]);
            let place = id("place", &self.shown[at].key);
            let held = dragged.filter(|g| g.0 == at).map(|g| g.1);
            // once it is let go, it slides from where it was held
            let left = if let Some(held) = held { c.slide(place, held, 0.0) } else { c.slide(place, x, 400.0 * d) };
            let area = rect(left.round(), 4.0 * d, (left + wide).round(), c.height - 4.0 * d);
            let named = named(&self.shown[at]) && wide > 70.0 * d;
            if held.is_some() {
                last = Some((at, area, named));
            } else {
                self.app(c, at, area, named)?;
            }
            self.spots.push((rect(x - gap / 2.0, 0.0, x + wide + gap / 2.0, c.height), Hit::App(at)));
            x += wide + gap;
        }
        if let Some((at, area, named)) = last {
            self.app(c, at, area, named)?;
        }
        if self.room < self.shown.len() {
            let area = rect(x, 4.0 * d, x + (NARROW - 2.0) * d, c.height - 4.0 * d);
            c.round_box(area, CONTROL, t.text, 0.1 * c.fade("more", area, self.hot == Some(Hit::More)));
            c.symbol("\u{E712}", area, 14.0, t.text)?;
            self.spots.push((area, Hit::More));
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
                if self.dragged(cx, x, y) {
                    return;
                }
                let hot = page::hit(&self.spots, x, y);
                if hot != self.hot {
                    self.hot = hot;
                    cx.later(tip::hide);
                    cx.timer(TIP, 500);
                    cx.redraw();
                }
            }
            Event::Leave => {
                (self.hot, self.held) = (None, None);
                cx.stop_timer(TIP);
                cx.later(tip::hide);
                cx.redraw();
            }
            Event::Down { button: Button::Left, x, y, .. } => {
                cx.stop_timer(TIP);
                cx.later(tip::hide);
                let hit = page::hit(&self.spots, x, y);
                self.held = hit;
                cx.redraw();
                // the arrow closes what it opened
                let open = flyout::close();
                if let Some(hit @ (Hit::App(_) | Hit::Kept(_))) = hit
                    && let Some(key) = self.key_of(hit).cloned()
                {
                    let left = self.left_of(hit);
                    let (app, ghost) = (matches!(hit, Hit::App(_)), None);
                    let drag = Drag { app, key, from: (x, y), x, grab: x - left, moved: false, out: false, ghost };
                    self.drag = Some(drag);
                    return cx.capture();
                }
                if let Some(hit) = hit.filter(|h| !open || *h != Hit::Peek) {
                    self.pressed(cx, hit);
                }
            }
            Event::Up { button: Button::Left, x, y } => {
                self.held = None;
                if let Some(drag) = self.drag.take() {
                    self.dropped(cx, drag, x, y);
                    cx.release();
                }
                cx.redraw();
            }
            // something else took the mouse: all stays where it was
            Event::Lost => {
                if self.drag.take().is_some() {
                    (self.held, self.coming) = (None, None);
                    cx.redraw();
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
                    Some(Hit::Kept(at)) => self.kept_clicked(cx, at, true),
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
                if self.seconds == CALM {
                    self.load_small(cx);
                }
                if self.seconds == 10 {
                    cx.later(|_| window::rest());
                }
                if self.placed.is_some() {
                    look_beside();
                    usage::look(|usage| {
                        for bar in BARS.lock().unwrap().0.iter() {
                            bar.post(Message::Usage(usage));
                        }
                    });
                }
            }
            Event::Settings => {
                self.arrange(cx);
                cx.redraw();
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_a_button_is_dropped() {
        let widths = [44.0; 3]; // without the one that is dragged, which is as wide
        let at = |middle| slot(&widths, 44.0, 100.0, middle);
        // where it is, and up to half of the next one
        assert_eq!([122.0, 143.0].map(at), [0, 0]);
        assert_eq!([145.0, 166.0, 187.0].map(at), [1, 1, 1]);
        assert_eq!([0.0, 190.0, 5000.0].map(at), [0, 2, 3]);
        assert_eq!(slot(&[], 44.0, 100.0, 500.0), 0);
    }

    #[test]
    fn order_of_the_user() {
        let app = |icon: &str, key: &str| Shown {
            pin: None,
            program: Default::default(),
            windows: Vec::new(),
            icon: icon.into(),
            name: String::new(),
            key: key.into(),
        };
        let keys = |shown: Vec<Shown>| shown.into_iter().map(|s| s.key).collect::<Vec<_>>();
        let all = || vec![app("a", "a"), app("a", "a\n1"), app("b", "b"), app("c", "c")];
        assert_eq!(keys(in_order(all(), &[])), ["a", "a\n1", "b", "c"]);
        // another window of the same app stands next to it, something new at the end
        assert_eq!(keys(in_order(all(), &["b".into(), "gone".into(), "a".into()])), ["b", "a", "a\n1", "c"]);
    }
}
