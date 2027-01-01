//! Fast Disk Eraser: overwrites files, folders and free space, so that recovery programs find nothing. `erase.rs` and
//! `space.rs` do it, `work.rs` runs them, `view.rs` draws. See docs/ARCHITECTURE.md. Nothing is erased before the user
//! confirmed it in the window, whatever the app was started with.
#![windows_subsystem = "windows"]

mod disk;
mod erase;
mod space;
mod view;
mod work;
mod write;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use fast_common::canvas::{Canvas, Image, Rect, inside};
use fast_common::folders::{self, Ask, Files, Folders, Step};
use fast_common::page::{self, Spot};
use fast_common::scroll::Wheel;
use fast_common::shell::{self, Taskbar};
use fast_common::theme::Choice;
use fast_common::window::{self, App, Button, Cx, Event, Key, Options};
use fast_common::{apps, registry, text, update};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

use work::{Added, Drive, Entry, Job, Report};
use write::Passes;

const KEY: &str = "Software\\Akulav\\Fast Disk Eraser";
/// The timers: a message that goes away, how far the work is, and the button that is being held.
const NOTICE: usize = 1;
const PROGRESS: usize = 2;
const HOLD: usize = 3;
/// How long the button is held before anything is erased.
const HELD: Duration = Duration::from_millis(900);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Screen {
    Files,
    Space,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Section {
    General,
    About,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Screen(Screen),
    Settings,
    AddFile,
    AddFolder,
    Clear,
    Remove(usize),
    Drive(usize),
    /// "I understand", for the drive Windows runs from.
    Understood,
    Passes(Passes),
    Check,
    Erase,
    /// After the question.
    Really,
    Stop,
    Done,
    Again,
    /// Behind a question, so that nothing under it can be pressed.
    Card,
    CloseCard,
    Section(Section),
    CloseSettings,
    Theme(Choice),
    Hold,
    Author,
    Project,
    Launcher,
}

enum Message {
    Folders(folders::Message),
    Added(Added),
    Drives(Vec<Drive>),
    Finished(Report),
    /// Folders a power cut left behind are gone.
    Cleaned(usize),
    Update(update::State),
}

/// A question or an answer in the middle of the window.
struct Card {
    title: String,
    words: String,
    buttons: Vec<(&'static str, bool, Hit)>,
}

type Context<'a> = &'a Cx<Message>;

struct Eraser {
    folders: Folders<()>,
    screen: Screen,
    section: Option<Section>,
    entries: Vec<Entry>,
    /// How many times files are being looked at right now.
    adding: usize,
    first: usize,
    wheel: Wheel,
    /// How many entries fit.
    rows: usize,
    drives: Option<Vec<Drive>>,
    drive: Option<PathBuf>,
    understood: bool,

    passes: Passes,
    check: bool,
    hold: bool,
    held: Option<Instant>,

    job: Option<Job>,
    report: Option<Report>,
    card: Option<Card>,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    mouse: (f32, f32),
    icon: Option<Image>,
    /// A message at the bottom, and if it is about an update.
    notice: Option<(String, bool)>,
    notice_area: Rect,
}

impl Eraser {
    fn new(cx: Context, canvas: &Canvas) -> Self {
        window::at_the_end(work::end);
        let mut app = Eraser {
            folders: Folders::default(),
            screen: Screen::Files,
            section: None,
            entries: Vec::new(),
            adding: 0,
            first: 0,
            wheel: Wheel::default(),
            rows: 0,
            drives: None,
            drive: None,
            understood: false,
            passes: Passes::from_count(registry::read_number(KEY, "Passes").unwrap_or(1)),
            check: registry::read_flag(KEY, "Check", false),
            hold: registry::read_flag(KEY, "Hold", true),
            held: None,
            job: None,
            report: None,
            card: None,
            spots: Vec::new(),
            hot: None,
            mouse: (0.0, 0.0),
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-disk-eraser.ico")),
            notice: None,
            notice_area: canvas.notice_box(),
        };
        cx.accept_files();
        let paths: Vec<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
        app.add(cx, paths);
        cx.poster.run(|| Message::Drives(work::drives()));
        cx.poster.run(|| Message::Cleaned(space::clean()));
        cx.poster.run(|| Message::Update(update::soon()));
        app
    }

    fn notify(&mut self, cx: Context, words: impl Into<String>) {
        self.notice = Some((words.into(), false));
        cx.timer(NOTICE, 6000);
        cx.redraw();
    }

    fn say(&mut self, title: impl Into<String>, words: impl Into<String>, buttons: Vec<(&'static str, bool, Hit)>) {
        self.card = Some(Card { title: title.into(), words: words.into(), buttons });
        self.hot = None;
    }

    // ---- what is chosen ----

    /// Looks at files and folders, and puts them on the list.
    fn add(&mut self, cx: Context, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if self.job.is_some() {
            return self.notify(cx, "Wait until this is done, or stop it first");
        }
        (self.screen, self.report) = (Screen::Files, None);
        self.adding += 1;
        cx.poster.run(move || Message::Added(work::look(&paths)));
        cx.redraw();
    }

    fn on_added(&mut self, added: Added) {
        self.adding -= 1;
        for entry in added.entries {
            // what is in a folder on the list is there already, and a folder takes the place of what is in it
            if self.entries.iter().any(|e| entry.within(e)) {
                continue;
            }
            self.entries.retain(|e| !e.within(&entry));
            self.entries.push(entry);
        }
        if let Some(refused) = added.refused.first() {
            let more = added.refused.len() - 1;
            let mut words = format!("{}\n\n{}", erase::plain(&refused.path), refused.why);
            if more > 0 {
                words += &format!("\n\nAnd {} more.", text::count(more as u64));
            }
            self.say("This stays where it is", words, vec![("Close", true, Hit::CloseCard)]);
        }
    }

    fn chosen(&self) -> Option<&Drive> {
        self.drives.iter().flatten().find(|d| Some(&d.about.path) == self.drive.as_ref())
    }

    /// What would be erased, in words. None if nothing can be.
    fn target(&self) -> Option<String> {
        match self.screen {
            Screen::Files if self.adding > 0 || self.entries.is_empty() => None,
            Screen::Files => {
                let (files, bytes) = self.entries.iter().fold((0, 0), |sum, e| (sum.0 + e.files, sum.1 + e.bytes));
                Some(match files {
                    0 => text::plural(self.entries.len() as u64, "item"),
                    _ => format!("{}, {}", text::plural(files, "file"), text::size(bytes)),
                })
            }
            Screen::Space => {
                let drive = self.chosen().filter(|d| !d.windows || self.understood)?;
                Some(format!("the free space of {}", drive.name()))
            }
        }
    }

    // ---- erasing ----

    fn ask(&mut self) {
        let Some(target) = self.target().filter(|_| self.job.is_none()) else { return };
        let words = match self.screen {
            Screen::Files => "They are overwritten first, so the recycle bin and Fast File Recovery won’t have them.",
            Screen::Space => "Your files stay. What was deleted there before can’t be brought back.",
        };
        let buttons = vec![("Erase", true, Hit::Really), ("Cancel", false, Hit::CloseCard)];
        self.say(format!("Erase {target}?"), words, buttons);
    }

    /// The user confirmed it.
    fn start(&mut self, cx: Context) {
        (self.card, self.hot) = (None, None);
        if self.job.is_some() || self.target().is_none() {
            return;
        }
        let job = match self.screen {
            Screen::Files => {
                let paths = self.entries.iter().map(|e| e.path.clone()).collect();
                work::erase(&cx.poster, paths, self.passes, self.check)
            }
            Screen::Space => {
                let Some(drive) = self.chosen().cloned() else { return };
                work::wipe(&cx.poster, drive, self.passes)
            }
        };
        (self.job, self.report) = (Some(job), None);
        cx.timer(PROGRESS, 100);
        self.taskbar(cx);
    }

    fn on_finished(&mut self, cx: Context, report: Report) {
        (self.job, self.understood) = (None, false);
        cx.stop_timer(PROGRESS);
        if report.files {
            // what could not be erased can be tried again from the report
            self.entries.clear();
            self.first = 0;
        }
        self.report = Some(report);
        self.taskbar(cx);
        cx.poster.run(|| Message::Drives(work::drives()));
    }

    /// How far it is, on the button in the taskbar.
    fn taskbar(&self, cx: Context) {
        let bar = self.job.as_ref().map_or(Taskbar::Nothing, |j| j.part().map_or(Taskbar::Busy, Taskbar::Part));
        cx.later(move |hwnd| shell::on_taskbar(hwnd, bar));
    }

    fn let_go(&mut self, cx: Context) {
        if self.held.take().is_some() {
            cx.stop_timer(HOLD);
            cx.redraw();
        }
    }

    // ---- what the user does ----

    fn press(&mut self, cx: Context, hit: Hit) {
        match hit {
            Hit::Screen(screen) => {
                (self.screen, self.report, self.understood) = (screen, None, false);
                if screen == Screen::Space {
                    cx.poster.run(|| Message::Drives(work::drives()));
                }
            }
            Hit::Settings => self.show_section(cx, Some(Section::General)),
            Hit::Section(section) => self.show_section(cx, Some(section)),
            Hit::CloseSettings => self.show_section(cx, None),
            Hit::AddFolder => {
                let ask = Ask {
                    title: "Which folder should be erased, with everything in it?",
                    button: "Add",
                    // no folder is one key away from being erased
                    start: Some(PathBuf::new()),
                    create: false,
                    before: Vec::new(),
                    files: None,
                };
                self.hot = None;
                self.folders.ask(cx, Message::Folders, ask, ());
            }
            Hit::AddFile => {
                let ask = Ask {
                    title: "Which file should be erased?",
                    button: "Add",
                    start: None,
                    create: false,
                    before: Vec::new(),
                    files: Some(Files { what: "files", kinds: &[], previews: false }),
                };
                self.hot = None;
                self.folders.ask(cx, Message::Folders, ask, ());
            }
            Hit::Clear => (self.entries, self.first) = (Vec::new(), 0),
            Hit::Remove(at) => {
                if at < self.entries.len() {
                    self.entries.remove(at);
                }
                self.hot = None;
            }
            Hit::Drive(at) => {
                self.drive = self.drives.as_ref().and_then(|d| d.get(at)).map(|d| d.about.path.clone());
                self.understood = false;
            }
            Hit::Understood => self.understood = !self.understood,
            Hit::Passes(passes) => {
                self.passes = passes;
                registry::write_number(KEY, "Passes", passes.count() as u32);
            }
            Hit::Check => {
                self.check = !self.check;
                registry::write_number(KEY, "Check", self.check as u32);
            }
            Hit::Hold => {
                self.hold = !self.hold;
                registry::write_number(KEY, "Hold", self.hold as u32);
            }
            Hit::Erase => self.ask(),
            Hit::Really => self.start(cx),
            Hit::Stop => {
                if let Some(job) = &self.job {
                    job.progress.stop();
                }
            }
            Hit::Done => self.report = None,
            Hit::Again => {
                let paths = self.report.take().map(|r| r.failures.into_iter().map(|f| f.path).collect());
                self.add(cx, paths.unwrap_or_default());
            }
            Hit::CloseCard => self.card = None,
            Hit::Card => {}
            Hit::Theme(choice) => cx.later(move |_| choice.save()),
            Hit::Author => shell::open(update::AUTHOR),
            Hit::Project => shell::open(update::PROJECT),
            Hit::Launcher => apps::open_launcher(),
        }
        cx.redraw();
    }

    fn show_section(&mut self, cx: Context, section: Option<Section>) {
        (self.section, self.hot) = (section, None);
        cx.redraw();
    }

    fn key(&mut self, cx: Context, key: Key) {
        let plain = self.section.is_none() && self.card.is_none() && self.job.is_none() && self.report.is_none();
        match key.code {
            VK_ESCAPE if self.section.is_some() => self.show_section(cx, None),
            VK_ESCAPE if self.card.is_some() => self.press(cx, Hit::CloseCard),
            VK_ESCAPE if self.report.is_some() => self.press(cx, Hit::Done),
            VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
            VK_RETURN | VK_SPACE => {
                if let Some(hit) = self.hot {
                    self.press(cx, hit);
                }
            }
            VK_OEM_COMMA if key.ctrl => self.press(cx, Hit::Settings),
            VK_O if key.ctrl && plain => self.press(cx, Hit::AddFile),
            VK_F5 => cx.poster.run(|| Message::Drives(work::drives())),
            _ => return,
        }
        cx.redraw();
    }

    fn point(&mut self, cx: Context) {
        let hot = page::hit(&self.spots, self.mouse.0, self.mouse.1);
        if hot != Some(Hit::Erase) {
            self.let_go(cx);
        }
        if self.hot != hot {
            self.hot = hot;
            cx.redraw();
        }
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Added(Added { asked: Some(path), .. }) => self.add(cx, vec![path]),
            Message::Added(added) => self.on_added(added),
            Message::Folders(message) => {
                if let Step::Chosen(path, ()) = self.folders.receive(message, cx, Message::Folders) {
                    self.receive(cx, Message::Added(Added::asked(path)));
                }
                return;
            }
            Message::Drives(drives) => {
                // the number of free bytes changes all the time, the choice must not
                if !drives.iter().any(|d| Some(&d.about.path) == self.drive.as_ref()) {
                    (self.drive, self.understood) = (None, false);
                }
                self.drives = Some(drives);
            }
            Message::Finished(report) => self.on_finished(cx, report),
            Message::Cleaned(0) => return,
            Message::Cleaned(_) => {
                self.notify(cx, "The last time was cut off. What it had filled the free space with is deleted now.");
            }
            Message::Update(update::State::Available(version)) => {
                self.notify(cx, format!("Version {version} is available"));
                self.notice.as_mut().unwrap().1 = true;
            }
            Message::Update(_) => return,
        }
        cx.redraw();
    }
}

impl App for Eraser {
    type Message = Message;

    fn draw(&mut self, c: &Canvas) -> Result<()> {
        self.paint(c)?;
        self.folders.draw(c)
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        let event = match self.folders.event(event, cx, Message::Folders) {
            Step::App(event) => event,
            Step::Taken => return,
            // only onto the list: erasing it is still asked for
            Step::Chosen(path, ()) => return self.receive(cx, Message::Added(Added::asked(path))),
        };
        match event {
            Event::Key(key) => self.key(cx, key),
            Event::Move(x, y) => {
                self.mouse = (x, y);
                self.point(cx);
            }
            Event::Leave => {
                self.hot = None;
                self.let_go(cx);
                cx.redraw();
            }
            Event::Down { button, x, y, .. } => {
                self.mouse = (x, y);
                self.point(cx);
                match button {
                    Button::Back if self.section.is_some() => self.show_section(cx, None),
                    Button::Left => {
                        if self.notice.as_ref().is_some_and(|n| n.1) && inside(&self.notice_area, x, y) {
                            self.notice = None;
                            return apps::open_launcher();
                        }
                        match self.hot {
                            Some(Hit::Erase) if self.hold => {
                                self.held = Some(Instant::now());
                                cx.timer(HOLD, 15);
                                cx.redraw();
                            }
                            Some(hit) => self.press(cx, hit),
                            None => {}
                        }
                    }
                    _ => {}
                }
            }
            Event::Up { button: Button::Left, .. } => {
                if self.held.is_some() {
                    self.let_go(cx);
                    self.notify(cx, "Hold the button until it is full");
                }
            }
            Event::Lost | Event::Active(false) => self.let_go(cx),
            Event::Wheel { by, .. } if self.section.is_none() && self.card.is_none() => {
                let count = self.report.as_ref().map_or(self.entries.len(), |r| r.failures.len());
                self.first = self.wheel.scroll(by, self.first, count, self.rows);
                cx.redraw();
            }
            // a drive may have been plugged in meanwhile
            Event::Active(true) if self.screen == Screen::Space && self.job.is_none() => {
                cx.poster.run(|| Message::Drives(work::drives()));
            }
            Event::Dropped(files) => {
                self.card = None;
                self.add(cx, files);
            }
            Event::Timer(NOTICE) => {
                cx.stop_timer(NOTICE);
                self.notice = None;
                cx.redraw();
            }
            Event::Timer(PROGRESS) => {
                self.taskbar(cx);
                cx.redraw();
            }
            Event::Timer(HOLD) => {
                if self.held.is_some_and(|h| h.elapsed() >= HELD) {
                    self.let_go(cx);
                    self.start(cx);
                }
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
    // before the app is removed
    if std::env::args_os().nth(1).is_some_and(|a| a == "--clean") {
        space::clean();
        return;
    }
    let options = Options { name: "Fast Disk Eraser", key: KEY, size: (1000, 700), smallest: (760, 560), video: false };
    window::run(options, Eraser::new)
}

/// A new folder for a test. Tests erase nothing outside of theirs.
#[cfg(test)]
fn scratch(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("fast-disk-eraser-test-{name}-{:x}", write::seed()));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}
