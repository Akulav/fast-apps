//! Fast Apps: starts the other apps, updates them all together and looks after the search service.
#![windows_subsystem = "windows"]

use std::path::PathBuf;

use fast_common::canvas::{Align, Canvas, Image, rect};
use fast_common::page::{self, Page, Spot, TabItem};
use fast_common::theme::Choice;
use fast_common::update::{self, State};
use fast_common::window::{self, App, Button, Cx, Event, Key, Options, TITLE};
use fast_common::{VERSION, apps, explorer, service, shell};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

const KEY: &str = "Software\\Akulav\\Fast Apps";
const SERVICE: usize = 1;
const NOTICE: usize = 2;

/// The apps with a window, and their component's name in the setup.
const APPS: [(apps::App, &str, &[u8]); 3] = [
    (apps::PHOTOS, "photos", include_bytes!("../../../assets/icons/fast-photo-viewer.ico")),
    (apps::FILES, "files", include_bytes!("../../../assets/icons/fast-files.ico")),
    (apps::DISK_SPACE, "diskspace", include_bytes!("../../../assets/icons/fast-disk-space.ico")),
];
const SEARCH_COMPONENT: &str = "search";
const SEARCH_ICON: &[u8] = include_bytes!("../../../assets/icons/fast-search.ico");

#[derive(Clone, Copy, Debug, PartialEq)]
enum Tab {
    Apps,
    Search,
    Updates,
    Settings,
    About,
}

