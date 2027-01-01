//! Fast Start: a Start menu with two columns. `hooks.rs` hears the Windows key, `menu.rs` is the menu, `programs.rs`
//! knows the apps and `find.rs` which of them is meant. This file is the window with its settings.
#![windows_subsystem = "windows"]

mod find;
mod hooks;
mod menu;
mod old;
mod power;
mod programs;

use fast_common::canvas::{Canvas, Image};
use fast_common::page::{self, Page, Spot, TabItem};
use fast_common::resident::MENU as RESIDENT;
use fast_common::theme::Choice;
use fast_common::window::{self, App, Button, Cx, Event, Key, Options, TITLE};
use fast_common::{apps, settings, shell, update};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

use menu::Mode;

pub const KEY: &str = "Software\\Akulav\\Fast Start";
const MENU: &str = "Fast Start Menu";

/// Should Ctrl+Shift+Esc open Fast Task Manager?
pub fn wants_tasks() -> bool {
    settings::START_TASKS.on() && apps::TASKS.path().is_some()
}

pub fn wants_files() -> bool {
    settings::START_FILES.on()
}

/// Should Windows' own menu and search be ended, and ours open in its place however Start is opened?
pub fn replaces() -> bool {
    settings::START_REPLACES.on()
}

fn is_on() -> bool {
    settings::START_ON.on()
}

/// Starts or ends the menu, whichever the user wants by now. One after the other: two quick clicks must not overtake
/// each other. `again`: it has to read its settings again.
fn follow(again: bool) {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock();
    if again {
        RESIDENT.quit();
    }
    if is_on() {
        RESIDENT.start_with_windows();
        RESIDENT.start();
    } else {
        RESIDENT.quit();
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Settings,
    About,
}

#[derive(Clone, PartialEq)]
enum Hit {
    Tab(Tab),
    On,
    Replace,
    Files,
    Tasks,
    Theme(Choice),
    Author,
    Project,
    Launcher,
}

struct Settings {
    tab: Tab,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    icon: Option<Image>,
}

impl Settings {
    fn press(&mut self, cx: &Cx<()>, hit: Hit) {
        match hit {
            Hit::Tab(tab) => (self.tab, self.hot) = (tab, None),
            Hit::On => {
                let on = !is_on();
                settings::START_ON.write(on as u32); // shows it at once
                cx.poster.run(|| follow(false));
            }
            Hit::Replace => {
                settings::START_REPLACES.write(!replaces() as u32);
                if is_on() {
                    cx.poster.run(|| follow(true));
                }
            }
            Hit::Files => settings::START_FILES.write(!wants_files() as u32),
            Hit::Tasks => {
                settings::START_TASKS.write(!wants_tasks() as u32);
                if is_on() {
                    // it reads this when it starts
                    cx.poster.run(|| follow(true));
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
        let mut p = Page::new(c, "Fast Start", &tabs, self.hot.clone(), TITLE * c.dpi, None, Hit::Author)?;
        p.scrolled(self.tab as u32, |p| {
        match self.tab {
            Tab::Settings => {
                p.title("Settings")?;
                p.setting(&settings::START_ON, is_on() as u32, |_| Hit::On)?;
                p.setting(&settings::START_REPLACES, replaces() as u32, |_| Hit::Replace)?;
                p.setting(&settings::START_FILES, wants_files() as u32, |_| Hit::Files)?;
                if apps::TASKS.path().is_some() {
                    p.setting(&settings::START_TASKS, wants_tasks() as u32, |_| Hit::Tasks)?;
                }
                p.theme(Hit::Theme)?;
                p.card(
                    "Good to know",
                    "Just type to search. Right-click an app to pin it. Ctrl+Shift+Enter starts it as administrator. \
                     The arrow behind an app shows what you opened with it. While a program that runs as administrator is in \
                     front, Windows keeps the key for itself and opens its own menu.",
                    0.0,
                )?;
            }
            Tab::About => p.about(
                "Fast Start",
                "The Start menu you know, with a search that works",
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
            Event::Message(()) => cx.redraw(),
            _ => {}
        }
    }

    fn draggable(&self, x: f32, y: f32) -> bool {
        page::hit(&self.spots, x, y).is_none()
    }
}

fn main() {
    let first = std::env::args().nth(1).unwrap_or_default();
    match first.as_str() {
        "--menu" => {
            // the setup starts it too, and doesn't know what the user chose
            if !is_on() && update::installed_in().is_some() {
                return;
            }
            // it may just be ending, after a problem with the graphics card
            for _ in 0..20 {
                if RESIDENT.window().is_none() {
                    RESIDENT.start_with_windows();
                    menu::run(MENU, Mode::Stay);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            return;
        }
        "--time" => menu::run("Fast Start Test", Mode::Time),
        "--look" => menu::run("Fast Start Test", Mode::Look),
        // the launcher changed a setting
        "--follow" => return follow(true),
        // called by the uninstaller and by the launcher
        "--quit" => return RESIDENT.quit(),
        _ => {}
    }
    let options = Options { name: "Fast Start", key: KEY, size: (900, 660), smallest: (700, 480), video: false };
    window::run(options, |_, canvas| {
        let icon = canvas.icon(include_bytes!("../../../assets/icons/fast-start.ico"));
        Settings { tab: Tab::Settings, spots: Vec::new(), hot: None, icon }
    })
}
