//! Fast Taskbar: a clean taskbar in the place of Windows' own. `watch.rs` knows the windows, `bar.rs` is the bar,
//! `own.rs` hides Windows' own and brings it back. This file is the window with its settings.
#![windows_subsystem = "windows"]

mod bar;
mod drag;
mod end;
mod flyout;
mod kept;
mod own;
mod panels;
mod pins;
mod status;
mod tip;
mod tray;
mod usage;
mod watch;

use fast_common::canvas::{Canvas, Image};
use fast_common::page::{self, Page, Spot, TabItem};
use fast_common::resident::TASKBAR as RESIDENT;
use fast_common::theme::Choice;
use fast_common::window::{self, App, Button, Cx, Event, Key, Options, TITLE};
use fast_common::{apps, settings, shell, update};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
use windows::core::Result;

pub const KEY: &str = "Software\\Akulav\\Fast Taskbar";

/// Windows of this program, which includes the menus it opens.
pub fn is_ours(window: HWND) -> bool {
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process == std::process::id()
}

/// Starts or ends the bar, whichever the user wants by now. One after the other: two quick clicks must not overtake
/// each other.
fn follow() {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock();
    if settings::TASKBAR_ON.on() && own::fits() {
        RESIDENT.start_with_windows();
        RESIDENT.start();
    } else {
        RESIDENT.quit();
        own::show(&own::find(), true);
    }
}

/// Another bar takes the place of this one.
pub fn again() -> ! {
    if let Ok(program) = std::env::current_exe() {
        let _ = std::process::Command::new(program).args(std::env::args_os().skip(1)).spawn();
    }
    window::leave()
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Settings,
    About,
}

#[derive(Clone, PartialEq)]
enum Hit {
    Tab(Tab),
    /// One of the settings, and its new value.
    Set(usize, u32),
    Theme(Choice),
    Author,
    Project,
    Launcher,
}

const ALL: [settings::Setting; 8] = [
    settings::TASKBAR_ON,
    settings::TASKBAR_PLACE,
    settings::TASKBAR_SCREENS,
    settings::TASKBAR_APART,
    settings::TASKBAR_NAMES,
    settings::TASKBAR_SECONDS,
    settings::TASKBAR_USAGE,
    settings::TASKBAR_USAGE_LOOK,
];

struct Settings {
    tab: Tab,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    icon: Option<Image>,
    fits: bool,
}

impl Settings {
    fn press(&mut self, cx: &Cx<()>, hit: Hit) {
        match hit {
            Hit::Tab(tab) => (self.tab, self.hot) = (tab, None),
            Hit::Set(which, value) => {
                ALL[which].set(value); // the bar hears of it
                if which == 0 {
                    cx.poster.run(follow);
                }
            }
            Hit::Theme(choice) => cx.later(move |_| choice.save()),
            Hit::Author => shell::open(update::AUTHOR),
            Hit::Project => shell::open(update::PROJECT),
            Hit::Launcher => apps::open_launcher(),
        }
        cx.redraw();
    }

    fn key(&mut self, cx: &Cx<()>, key: Key) {
        match key.code {
            VK_TAB if key.ctrl => self.tab = if self.tab == Tab::About { Tab::Settings } else { Tab::About },
            VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
            VK_ESCAPE => cx.close(),
            VK_RETURN | VK_SPACE => {
                if let Some(hit) = self.hot.clone() {
                    self.press(cx, hit);
                }
            }
            _ => return,
        }
        cx.redraw();
    }
}

impl App for Settings {
    type Message = ();