const TABS: [(Tab, &str, &str); 5] = [
    (Tab::Apps, "\u{E71D}", "Apps"),
    (Tab::Search, "\u{E721}", "Instant search"),
    (Tab::Updates, "\u{E896}", "Updates"),
    (Tab::Settings, "\u{E713}", "Settings"),
    (Tab::About, "\u{EB52}", "About"),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Tab(Tab),
    Start(usize),
    /// Install a part that is missing.
    Get(&'static str),
    Check,
    Update,
    WhatsNew,
    Automatic,
    PhotoSettings,
    ReplaceExplorer,
    FindFiles,
    Theme(Choice),
    Service(service::Job),
    Author,
    Project,
    Launcher,
}

enum Message {
    Service(service::State),
    ServiceDone(std::result::Result<(), String>),
    Update(State),
    Downloaded(std::result::Result<PathBuf, String>),
}

struct Launcher {
    tab: Tab,
    spots: Vec<Spot<Action>>,
    hot: Option<Action>,
    icon: Option<Image>,
    icons: Vec<Option<Image>>,
    search_icon: Option<Image>,
    installed: [bool; 3],
    has_search: bool,
    /// Fast Files is in Explorer's place.
    replaced: bool,
    service: service::State,
    service_busy: bool,
    update: State,
    /// The part to install with the download that is running.
    adding: Option<&'static str>,
    notice: Option<String>,
}

type Context<'a> = &'a Cx<Message>;

impl Launcher {
    fn new(cx: Context, canvas: &Canvas, updates: bool) -> Self {
        cx.poster.run(|| Message::Service(service::state()));
        cx.timer(SERVICE, 1000);
        let mut app = Launcher {
            tab: if updates { Tab::Updates } else { Tab::Apps },
            spots: Vec::new(),
            hot: None,
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-apps.ico")),
            icons: APPS.iter().map(|a| canvas.icon(a.2)).collect(),
            search_icon: canvas.icon(SEARCH_ICON),
            installed: [false; 3],
            has_search: false,
            replaced: false,
            service: service::State::Working,
            service_busy: false,
            update: State::Checking,
            adding: None,
            notice: None,
        };
        app.look();
        // on the page about updates the answer should be a fresh one
        cx.poster.run(move || {
            Message::Update(match if updates { update::check() } else { update::daily() } {
                // being offline is no news on the first page
                State::Failed(_) if !updates => State::Unknown,
                state => state,
            })
        });
        app
    }

    fn look(&mut self) {
        self.installed = std::array::from_fn(|i| APPS[i].0.path().is_some());
        self.has_search = apps::SEARCH.path().is_some();
        self.replaced = explorer::replaced();
    }

    /// Downloads a version's setup and runs it.
    fn download(&mut self, cx: Context, version: String, add: Option<&'static str>) {
        if matches!(self.update, State::Downloading(..) | State::Installing) {
            return;
        }
        if update::installed_in().is_none() {
            // a copy without the setup, built from source for example
            return shell::open(&update::page(&version));
        }
        self.adding = add;
        self.update = State::Downloading(version.clone(), 0);
        let poster = cx.poster.clone();
        cx.poster.run(move || {
            let progress = |part| {
                poster.post(Message::Update(State::Downloading(version.clone(), part)));
            };
            Message::Downloaded(update::download(&version, progress))
        });
    }

    fn press(&mut self, cx: Context, action: Action) {
        match action {
            Action::Tab(tab) => (self.tab, self.hot) = (tab, None),
            Action::Start(app) => {
                if !APPS[app].0.start(None::<&str>) {
                    self.look();
                    self.notify(cx, format!("{} did not start.", APPS[app].0.name));
                }
            }
            Action::Get(component) => {
                // with an update waiting, both at once
                let version = match &self.update {
                    State::Available(version) => version.clone(),
                    _ => VERSION.into(),
                };
                self.download(cx, version, Some(component));
            }
            Action::Check => {
                self.update = State::Checking;
                cx.poster.run(|| Message::Update(update::check()));
            }
            Action::Update => {
                if let State::Available(version) = self.update.clone() {
                    self.download(cx, version, None);
                }
            }
            Action::WhatsNew => {
                let version = match &self.update {
                    State::Available(version) => version,
                    _ => VERSION,
                };
                shell::open(&update::page(version));
            }
            Action::Automatic => update::set_automatic(!update::automatic()),
            Action::PhotoSettings => drop(apps::PHOTOS.start(["--settings"])),
            Action::ReplaceExplorer => match apps::FILES.path() {
                _ if self.replaced => explorer::give_back(),
                Some(program) => explorer::replace(&program),
                None => {}
            },
            Action::FindFiles => drop(apps::FILES.start(["--search"])),
            Action::Theme(choice) => cx.later(move |_| choice.save()),
            Action::Service(job) => {
                if !std::mem::replace(&mut self.service_busy, true) {
                    cx.poster.run(move || Message::ServiceDone(service::run(job)));
                }
            }
            Action::Author => shell::open(update::AUTHOR),
            Action::Project => shell::open(update::PROJECT),
            Action::Launcher => self.tab = Tab::Updates,
        }
        self.replaced = explorer::replaced();
        cx.redraw();
    }

    fn notify(&mut self, cx: Context, words: String) {
        self.notice = Some(words);
        cx.timer(NOTICE, 6000);
    }

    fn key(&mut self, cx: Context, key: Key) {
        let at = TABS.iter().position(|t| t.0 == self.tab).unwrap_or(0);
        match key.code {
            VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
            VK_RETURN | VK_SPACE => {
                if let Some(action) = self.hot {
                    self.press(cx, action);
                }
            }
            VK_DOWN => self.press(cx, Action::Tab(TABS[(at + 1) % TABS.len()].0)),
            VK_UP => self.press(cx, Action::Tab(TABS[(at + TABS.len() - 1) % TABS.len()].0)),
            VK_F5 => self.press(cx, Action::Check),
            VK_ESCAPE => cx.close(),
            _ => return,
        }
        cx.redraw();
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Service(state) => {
                if self.service == state {
                    return;
                }
                self.service = state;
            }
            Message::ServiceDone(result) => {
                self.service_busy = false;
                if let Err(e) = result {
                    self.notify(cx, e);
                }
                cx.poster.run(|| Message::Service(service::state()));
            }
            // a check that ends during a download must not hide it
            Message::Update(state) => {
                if !matches!(self.update, State::Downloading(..)) || matches!(state, State::Downloading(..)) {
                    self.update = state;
                }
            }
            Message::Downloaded(result) => match result.and_then(|setup| update::install(&setup, self.adding)) {
                Ok(()) => {
                    self.update = State::Installing;
                    // the setup replaces this program too, and starts it again
                    cx.close();
                }
                Err(e) => self.update = State::Failed(e),
            },
        }
        cx.redraw();
    }

    // ---- drawing ----

    /// An app: its icon, what it does, and a button.
    fn app_card(
        &self,
        p: &mut Page<Action>,
        icon: Option<&Image>,
        app: &apps::App,
        button: (&str, bool, Action),
    ) -> Result<()> {
        let (c, t) = (p.canvas, p.canvas.theme);
        let d = c.dpi;
        let area = rect(p.left, p.y, p.right, p.y + 88.0 * d);
        c.round_box(area, 14.0, t.surface, 1.0);
        if let Some(icon) = icon {
            let top = area.top + 16.0 * d;
            c.draw_image(icon, rect(area.left + 16.0 * d, top, area.left + 72.0 * d, top + 56.0 * d), 1.0);
        }
        let (name, accent, action) = button;
        let start = area.right - 16.0 * d - p.button_width(name)?;
        let line = rect(area.left + 88.0 * d, area.top + 18.0 * d, start - 12.0 * d, area.top + 40.0 * d);
        c.line_in(app.name, line, 16.0, true, Align::Left, t.text)?;
        c.text(app.what, line.left, line.bottom + 2.0 * d, line.right - line.left, 13.0, false, t.dim)?;
        p.button(name, start, area.top + 28.0 * d, accent, action)?;
        p.y = area.bottom + 8.0 * d;
        Ok(())
    }

    fn update_card(&self, p: &mut Page<Action>) -> Result<()> {
        let check = ("Check now", false, Action::Check);
        let (title, detail, buttons) = match &self.update {
            State::Unknown => (format!("Version {VERSION}"), "Not checked today.".to_string(), vec![check]),
            State::Checking => (format!("Version {VERSION}"), "Asking GitHub…".into(), vec![]),
            State::Current => {
                (format!("Version {VERSION}"), "This is the newest version of all the apps.".into(), vec![check])
            }
            State::Available(version) => (
                format!("Version {version} is available"),
                format!("You have {VERSION}. All the apps are updated together; open ones are closed for it."),
                vec![("Update", true, Action::Update), ("What’s new", false, Action::WhatsNew)],
            ),
            State::Downloading(version, part) => (format!("Downloading version {version}"), format!("{part}%"), vec![]),
            State::Ready(_) | State::Installing => {
                ("Installing".into(), "Fast Apps opens again in a moment.".into(), vec![])
            }
            State::Failed(why) => ("That did not work".into(), why.clone(), vec![("Try again", true, Action::Check)]),
        };
        let card = p.card_buttons(&title, &detail, &buttons)?;
        if let State::Downloading(_, part) = &self.update {
            let d = p.canvas.dpi;
            let bar = rect(card.left + 90.0 * d, card.bottom - 23.0 * d, card.right - 16.0 * d, card.bottom - 17.0 * d);
            p.bar(bar, *part as f32 / 100.0, p.canvas.theme.accent);
        }
        Ok(())
    }

    fn paint(&mut self, c: &Canvas) -> Result<()> {
        let tabs =
            TABS.map(|(tab, symbol, name)| TabItem { symbol, name, open: self.tab == tab, action: Action::Tab(tab) });
        let mut p = Page::new(c, "Fast Apps", &tabs, self.hot, TITLE * c.dpi, Action::Author)?;
        match self.tab {
            Tab::Apps => {
                p.title("Apps")?;
                if matches!(
                    self.update,
                    State::Available(_) | State::Downloading(..) | State::Installing | State::Failed(_)
                ) {
                    self.update_card(&mut p)?;
                }
                for (i, (app, component, _)) in APPS.iter().enumerate() {
                    let button = if self.installed[i] {
                        ("Open", true, Action::Start(i))
                    } else {
                        ("Get", false, Action::Get(component))
                    };
                    self.app_card(&mut p, self.icons[i].as_ref(), app, button)?;
                }
                let button = if self.has_search {
                    let on = matches!(self.service, service::State::Running(_));
                    if on && self.installed[1] {
                        ("Search", true, Action::FindFiles)
                    } else {
                        (if on { "On" } else { "Set up" }, !on, Action::Tab(Tab::Search))
                    }
                } else {
                    ("Get", false, Action::Get(SEARCH_COMPONENT))
                };
                self.app_card(&mut p, self.search_icon.as_ref(), &apps::SEARCH, button)?;
            }
            Tab::Search => {
                p.title("Instant search")?;
                if self.has_search {
                    p.service(&self.service, self.service_busy, Action::Service)?;
                } else {
                    p.card_buttons(
                        "Not here",
                        "Fast Search was not installed.",
                        &[("Get", true, Action::Get(SEARCH_COMPONENT))],
                    )?;
                }
                p.card(
                    "What it is",
                    "A Windows service that keeps the names, sizes and dates of all files in memory and hears about every \
                     change. Fast Files searches with it, and Fast Disk Space draws whole drives at once.",
                    0.0,
                )?;
                p.card(
                    "Stop and remove",
                    "Stop frees its memory until Windows starts again. Remove takes the service and its program off this PC; \
                     nothing stays behind. The apps work without it, only slower.",
                    0.0,
                )?;
                p.card(
                    "Privacy",
                    "It never opens your files, writes nothing to the disk and never uses the network. Everyone on this PC \
                     only finds what they may see.",
                    0.0,
                )?;
            }
            Tab::Updates => {
                p.title("Updates")?;
                self.update_card(&mut p)?;
                p.switch(
                    "Look for updates",
                    "Once a day, asks GitHub for the newest version number. Nothing is installed before you say so.",
                    update::automatic(),
                    Action::Automatic,
                )?;
                p.card(
                    "How updates are checked",
                    "The setup comes from the project’s page on GitHub, and is only run if it matches the checksum published with it.",
                    0.0,
                )?;
            }
            Tab::Settings => {
                p.title("Settings")?;
                p.theme(Action::Theme)?;
                if self.installed[1] {
                    p.switch(
                        "Replace Explorer",
                        "Win+E and folders opened by other programs open Fast Files. Only for you, and off again just like that.",
                        self.replaced,
                        Action::ReplaceExplorer,
                    )?;
                }
                if self.installed[0] {
                    p.card_buttons(
                        "Photos",
                        "Make Fast Photo Viewer the app that opens your pictures.",
                        &[("Default app", false, Action::PhotoSettings)],
                    )?;
                }
                p.card(
                    "Each app has its own settings",
                    "Press the gear in its window, or Ctrl and the comma. Uninstall everything, the service too, in Windows’ settings under Apps.",
                    0.0,
                )?;
            }
            Tab::About => p.about(
                "Fast Apps",
                "Small, fast, and nothing else",
                "The Rust project and the authors of the libraries used. Each app names its own.",
                self.icon.as_ref(),
                [Action::Author, Action::Project, Action::Launcher],
            )?,
        }
        self.spots = p.spots;
        if let Some(words) = &self.notice {
            c.notice(words)?;
        }
        Ok(())
    }
}

impl App for Launcher {
    type Message = Message;

    fn draw(&mut self, canvas: &Canvas) -> Result<()> {
        self.paint(canvas)
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        match event {
            Event::Key(key) => self.key(cx, key),
            Event::Move(x, y) => {
                let hot = page::hit(&self.spots, x, y);
                if hot != self.hot {
                    self.hot = hot;
                    cx.redraw();
                }
            }
            Event::Leave => {
                self.hot = None;
                cx.redraw();
            }
            Event::Down { button: Button::Left, x, y, .. } => {
                if let Some(action) = page::hit(&self.spots, x, y) {
                    self.press(cx, action);
                }
            }
            Event::Timer(NOTICE) => {
                cx.stop_timer(NOTICE);
                self.notice = None;
                cx.redraw();
            }
            Event::Timer(SERVICE) => {
                if !self.service_busy && matches!(self.tab, Tab::Apps | Tab::Search) {
                    cx.poster.run(|| Message::Service(service::state()));
                }
            }
            Event::Active(true) => {
                self.look();
                cx.redraw();
            }
            Event::Message(message) => self.receive(cx, message),
            _ => {}
        }
    }

    fn draggable(&self, x: f32, y: f32) -> bool {
        page::hit(&self.spots, x, y).is_none()
    }
}

fn main() {
    let updates = std::env::args().any(|a| a == "--updates");
    let options = Options { name: "Fast Apps", key: KEY, size: (900, 620), smallest: (760, 560) };
    window::run(options, |cx, canvas| Launcher::new(cx, canvas, updates))
}