    fn draw(&mut self, c: &Canvas) -> Result<()> {
        let tab = |tab, symbol, name| TabItem { symbol, name, open: self.tab == tab, action: Hit::Tab(tab) };
        let tabs = [tab(Tab::Settings, "\u{E713}", "Settings"), tab(Tab::About, "\u{EB52}", "About")];
        let mut p = Page::new(c, "Fast Taskbar", &tabs, self.hot.clone(), TITLE * c.dpi, None, Hit::Author)?;
        p.scrolled(self.tab as u32, |p| {
        match self.tab {
            Tab::Settings => {
                p.title("Settings")?;
                if !self.fits {
                    p.card(
                        "Not with a taskbar that hides",
                        "Windows’ own taskbar hides by itself, or stands at the side. Fast Taskbar needs one that stays at \
                         the top or the bottom: change that in Windows’ settings first.",
                        0.0,
                    )?;
                }
                for (which, setting) in ALL.iter().enumerate() {
                    p.setting(setting, setting.value(), |value| Hit::Set(which, value))?;
                }
                p.theme(Hit::Theme)?;
                p.card(
                    "Good to know",
                    "Drag the apps into the order you like. Right-click one to pin it, or to close its windows. A click with \
                     the middle button opens another one. The wheel over the loudspeaker changes the volume.",
                    0.0,
                )?;
                p.card(
                    "Icons of other programs",
                    "The small arrow shows them: click one, or right-click it for its own menu. Drag one onto the taskbar \
                     and it stays there, next to the arrow. Drag it off again, and it is behind the arrow as before. \
                     They look as Windows last kept them, so small signs on them, such as for new messages, are not shown.",
                    0.0,
                )?;
            }
            Tab::About => p.about(
                "Fast Taskbar",
                "Your windows, the time, and nothing else",
                "windows-rs",
                self.icon.as_ref(),
                [Hit::Author, Hit::Project, Hit::Launcher],
            )?,
        }
        Ok(())
        })?;
        self.spots = p.spots;
        Ok(())
    }

    fn event(&mut self, event: Event<()>, cx: &Cx<()>) {
        match event {
            Event::Key(key) => self.key(cx, key),
            Event::Move(x, y) => {
                let hot = page::hit(&self.spots, x, y);
                if hot != self.hot {
                    self.hot = hot;
                    cx.redraw();
                }
            }
            Event::Leave if self.hot.take().is_some() => cx.redraw(),
            Event::Down { button: Button::Left, x, y, .. } => {
                if let Some(hit) = page::hit(&self.spots, x, y) {
                    self.press(cx, hit);
                }
            }
            Event::Active(true) => {
                self.fits = own::fits();
                cx.redraw();
            }
            Event::Message(()) | Event::Settings => cx.redraw(),
            _ => {}
        }
    }

    fn draggable(&self, x: f32, y: f32) -> bool {
        page::hit(&self.spots, x, y).is_none()
    }
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    match arguments.next().unwrap_or_default().as_str() {
        "--bar" => {
            if window::aside().is_some() {
                return bar::run(false); // only looked at in a test, next to the one in use
            }
            // the setup starts it too, and doesn't know what the user chose
            if (!settings::TASKBAR_ON.on() && update::installed_in().is_some()) || !own::fits() {
                return;
            }
            // it may just be ending, to begin anew
            for _ in 0..20 {
                if RESIDENT.window().is_none() {
                    RESIDENT.start_with_windows();
                    return bar::run(own::guarded());
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        "--guard" => {
            if let Some(process) = arguments.next().and_then(|a| a.parse().ok()) {
                own::guard(process);
            }
        }
        "--follow" => follow(),
        // called by the uninstaller and by the launcher
        "--quit" => {
            RESIDENT.quit();
            own::show(&own::find(), true);
        }
        _ => {
            let options =
                Options { name: "Fast Taskbar", key: KEY, size: (900, 720), smallest: (700, 480), video: false };
            window::run(options, |_, canvas| {
                let icon = canvas.icon(include_bytes!("../../../assets/icons/fast-taskbar.ico"));
                Settings { tab: Tab::Settings, spots: Vec::new(), hot: None, icon, fits: own::fits() }
            })
        }
    }
}
