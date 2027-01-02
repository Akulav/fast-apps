//! Fast Files: a file explorer. This file is the window's behaviour; `view.rs` draws it. See docs/ARCHITECTURE.md.
#![windows_subsystem = "windows"]

mod archive;
mod bin;
mod colours;
mod dialogs;
mod extra;
mod facts;
mod find;
mod icons;
mod listing;
mod network;
mod ops;
mod pack;
mod progress;
mod settings;
mod tab;
mod view;
mod work;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fast_common::canvas::{Canvas, Image, Rect, inside};
use fast_common::folders::{self, Ask, Folders, Step};
use fast_common::page::{self, Spot};
use fast_common::shell::{self, Drive, Pixels};
use fast_common::text::{Edited, Field};
use fast_common::window::{self, App, Button, Cx, Event, Item as MenuItem, Key, Options, TITLE};
use fast_common::{apps, explorer, resident, service, update};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{InvalidateRect, ScreenToClient};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOW, ShowWindow};

use archive::{Fail, Job};
use dialogs::{Asked, Kind};
use facts::{Bit, Facts, Sum256};
use find::{Answer, Finder, Question};
use icons::Icons;
use listing::{Column, Item, Watch, look};
use network::Network;
use ops::{Op, Undo};
use pack::Format;
use progress::Transfer;
use settings::{Action, Preferences, Way};
use tab::{Place, Tab};
use view::Layout;
use work::{Outcome, Task, Then, To};

const TIMER_NOTICE: usize = 1;
const TIMER_SERVICE: usize = 2;
const TIMER_RENAME: usize = 3;
const TIMER_LOOK: usize = 4;
const TIMER_PICK: usize = 5;

const UNPIN: &str = "\u{E77A}";

/// What stands before a command in a menu.
fn symbol(command: Command) -> &'static str {
    match command {
        Command::Open => "\u{E8E5}",
        Command::OpenTab => "\u{E8A7}",
        Command::OpenWith => "\u{E7AC}",
        Command::Terminal => "\u{E756}",
        Command::DiskSpace => "\u{EB05}",
        Command::Documents => "\u{F78B}",
        Command::Erase => "\u{ED60}",
        Command::Pin => "\u{E718}",
        Command::Admin => "\u{E7EF}",
        Command::ShowFolder => "\u{E838}",
        Command::Cut => "\u{E8C6}",
        Command::Copy => "\u{E8C8}",
        Command::CopyPath => "\u{E71B}",
        Command::Paste => "\u{E77F}",
        Command::Undo => "\u{E7A7}",
        Command::Redo => "\u{E7A6}",
        Command::Shortcut => "\u{E71B}",
        Command::Eject => "\u{F847}",
        Command::Disconnect => "\u{E8CD}",
        Command::Share => "\u{E8CE}",
        Command::Invert => "\u{E8B3}",
        Command::Pack => "\u{F012}",
        Command::PackAs | Command::PackIn(_) => "\u{F012}",
        Command::Extract => "\u{E7B8}",
        Command::ExtractHere => "\u{E896}",
        Command::ExtractTo | Command::ExtractAll => "\u{E8DE}",
        Command::LookInside => "\u{E8B7}",
        Command::SortMenu => "\u{E8CB}",
        Command::Rename => "\u{E8AC}",
        Command::Delete => "\u{E74D}",
        Command::NewFolder | Command::IntoNewFolder => "\u{E8F4}",
        Command::Edit => "\u{E70F}",
        Command::Restore => "\u{E845}",
        Command::EmptyBin => "\u{E74D}",
        Command::NewFile => "\u{E8A5}",
        Command::SelectAll => "\u{E8B3}",
        Command::Properties => "\u{E946}",
        Command::FullMenu => "\u{E712}",
        _ => "",
    }
}

const KEYS: &[(&str, &str)] = &[
    ("Enter", "Open"),
    ("Alt ←  →  ↑", "Back, forward, the folder above"),
    ("Ctrl T  W  Tab", "New tab, close tab, next tab"),
    ("Ctrl Shift T", "Open the closed tab again"),
    ("Ctrl F", "Search"),
    ("Ctrl L", "Type a folder"),
    ("Letters", "Jump to a name"),
    ("Ctrl C  X  V", "Copy, cut, paste"),
    ("Ctrl Z  Y", "Undo moving, renaming, deleting; redo"),
    ("F2", "Rename"),
    ("Delete", "Recycle bin; with Shift for ever"),
    ("Ctrl Shift N", "New folder"),
    ("Ctrl A", "Select all"),
    ("Ctrl 1  2", "List, pictures"),
    ("Ctrl H", "Hidden files"),
    ("Alt P", "Preview"),
    ("F5", "Look again"),
    ("Alt Enter", "Properties"),
    ("Esc", "Stop packing or extracting"),
    ("Shift right click", "The menu of Explorer"),
    ("Ctrl ,", "Settings"),
];

/// Everything that can be pressed, except for the files themselves.
#[derive(Clone, Debug, PartialEq)]
pub enum Hit {
    Tab(usize),
    CloseTab(usize),
    NewTab,
    Back,
    Forward,
    Up,
    Refresh,
    View,
    Settings,
    Address,
    Search,
    ClearSearch,
    Scope(bool),
    InstantSearch,
    Go(Place),
    /// Of the recycle bin.
    Restore,
    EmptyBin,
    Preview,
    Column(Column),
    Scroll,
    Setting(Action),
    /// Everything in the archive that is open: next to it, or somewhere else.
    ExtractAll(bool),
    /// On a card in the middle.
    Card,
    CloseCard,
    Unlock,
    Password,
    Switch(Bit),
    WindowsProperties,
    /// Makes the checksum of a file, and copies it once it is there.
    Checksum,
    /// The folders in this one, as a menu.
    Below(Place),
    /// A folder below the address that is being typed.
    Suggested(usize),
    /// While a file is chosen for another program: the name, the types, the buttons.
    Name,
    Filter,
    Choose,
    Cancel,
    WindowsDialog,
    /// The pages for connecting to other PCs and for sharing.
    Network,
    Share,
    /// Copying and the like: pause it or go on, and stop it.
    Pause(usize),
    Stop(usize),
}

/// What the keyboard writes into.
pub enum Editing {
    None,
    Address(Field),
    /// The field is the tab's.
    Search,
    Rename(PathBuf, Field),
    Password(Field),
    /// The name of the file that another program asks for. The field is in `Pick`.
    Name,
}

/// A file is chosen for another program.
pub struct Pick {
    pub asked: Asked,
    pub name: Field,
    pub filter: usize,
    pub several: bool,
    /// What the name was made from: another selection makes another name.
    chosen: Vec<PathBuf>,
    /// The choice is on its way.
    answering: bool,
}

/// What the mouse does while its button is down.
pub enum Drag {
    None,
    /// On a file: a click, or the start of dragging it.
    Press {
        x: f32,
        y: f32,
        item: usize,
        only: bool,
    },
    /// A box around files. Points are in the list, not in the window; `before` was selected already.
    Select {
        from: (f32, f32),
        to: (f32, f32),
        before: Vec<bool>,
    },
    /// The scroll bar, held this far below its top.
    Scroll {
        grab: f32,
    },
    /// Marking text.
    Text,
    /// A tab, to another place in the row.
    Tab,
}

/// What can be done with a tab.
#[derive(Clone, Copy, Debug)]
enum TabWork {
    Again,
    Window,
    CopyPath,
    Close,
    CloseOthers,
    CloseRight,
    Reopen,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Command {
    Open,
    OpenTab,
    OpenWith,
    Admin,
    Cut,
    Copy,
    CopyPath,
    Paste,
    Rename,
    Delete,
    DeleteForever,
    /// Out of the recycle bin, to where it was.
    Restore,
    EmptyBin,
    NewFolder,
    /// Makes a folder and puts what is selected into it.
    IntoNewFolder,
    NewFile,
    /// Opens a text in Fast Notepad.
    Edit,
    Pack,
    PackAs,
    PackIn(Format),
    Extract,
    ExtractHere,
    ExtractTo,
    /// What is in the archive one is in.
    ExtractAll,
    LookInside,
    SortMenu,
    Sort(Column),
    Descending(bool),
    Terminal,
    DiskSpace,
    /// Searches in the documents of a folder.
    Documents,
    Erase,
    Pin,
    ShowFolder,
    Properties,
    FullMenu,
    SelectAll,
    Invert,
    Undo,
    Redo,
    Shortcut,
    Eject,
    /// Takes the letter of a folder in the network away.
    Disconnect,
    /// Lets others in the network open a folder.
    Share,
    /// This folder is shown in its own way, or no longer.
    Own(bool),
}

enum Message {
    Listed {
        tab: u64,
        number: u64,
        /// With whether a file is still being written.
        result: Result<(Vec<Item>, bool), Fail>,
    },
    /// Copying and the like got further.
    Further,
    Changed(Place),
    Sizes(PathBuf, Vec<(String, u64)>),
    Found(Answer),
    Icon(icons::Key, Option<Pixels>),
    Drives(Vec<Drive>),
    /// Without those in the network, which take longer.
    OwnDrives(Vec<Drive>),
    Disconnected(Result<(), String>, Vec<Drive>),
    Service(service::State),
    ServiceDone(Result<(), String>),
    Update(update::State),
    Dropped {
        files: Vec<PathBuf>,
        to: PathBuf,
        copy: bool,
    },
    /// Names to select afterwards, and how to undo it.
    Done {
        result: Result<Option<Undo>, String>,
        select: Vec<String>,
        /// Something new that can be named right away.
        rename: Option<PathBuf>,
        /// Said when it went well.
        words: Option<String>,
    },
    /// Something was taken back, or done again. How to turn that around, and what was left with the reason.
    Back {
        redo: bool,
        result: Result<Option<Undo>, (String, Undo)>,
        select: Vec<String>,
    },
    Chose(Command),
    /// Something to do with the tab that has this number.
    ForTab(TabWork, u64),
    /// Folders for a menu.
    Below(Vec<PathBuf>),
    /// Folders for the address with this question's number.
    Suggested(u64, Vec<PathBuf>),
    Checksum(PathBuf, Result<Option<String>, String>),
    Follow(PathBuf),
    /// An address was typed in this tab while it showed `from`.
    Typed {
        tab: u64,
        from: Place,
        path: PathBuf,
        file: bool,
    },
    /// Chosen in the menu of a place on the left.
    ChoseFor(Command, Place),
    /// That menu is gone.
    MenuClosed,
    /// The beginning of a text file, for the preview.
    Text(PathBuf, Option<String>),
    /// Something that takes a while says how far it is.
    Working(String),
    /// Work with an archive is over.
    Over(Task, archive::Res<Outcome>),
    Facts(Box<Facts>),
    /// Another program takes several files.
    Several(bool),
    Filter(usize),
    Answered(dialogs::Answer),
    Network(network::Message),
    Folders(folders::Message),
}

/// Shared with the code that gets files dropped on the window.
#[derive(Default)]
struct Drops {
    /// Boxes, how round they are, and their folders.
    areas: Mutex<Vec<(Rect, f32, PathBuf)>>,
    /// Where files are being held over now.
    hot: Mutex<Option<(f32, f32, PathBuf)>>,
}

/// The card that asks for an archive's password, and what goes on once it is there.
struct Locked {
    archive: PathBuf,
    /// The last one did not fit.
    wrong: bool,
    task: Task,
}

/// %name% is a variable of Windows. A single % is only a letter of a name.
fn with_variables(typed: &str) -> String {
    let (mut text, mut rest) = (String::new(), typed);
    while let Some((before, after)) = rest.split_once('%') {
        text += before;
        match after.split_once('%').and_then(|(name, end)| Some((std::env::var(name).ok()?, end))) {
            Some((value, end)) => (text, rest) = (text + &value, end),
            None => (text, rest) = (text + "%", after),
        }
    }
    text + rest
}

struct Files {
    /// Its pages, while they are open.
    network: Option<Box<Network>>,
    /// Asks where to extract these archives.
    folders: Folders<Vec<PathBuf>>,
    pick: Option<Pick>,
    ask: Option<Locked>,
    facts: Option<Facts>,
    /// The archive the tab shows, if it does: looked up when it goes somewhere, not with every drawing.
    inside: Option<PathBuf>,
    /// Work with archives going on.
    working: usize,
    /// What the cards in the corner show.
    transfers: Vec<Arc<Transfer>>,
    /// How often the folder was looked at again because of a file being written.
    looks: u32,
    icons: Icons,
    finder: Finder,
    tabs: Vec<Tab>,
    at: usize,
    /// Numbers for tabs and questions.
    counter: u64,
    preferences: Preferences,
    known: Vec<(&'static str, &'static str, PathBuf)>,
    drives: Vec<Drive>,
    layout: Layout,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    hot_item: Option<usize>,
    /// The place whose menu is open: it looks selected until then.
    marked: Option<Place>,
    /// An item to scroll to with the next drawing.
    reveal: Option<usize>,
    editing: Editing,
    drag: Drag,
    drops: Arc<Drops>,
    cut: Vec<PathBuf>,
    undo: Vec<Undo>,
    redo: Vec<Undo>,
    /// Tabs that were closed, the last one at the end.
    closed: Vec<(Place, Vec<Place>, Vec<Place>)>,
    /// How the open folder is shown.
    way: Way,
    /// Folders that go on with the address being typed, the one that is chosen, and the number of the question.
    suggested: Vec<PathBuf>,
    suggested_at: Option<usize>,
    suggested_for: u64,
    typed: (String, Instant),
    keys: bool,
    settings: Option<settings::Tab>,
    replaced: bool,
    /// The text in the preview: its file, that file's time, and what is in it once it is read.
    text: Option<(PathBuf, u64, Option<String>)>,
    /// A selected file whose name was clicked again: renamed, unless a second click follows.
    name_clicked: Option<PathBuf>,
    /// When the window came to the front: the click that did it only does that.
    in_front: Instant,
    service: service::State,
    service_busy: bool,
    icon: Option<Image>,
    /// The line at the bottom, and if it is about an update.
    notice: Option<(String, bool)>,
    /// `--time`: say how long the first folder took, and close.
    report_time: bool,
    listed: bool,
    mouse: (f32, f32),
    /// Icons that wait for the next drawing.
    pictures: Vec<(icons::Key, Option<Pixels>)>,
    notice_area: Rect,
    dpi: f32,
}

type Context<'a> = &'a Cx<Message>;

impl Files {
    fn new(cx: Context, canvas: &Canvas, start: Option<PathBuf>, report_time: bool, asked: Option<Asked>) -> Self {
        let _ = unsafe { OleInitialize(None) };
        let poster = cx.poster.clone();
        let icons = Icons::new(move |key, pixels| {
            poster.post(Message::Icon(key, pixels));
        });
        let poster = cx.poster.clone();
        let finder = Finder::new(move |answer| {
            poster.post(Message::Found(answer));
        });
        let drops = Arc::new(Drops::default());
        let (handle, shared, poster) = (cx.hwnd.0 as isize, drops.clone(), cx.poster.clone());
        let over = move |x, y, may: &dyn Fn(&Path) -> bool| {
            let hwnd = HWND(handle as _);
            let mut at = POINT { x, y };
            let _ = unsafe { ScreenToClient(hwnd, &mut at) };
            let (x, y) = (at.x as f32, at.y as f32);
            let areas = shared.areas.lock().unwrap();
            let found = areas.iter().rev().find(|a| inside(&a.0, x, y)).map(|a| a.2.clone()).filter(|f| may(f));
            let now = found.clone().map(|f| (x, y, f));
            // another place can have the same folder
            if std::mem::replace(&mut *shared.hot.lock().unwrap(), now.clone()) != now {
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
            }
            found
        };
        ops::accept_drops(cx.hwnd, over, move |files, to, copy| {
            poster.post(Message::Dropped { files, to, copy });
        });

        let preferences = Preferences::load();
        let mut files = Files {
            network: None,
            folders: Folders::default(),
            pick: None,
            ask: None,
            facts: None,
            inside: None,
            working: 0,
            transfers: Vec::new(),
            looks: 0,
            icons,
            finder,
            tabs: Vec::new(),
            at: 0,
            counter: 0,
            way: preferences.way(None),
            preferences,
            redo: Vec::new(),
            closed: Vec::new(),
            suggested: Vec::new(),
            suggested_at: None,
            suggested_for: 0,
            known: shell::known_folders(),
            drives: Vec::new(),
            layout: Layout::default(),
            spots: Vec::new(),
            hot: None,
            hot_item: None,
            marked: None,
            reveal: None,
            editing: Editing::None,
            drag: Drag::None,
            drops,
            cut: Vec::new(),
            undo: Vec::new(),
            typed: (String::new(), Instant::now()),
            keys: false,
            settings: None,
            replaced: false,
            text: None,
            name_clicked: None,
            in_front: Instant::now(),
            service: service::State::Working,
            service_busy: false,
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-files.ico")),
            notice: None,
            report_time,
            listed: false,
            mouse: (0.0, 0.0),
            pictures: Vec::new(),
            notice_area: Rect::default(),
            dpi: canvas.dpi,
        };
        // a file: its folder, with the file selected
        let (place, wanted) = match start {
            Some(p) if bin::is_meant(&p.to_string_lossy()) => (Some(Place::Bin), None),
            Some(p) if p.is_file() && !archive::opens(&p.to_string_lossy()) => {
                (p.parent().map(|f| Place::Folder(f.into())), p.file_name().map(|n| n.to_owned()))
            }
            Some(p) => (Some(Place::Folder(p)), None),
            None => (None, None),
        };
        if let Some(asked) = asked {
            files.begin_pick(cx, asked);
        }
        let (last, at) = match &place {
            None if files.preferences.reopen && files.pick.is_none() && !report_time => settings::last_tabs(),
            _ => Default::default(),
        };
        files.new_tab(cx, place.unwrap_or(Place::Home));
        for (i, folder) in last.iter().enumerate() {
            let place = if folder.is_empty() { Place::Home } else { Place::Folder(folder.into()) };
            if i == 0 { files.go(cx, place) } else { files.new_tab(cx, place) }
        }
        if !last.is_empty() {
            files.tabs[0].back.clear();
            files.at = at.min(files.tabs.len() - 1);
            files.switched(cx);
        }
        if files.pick.as_ref().is_some_and(|p| p.asked.kind == Kind::Save) {
            files.editing = Editing::Name;
        }
        files.tabs[0].wanted.extend(wanted.map(|w| w.to_string_lossy().into_owned()));
        files.look_around(cx);
        if !report_time {
            cx.poster.run(|| {
                std::thread::sleep(Duration::from_millis(1500));
                shell::clean_copies(Duration::from_secs(24 * 3600));
                explorer::catch_up();
                dialogs::look_after();
                Message::Update(update::daily())
            });
        }
        files
    }

    /// The drives and the service, which can change behind our back.
    fn look_around(&self, cx: Context) {
        if self.drives.is_empty() {
            // the disks don't wait for a NAS that sleeps
            cx.poster.run(|| Message::OwnDrives(shell::own_drives()));
        }
        cx.poster.run(|| Message::Drives(network::connect::drives()));
        cx.poster.run(|| Message::Service(service::state()));
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.at]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.at]
    }

    fn renaming(&self, at: usize) -> Option<&Field> {
        match &self.editing {
            Editing::Rename(path, field) if self.tab().items.get(at)?.path() == *path => Some(field),
            _ => None,
        }
    }

    fn count(&mut self) -> u64 {
        self.counter += 1;
        self.counter
    }

    // ---- going places ----

    fn new_tab(&mut self, cx: Context, place: Place) {
        let id = self.count();
        self.at = (self.at + 1).min(self.tabs.len());
        self.tabs.insert(self.at, Tab::new(id, place));
        self.arrived(cx);
    }

    fn close_tab(&mut self, cx: Context, at: usize) {
        if self.tabs.len() == 1 {
            return cx.close();
        }
        let gone = self.tabs.remove(at);
        self.closed.push((gone.place, gone.back, gone.forward));
        if self.at > at || self.at == self.tabs.len() {
            self.at -= 1;
        }
        self.switched(cx);
    }

    fn reopen_tab(&mut self, cx: Context) {
        if let Some((place, back, forward)) = self.closed.pop() {
            self.new_tab(cx, place);
            let tab = self.tab_mut();
            (tab.back, tab.forward) = (back, forward);
        }
    }

    fn tab_menu(&mut self, cx: Context, at: usize) {
        let i = |name: &str, symbol: &'static str, work| MenuItem::new(name, work).symbol(symbol);
        let tab = &self.tabs[at];
        let (id, folder) = (tab.id, tab.place.folder().is_some());
        let several = self.tabs.len() > 1;
        let items = vec![
            i("Open again in a new tab", "\u{E8A7}", TabWork::Again),
            i("Open in a new window", "\u{E78B}", TabWork::Window).when(folder),
            i("Copy path", "\u{E71B}", TabWork::CopyPath).when(folder),
            MenuItem::line(),
            i("Close\tCtrl+W", "\u{E711}", TabWork::Close),
            i("Close the others", "", TabWork::CloseOthers).when(several),
            i("Close those on the right", "", TabWork::CloseRight).when(at + 1 < self.tabs.len()),
            MenuItem::line(),
            i("Open the closed tab again\tCtrl+Shift+T", "\u{E7A7}", TabWork::Reopen).when(!self.closed.is_empty()),
        ];
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(work) = window::menu(hwnd, items) {
                poster.post(Message::ForTab(work, id));
            }
        });
    }

    fn for_tab(&mut self, cx: Context, work: TabWork, id: u64) {
        let Some(at) = self.tabs.iter().position(|t| t.id == id) else { return };
        let place = self.tabs[at].place.clone();
        match work {
            TabWork::Again => {
                self.at = at;
                self.new_tab(cx, place);
            }
            TabWork::Window => drop_bool(apps::FILES.start(place.folder())),
            TabWork::CopyPath => place.folder().iter().for_each(|f| shell::copy_text(&f.to_string_lossy())),
            TabWork::Close => self.close_tab(cx, at),
            TabWork::CloseOthers | TabWork::CloseRight => {
                for i in (0..self.tabs.len()).rev().filter(|i| *i > at || (*i < at && work_is_all(work))) {
                    self.close_tab(cx, i);
                }
                self.at = self.tabs.iter().position(|t| t.id == id).unwrap_or(0);
                self.switched(cx);
            }
            TabWork::Reopen => self.reopen_tab(cx),
        }
    }

    /// Looks for folders that go on with the address being typed.
    fn suggest(&mut self, cx: Context) {
        (self.suggested_at, self.suggested_for) = (None, self.count());
        let Editing::Address(field) = &self.editing else { return };
        let text = with_variables(field.text().trim_start().trim_start_matches('"'));
        let Some(end) = text.rfind(['\\', '/']).filter(|_| Path::new(&text).is_absolute()) else {
            return self.suggested.clear();
        };
        let (inside, start, number) = (PathBuf::from(&text[..=end]), text[end + 1..].to_string(), self.suggested_for);
        cx.poster.run(move || Message::Suggested(number, extra::folders(&inside, &start, 8)));
    }

    /// The next or the one before of the suggested folders, written into the address.
    fn choose_suggested(&mut self, back: bool) {
        let count = self.suggested.len();
        if count == 0 {
            return;
        }
        let at = match (self.suggested_at, back) {
            (None, false) => 0,
            (None, true) => count - 1,
            (Some(at), false) => (at + 1) % count,
            (Some(at), true) => (at + count - 1) % count,
        };
        self.suggested_at = Some(at);
        self.editing = Editing::Address(Field::new(&self.suggested[at].to_string_lossy()));
        if let Editing::Address(field) = &mut self.editing {
            field.select(usize::MAX, usize::MAX);
        }
    }

    fn below_menu(&self, cx: Context, folders: Vec<PathBuf>) {
        let item = |f: PathBuf| MenuItem::new(tab::name_of(&f).replace('&', "&&"), f).symbol("\u{E8B7}");
        let mut items: Vec<_> = folders.into_iter().map(item).collect();
        if items.is_empty() {
            items.push(MenuItem::info("No folders in it"));
        }
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(folder) = window::menu(hwnd, items) {
                poster.post(Message::Follow(folder));
            }
        });
    }

    fn switched(&mut self, cx: Context) {
        self.way = self.preferences.way(self.tab().place.folder());
        if self.preferences.reopen && self.pick.is_none() {
            let folder = |t: &Tab| t.place.folder().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            settings::keep_tabs(&self.tabs.iter().map(folder).collect::<Vec<_>>(), self.at);
        }
        (self.editing, self.drag, self.hot_item) = (Editing::None, Drag::None, None);
        self.ask = None;
        self.inside = self.tab().place.folder().and_then(archive::split).map(|s| s.0);
        match &self.pick {
            Some(pick) => cx.title(&pick.asked.title),
            None => cx.title(&format!("{} – Fast Files", self.tab().place.name())),
        }
        cx.redraw();
    }

    fn go(&mut self, cx: Context, place: Place) {
        let tab = self.tab_mut();
        if tab.place != place {
            let before = std::mem::replace(&mut tab.place, place);
            tab.back.push(before);
            tab.forward.clear();
        }
        tab.search = Field::default();
        self.arrived(cx);
    }

    fn go_back(&mut self, cx: Context, forward: bool) {
        let tab = self.tab_mut();
        if tab.searching() {
            return self.clear_search(cx);
        }
        let from = if forward { &mut tab.forward } else { &mut tab.back };
        let Some(place) = from.pop() else { return };
        let before = std::mem::replace(&mut tab.place, place);
        // the folder we come from is selected, if it is in the new one
        tab.wanted = vec![before.name()];
        if forward {
            tab.back.push(before)
        } else {
            tab.forward.push(before)
        }
        self.arrived(cx);
    }

    fn go_up(&mut self, cx: Context) {
        if self.tab().place == Place::Bin {
            return self.go(cx, Place::Home);
        }
        let Some(folder) = self.tab().place.folder() else { return };
        if archive::is_copy(folder) && archive::split(folder).is_some_and(|s| s.1.is_empty()) {
            return self.go_back(cx, false); // to the archive it is in
        }
        let above = folder.parent().map_or(Place::Home, |p| Place::Folder(p.into()));
        let name = self.tab().place.name();
        self.go(cx, above);
        self.tab_mut().wanted = vec![name];
    }

    /// The tab shows another place: everything about the old one goes.
    fn arrived(&mut self, cx: Context) {
        self.icons.forget_waiting();
        let hidden = self.tab().wanted.clone();
        let tab = self.tab_mut();
        tab.set(Vec::new());
        (tab.wanted, tab.focus, tab.scroll, tab.target) = (hidden, None, 0.0, 0.0);
        (tab.error, tab.watch) = (None, Vec::new());
        if let Some(folder) = tab.place.folder().map(Path::to_path_buf) {
            let (poster, path) = (cx.poster.clone(), folder.clone());
            // an archive is searched by itself, and watched from the folder it is in
            let archive = archive::split(&folder).map(|s| s.0);
            tab.everywhere = archive.is_none();
            let watched = archive.as_deref().and_then(Path::parent).unwrap_or(&folder);
            let place = Place::Folder(path);
            tab.watch.extend(Watch::new(watched, move || poster.post(Message::Changed(place.clone()))));
        } else if tab.place == Place::Bin {
            for folder in bin::folders() {
                let poster = cx.poster.clone();
                tab.watch.extend(Watch::new(&folder, move || poster.post(Message::Changed(Place::Bin))));
            }
        }
        self.switched(cx);
        self.refresh(cx);
    }

    /// Reads the folder again, or asks again.
    fn refresh(&mut self, cx: Context) {
        if self.tab().searching() {
            return self.search(cx);
        }
        let (number, hidden) = (self.count(), self.preferences.hidden);
        let tab = self.tab_mut();
        (tab.number, tab.loading) = (number, tab.place != Place::Home);
        if tab.place != Place::Home {
            let folder = tab.place.folder().map(Path::to_path_buf);
            let way = self.preferences.way(folder.as_deref());
            let (id, sort) = (self.tab().id, (way.sort, way.descending));
            let wanted = self.wanted_files();
            cx.poster.run(move || {
                let listed = folder.map_or_else(|| Ok((bin::list(), false)), |f| look(&f, hidden));
                let result = listed.map(|(mut items, growing)| {
                    items.retain(|i| i.folder || wanted(&i.name));
                    listing::sort(&mut items, sort.0, sort.1);
                    (items, growing)
                });
                Message::Listed { tab: id, number, result }
            });
        }
        cx.redraw();
    }

    /// Opens the selected items, or one.
    fn open(&mut self, cx: Context, item: &Item, new_tab: bool) {
        if item.deleted.is_some() {
            return self.show_facts(cx, vec![item.clone()]); // as in Explorer: it has to be restored first
        }
        if self.pick.is_some() && !item.folder {
            return self.choose(cx);
        }
        let path = item.path();
        let inside = item.attributes & archive::INSIDE != 0;
        let looks_inside = !item.folder && archive::opens(&item.name);
        if inside && !item.folder {
            self.start(cx, Task::Lend(vec![path], if looks_inside { Then::LookInside } else { Then::Open }));
        } else if item.folder || looks_inside {
            if new_tab { self.new_tab(cx, Place::Folder(path)) } else { self.go(cx, Place::Folder(path)) }
        } else if item.extension() == "lnk" {
            cx.poster.run(move || {
                let _ = unsafe { OleInitialize(None) };
                match ops::linked_folder(&path) {
                    Some(folder) => Message::Follow(folder),
                    None => {
                        ops::open(path, None);
                        Message::Follow(PathBuf::new())
                    }
                }
            });
        } else {
            ops::open(path, None);
        }
    }

    /// What was typed as an address.
    fn go_to(&mut self, cx: Context, typed: &str) {
        let typed = typed.trim().trim_matches('"');
        let mut text = with_variables(typed);
        if text.is_empty() || text.eq_ignore_ascii_case("home") {
            return self.go(cx, Place::Home);
        }
        if bin::is_meant(&text) {
            return self.go(cx, Place::Bin);
        }
        if text.ends_with(':') {
            text.push('\\');
        }
        let path = self.tab().place.folder().map_or(PathBuf::from(&text), |f| f.join(&text));
        // ".." and "/" as people type them
        let path = std::path::absolute(&path).unwrap_or(path);
        // a network drive can take seconds to say what it is
        let (tab, from) = (self.tab().id, self.tab().place.clone());
        cx.poster.run(move || {
            let file = path.is_file() && !archive::opens(&path.to_string_lossy());
            Message::Typed { tab, from, path, file }
        });
    }

    /// It is known what the typed address is. Nothing happens if the user went somewhere else meanwhile.
    fn go_to_typed(&mut self, cx: Context, path: PathBuf, file: bool) {
        if file {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            self.go(cx, Place::Folder(path.parent().unwrap_or(&path).into()));
            self.tab_mut().wanted = vec![name];
        } else {
            self.go(cx, Place::Folder(path));
        }
    }

    // ---- searching ----

    fn search(&mut self, cx: Context) {
        if !self.tab().searching() {
            return self.clear_search(cx);
        }
        let (number, hidden, home) = (self.count(), self.preferences.hidden, std::env::var_os("USERPROFILE"));
        // without the service there is no everywhere: the user's own folder then
        let running = matches!(self.service, service::State::Running(_));
        let tab = self.tab_mut();
        let everywhere = tab.everywhere || tab.place.folder().is_none();
        let folder = if everywhere && running {
            None
        } else if everywhere {
            home.map(PathBuf::from)
        } else {
            tab.place.folder().map(Path::to_path_buf)
        };
        (tab.number, tab.loading, tab.error) = (number, true, None);
        let question = Question { number, query: tab.search.text(), folder, sort: tab.search_sort, hidden };
        self.finder.ask(question);
        cx.redraw();
    }

    fn search_typed(&mut self, cx: Context) {
        let tab = self.tab_mut();
        (tab.scroll, tab.target) = (0.0, 0.0);
        self.search(cx);
    }

    fn clear_search(&mut self, cx: Context) {
        let tab = self.tab_mut();
        (tab.search, tab.search_sort) = (Field::default(), None);
        self.arrived(cx);
    }

    // ---- files ----

    /// Works with an archive on another thread. Esc stops it.
    fn start(&mut self, cx: Context, task: Task) {
        if let Task::Look = task {
            return self.refresh(cx);
        }
        self.working += 1;
        let poster = cx.poster.clone();
        let shown = Transfer::archive(task.doing(), task.archive().as_deref(), move || {
            poster.post(Message::Further);
        });
        self.transfers.push(shown.clone());
        let told = shown.clone();
        let job = Job::new(move |percent| told.percent(percent));
        let busy = window::Busy::start();
        cx.poster.run(move || {
            let result = task.run(&job);
            shown.finish();
            drop(busy);
            Message::Over(task, result)
        });
    }

    fn over(&mut self, cx: Context, task: Task, result: archive::Res<Outcome>) {
        self.working = self.working.saturating_sub(1);
        self.show_transfers(cx);
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(Fail::Password(wrong)) if task.archive().is_some() => {
                let archive = task.archive().unwrap_or_default();
                return self.ask_password(cx, archive, wrong, task);
            }
            Err(e) => {
                self.notify(cx, e.to_string());
                return self.refresh(cx);
            }
        };
        match &task {
            Task::Lend(_, then) => {
                for copy in outcome.copies {
                    match then {
                        Then::Open => ops::open(copy, None),
                        Then::OpenWith => cx.later(move |hwnd| ops::open_with(hwnd, &copy)),
                        Then::LookInside => self.go(cx, Place::Folder(copy)),
                    }
                }
                self.notice = None;
            }
            _ => {
                match outcome.words {
                    Some(words) => self.notify(cx, words),
                    None => self.notice = None,
                }
                self.tab_mut().wanted = outcome.names.clone();
                if let (Task::Files(Op::NewFolder { inside, .. } | Op::NewFile { inside, .. }), Some(name)) =
                    (&task, outcome.names.first())
                    && self.tab().place.folder() == Some(inside)
                {
                    self.editing = Editing::Rename(inside.join(name), Field::new(name));
                }
                self.refresh(cx);
            }
        }
    }

    fn ask_password(&mut self, cx: Context, archive: PathBuf, wrong: bool, task: Task) {
        let mut field = Field::default();
        field.secret = true;
        self.editing = Editing::Password(field);
        self.notice = None;
        self.ask = Some(Locked { archive, wrong, task });
        cx.redraw();
    }

    fn unlock(&mut self, cx: Context) {
        let Editing::Password(field) = &self.editing else { return };
        if field.is_empty() {
            return;
        }
        let password = field.text();
        self.editing = Editing::None;
        if let Some(ask) = self.ask.take() {
            archive::set_password(&ask.archive, Some(password));
            self.start(cx, ask.task);
        }
        cx.redraw();
    }

    fn close_card(&mut self, cx: Context) {
        if self.ask.take().is_some() {
            self.editing = Editing::None;
        }
        if self.facts.take().is_some() {
            facts::close();
        }
        cx.redraw();
    }

    /// Something to be said about files on their way to another program.
    fn teller(&self, cx: Context) -> ops::Tell {
        let poster = cx.poster.clone();
        Arc::new(move |percent| {
            poster.post(Message::Working(format!("Extracting… {percent}%  ·  Esc stops it")));
        })
    }

    /// Files of an archive with a password can go nowhere without it. True if it is being asked for.
    fn locked(&mut self, cx: Context, files: &[PathBuf]) -> bool {
        let Some((archive, _)) = files.first().and_then(|f| archive::split(f)) else { return false };
        let locked = archive::needs_password(&archive);
        if locked {
            self.ask_password(cx, archive, false, Task::Look);
        }
        locked
    }

    fn show_facts(&mut self, cx: Context, items: Vec<Item>) {
        let poster = cx.poster.clone();
        std::thread::spawn(move || facts::gather(items, |f| drop_bool(poster.post(Message::Facts(Box::new(f))))));
    }

    fn run(&mut self, cx: Context, op: Op) {
        if work::is_ours(&op) {
            return self.start(cx, Task::Files(op));
        }
        let (hwnd, name) =
            (cx.hwnd.0 as isize, |p: &PathBuf| p.file_name().unwrap_or_default().to_string_lossy().into_owned());
        let (select, rename) = match &op {
            Op::Copy { files, .. } | Op::Move { files, .. } => (files.iter().map(name).collect(), None),
            Op::Rename { name, .. } => (vec![name.clone()], None),
            Op::RenameAll { .. } => (Vec::new(), None),
            Op::NewFolder { inside, name } | Op::NewFile { inside, name } => {
                (vec![name.clone()], Some(inside.join(name)))
            }
            Op::Delete { .. } => (Vec::new(), None),
        };
        let poster = cx.poster.clone();
        let shown = Transfer::of(&op, move || drop_bool(poster.post(Message::Further)));
        self.transfers.extend(shown.clone());
        let busy = window::Busy::start();
        cx.poster.run(move || {
            let result = ops::run(HWND(hwnd as _), &op, shown.as_ref());
            shown.iter().for_each(|s| s.finish());
            drop(busy);
            Message::Done { result, select, rename, words: None }
        });
    }

    /// The cards of what is over go, and the taskbar shows how far the rest is.
    fn show_transfers(&mut self, cx: Context) {
        self.transfers.retain(|t| !t.is_over());
        window::Busy::show(self.transfers.iter().any(|t| t.shows()));
        let transfers = self.transfers.clone();
        cx.later(move |hwnd| progress::on_taskbar(hwnd, &transfers));
    }

    /// Something for the recycle bin to do, on another thread.
    fn run_bin(&self, cx: Context, work: impl FnOnce(HWND) -> Result<(), String> + Send + 'static) {
        let (hwnd, busy) = (cx.hwnd.0 as isize, window::Busy::start());
        cx.poster.run(move || {
            let result = work(HWND(hwnd as _)).map(|_| None);
            drop(busy);
            Message::Done { result, select: Vec::new(), rename: None, words: None }
        });
    }

    /// What can be done with deleted files. Everything else has to wait until they are restored.
    fn command_in_bin(&mut self, cx: Context, command: Command) {
        let files = self.tab().paths();
        match command {
            Command::Restore if !files.is_empty() => {
                self.run_bin(cx, move |hwnd| bin::run(hwnd, &files, bin::Verb::Restore));
            }
            Command::Delete | Command::DeleteForever if !files.is_empty() => {
                self.run_bin(cx, move |hwnd| bin::run(hwnd, &files, bin::Verb::Delete));
            }
            Command::CopyPath => {
                let was = |i: &Item| i.folder_path.join(&i.name).to_string_lossy().into_owned();
                let lines: Vec<String> = self.tab().chosen().map(was).collect();
                if !lines.is_empty() {
                    shell::copy_text(&lines.join("\r\n"));
                }
            }
            Command::Open | Command::Properties => {
                let chosen: Vec<Item> = self.tab().chosen().cloned().collect();
                self.show_facts(cx, chosen);
            }
            _ => {}
        }
        cx.redraw();
    }

    fn command(&mut self, cx: Context, command: Command) {
        let anywhere = matches!(
            command,
            Command::EmptyBin
                | Command::SelectAll
                | Command::Invert
                | Command::Undo
                | Command::Redo
                | Command::SortMenu
                | Command::Sort(_)
                | Command::Descending(_)
        );
        if self.tab().in_bin() && !anywhere {
            return self.command_in_bin(cx, command);
        }
        let (files, folder) = (self.tab().paths(), self.tab().place.folder().map(Path::to_path_buf));
        let first = self.tab().chosen().next().cloned();
        match command {
            Command::Open | Command::OpenTab => {
                let chosen: Vec<Item> = self.tab().chosen().cloned().collect();
                let several = chosen.len() > 1 || command == Command::OpenTab;
                // nobody wants a hundred programs to start by accident
                for item in chosen.iter().take(20) {
                    self.open(cx, item, several);
                }
            }
            Command::OpenWith => {
                if let Some(file) = files.into_iter().next() {
                    if archive::is_entry(&file) {
                        return self.start(cx, Task::Lend(vec![file], Then::OpenWith));
                    }
                    cx.later(move |hwnd| ops::open_with(hwnd, &file));
                }
            }
            Command::Admin => files.into_iter().take(1).for_each(|f| ops::open(f, Some("runas"))),
            Command::Cut | Command::Copy if !files.is_empty() => {
                let cut = command == Command::Cut;
                if archive::is_entry(&files[0]) {
                    if !self.locked(cx, &files) {
                        let tell = self.teller(cx);
                        self.cut.clear();
                        cx.later(move |_| drop(ops::lend_to_clipboard(&files, tell)));
                    }
                    return;
                }
                match ops::to_clipboard(cx.hwnd, &files, cut) {
                    Ok(()) => self.cut = if cut { files } else { Vec::new() },
                    Err(e) => self.notify(cx, e.message()),
                }
            }
            Command::CopyPath => {
                let paths = if files.is_empty() { folder.into_iter().collect() } else { files };
                let lines: Vec<_> = paths.iter().map(|p| p.to_string_lossy()).collect();
                shell::copy_text(&lines.join("\r\n"));
            }
            Command::Paste => {
                if let (Some(to), Some((files, cut))) =
                    (folder.filter(|_| !self.tab().searching()), ops::from_clipboard())
                {
                    self.cut.clear();
                    self.run(cx, if cut { Op::Move { files, to } } else { Op::Copy { files, to } });
                } else if let Some(to) =
                    self.tab().place.folder().filter(|f| !self.tab().searching() && !archive::is_inside(f))
                    && extra::has_picture()
                {
                    let to = to.to_path_buf();
                    cx.poster.run(move || match extra::paste_picture(&to) {
                        Ok(name) => {
                            let rename = Some(to.join(&name));
                            Message::Done { result: Ok(None), select: vec![name], rename, words: None }
                        }
                        Err(e) => Message::Done { result: Err(e), select: Vec::new(), rename: None, words: None },
                    });
                }
            }
            Command::Shortcut if !files.is_empty() => cx.poster.run(move || {
                let (result, select) = match extra::shortcuts(&files) {
                    Ok(names) => (Ok(None), names),
                    Err(e) => (Err(e), Vec::new()),
                };
                Message::Done { result, select, rename: None, words: None }
            }),
            Command::Rename => {
                if let Some(item) = first {
                    let mut field = Field::new(&item.name);
                    // the name without its extension: that is what is changed
                    let stem = if item.folder { None } else { item.name.rfind('.').filter(|i| *i > 0) };
                    field.select(0, stem.map_or(usize::MAX, |i| item.name[..i].chars().count()));
                    self.editing = Editing::Rename(item.path(), field);
                    self.reveal = self.tab().focus;
                }
            }
            Command::Delete | Command::DeleteForever if !files.is_empty() => {
                self.run(cx, Op::Delete { files, forever: command == Command::DeleteForever });
            }
            Command::NewFolder => {
                if let Some(inside) = folder {
                    let name = ops::free_name(&inside, "New folder", "");
                    self.run(cx, Op::NewFolder { inside, name });
                }
            }
            Command::IntoNewFolder if !files.is_empty() => {
                if let Some(inside) = folder {
                    let name = ops::free_name(&inside, "New folder", "");
                    let (to, hwnd, poster) = (inside.join(&name), cx.hwnd.0 as isize, cx.poster.clone());
                    let busy = window::Busy::start();
                    cx.poster.run(move || {
                        let done = |result, select, rename| Message::Done { result, select, rename, words: None };
                        let made = ops::run(HWND(hwnd as _), &Op::NewFolder { inside, name: name.clone() }, None);
                        if made.is_err() {
                            return done(made, Vec::new(), None);
                        }
                        poster.post(done(made, vec![name.clone()], None));
                        let moved = ops::run(HWND(hwnd as _), &Op::Move { files, to: to.clone() }, None);
                        drop(busy);
                        done(moved, vec![name], Some(to))
                    });
                }
            }
            Command::Edit if !files.is_empty() => drop(apps::NOTEPAD.start(&files)),
            Command::NewFile => {
                if let Some(inside) = folder {
                    let name = ops::free_name(&inside, "New text file", ".txt");
                    self.run(cx, Op::NewFile { inside, name });
                }
            }
            Command::Pack | Command::PackIn(_) if !files.is_empty() => {
                // next to the first one, which is where one looks for it
                let inside = files[0].parent().map(Path::to_path_buf).unwrap_or_default();
                let format = if let Command::PackIn(format) = command { format } else { Format::Zip };
                self.start(cx, Task::Pack(files, inside, format));
            }
            Command::PackAs => {
                let item =
                    |f: &(Format, &str, &str)| MenuItem::new(f.2, Command::PackIn(f.0)).symbol(symbol(Command::Pack));
                self.second_menu(cx, Format::ALL.iter().map(item).collect());
            }
            Command::Extract | Command::ExtractHere => {
                for file in files {
                    let folder = file.parent().map(Path::to_path_buf).unwrap_or_default();
                    let to = if command == Command::Extract { To::New(folder) } else { To::Loose(folder) };
                    self.start(cx, Task::Extract(file, to));
                }
            }
            Command::ExtractTo | Command::ExtractAll => {
                let here = folder.as_deref().and_then(archive::split).map(|s| s.0);
                let archives = if let Some(archive) = here { vec![archive] } else { files };
                let Some(start) = archives.first().and_then(|a| a.parent()).map(Path::to_path_buf) else { return };
                // next to a copy that goes away nobody would find them
                let copy = archive::is_copy(&start);
                let start = if copy { PathBuf::new() } else { start };
                if command == Command::ExtractAll && !copy {
                    return archives.into_iter().for_each(|a| self.start(cx, Task::Extract(a, To::New(start.clone()))));
                }
                let ask = Ask {
                    title: "Where should it be extracted to?",
                    button: "Extract to",
                    start: Some(start),
                    create: true,
                    before: Vec::new(),
                    files: None,
                };
                (self.hot, self.hot_item) = (None, None);
                self.folders.ask(cx, Message::Folders, ask, archives);
            }
            Command::LookInside => {
                if let Some(file) = files.into_iter().next() {
                    if archive::is_entry(&file) {
                        return self.start(cx, Task::Lend(vec![file], Then::LookInside));
                    }
                    self.go(cx, Place::Folder(file));
                }
            }
            Command::SortMenu => {
                let Way { sort, descending, .. } = self.way;
                let item =
                    |name: &str, command, on| MenuItem::new(name, command).symbol(if on { "\u{E73E}" } else { "" });
                let title = if self.tab().in_bin() { Column::title_in_bin } else { Column::title };
                let mut items: Vec<_> =
                    Column::ALL.iter().map(|c| item(title(*c), Command::Sort(*c), *c == sort)).collect();
                items.push(MenuItem::line());
                items.push(item("Smallest, oldest, A first", Command::Descending(false), !descending));
                items.push(item("Largest, newest, Z first", Command::Descending(true), descending));
                if folder.is_some() {
                    let own = self.preferences.has_own(folder.as_deref());
                    items.push(MenuItem::line());
                    items.push(item("Only for this folder, with its view", Command::Own(!own), own));
                }
                self.second_menu(cx, items);
            }
            Command::Sort(column) => {
                if column != self.way.sort {
                    self.sort_by(cx, column);
                }
            }
            Command::Descending(descending) => {
                if descending != self.way.descending {
                    self.sort_by(cx, self.way.sort);
                }
            }
            Command::Own(own) => {
                if let Some(folder) = folder {
                    self.preferences.set_own(&folder, own);
                    self.sort_tabs();
                }
            }
            Command::Terminal => {
                let target = first.filter(|i| i.folder).map(|i| i.path()).or(folder);
                target.iter().for_each(|f| ops::terminal(f));
            }
            Command::DiskSpace => {
                let target = first.filter(|i| i.folder).map(|i| i.path()).or(folder);
                apps::DISK_SPACE.start(target);
            }
            Command::Documents => {
                let target = first.filter(|i| i.folder).map(|i| i.path()).or(folder);
                apps::DOCUMENTS.start(target);
            }
            Command::Share => {
                let folder = self.tab().chosen().next().filter(|f| f.folder).map(Item::path);
                if let Some(folder) = folder {
                    self.show_network(cx, network::Tab::Share, Some(folder));
                }
            }
            Command::Erase => {
                // only puts them on its list
                let paths: Vec<_> = self.tab().chosen().map(|i| i.path()).collect();
                if !apps::ERASER.start(paths) {
                    self.notify(cx, "Too many files at once. Choose the folder they are in".into());
                }
            }
            Command::Pin => {
                let target = first.filter(|i| i.folder).map(|i| i.path()).or(folder);
                target.into_iter().for_each(|t| self.pin(t));
            }
            Command::ShowFolder => {
                if let Some(item) = first {
                    self.new_tab(cx, Place::Folder(item.folder_path));
                    self.tab_mut().wanted = vec![item.name];
                }
            }
            Command::Properties => {
                let chosen: Vec<Item> = self.tab().chosen().cloned().collect();
                let items = if chosen.is_empty() {
                    folder.as_deref().and_then(facts::item).into_iter().collect()
                } else {
                    chosen
                };
                self.show_facts(cx, items);
            }
            Command::FullMenu => {
                let files = if files.is_empty() { folder.into_iter().collect() } else { files };
                cx.later(move |hwnd| drop(ops::full_menu(hwnd, &files)));
            }
            Command::EmptyBin => self.run_bin(cx, |hwnd| {
                bin::empty(hwnd);
                Ok(())
            }),
            Command::SelectAll => self.tab_mut().selected.fill(true),
            Command::Invert => self.tab_mut().selected.iter_mut().for_each(|s| *s = !*s),
            Command::Undo | Command::Redo => {
                let redo = command == Command::Redo;
                if let Some(undo) = if redo { self.redo.pop() } else { self.undo.pop() } {
                    let files = undo.files();
                    let name = |p: &PathBuf| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    let select = files.iter().map(name).collect();
                    let poster = cx.poster.clone();
                    let tell = move || drop_bool(poster.post(Message::Further));
                    let shown = Transfer::back(undo.doing(), &files, tell);
                    self.transfers.push(shown.clone());
                    let (busy, hwnd) = (window::Busy::start(), cx.hwnd.0 as isize);
                    cx.poster.run(move || {
                        let result = ops::undo(HWND(hwnd as _), &undo, &shown);
                        shown.finish();
                        drop(busy);
                        Message::Back { redo, result, select }
                    });
                } else {
                    self.notify(cx, if redo { "Nothing to do again." } else { "Nothing to undo." }.into());
                }
            }
            _ => {}
        }
        cx.redraw();
    }

    fn finish_rename(&mut self, cx: Context) {
        let Editing::Rename(file, field) = std::mem::replace(&mut self.editing, Editing::None) else { return };
        let name = field.text().trim().to_string();
        if file.file_name().is_some_and(|n| n.to_string_lossy() == name) {
            return;
        }
        let several = self.tab().paths();
        match ops::bad_name(&name) {
            Some(why) => self.notify(cx, why.into()),
            None if several.len() > 1 && several.contains(&file) => {
                let stem = Path::new(&name).file_stem().filter(|_| !file.is_dir());
                let stem = stem.map_or(name.clone(), |s| s.to_string_lossy().into_owned());
                self.run(cx, Op::RenameAll { files: several, stem });
            }
            None => self.run(cx, Op::Rename { file, name }),
        }
    }

    /// A menu that follows from another one.
    fn second_menu(&self, cx: Context, items: Vec<MenuItem<Command>>) {
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(command) = window::menu(hwnd, items) {
                poster.post(Message::Chose(command));
            }
        });
    }

    fn menu(&mut self, cx: Context) {
        let (tab, line) = (self.tab(), MenuItem::<Command>::line);
        let chosen: Vec<&Item> = tab.chosen().collect();
        let (one, searching) = (chosen.len() == 1, tab.searching());
        let i = |name: &str, c: Command| MenuItem::new(name, c).symbol(symbol(c));
        let pin = |pinned: bool| {
            let (name, symbol) = if pinned { ("Unpin", UNPIN) } else { ("Pin to the side", symbol(Command::Pin)) };
            MenuItem::new(name, Command::Pin).symbol(symbol)
        };
        let disk_space = apps::DISK_SPACE.path().is_some();
        let documents = apps::DOCUMENTS.path().is_some();
        let pinned = |path: &Path| self.preferences.pinned.iter().any(|p| Path::new(p) == path);
        let here = self.inside.as_ref();
        let inside = here.is_some() || chosen.first().is_some_and(|f| f.attributes & archive::INSIDE != 0);
        let changes = here.is_none_or(|a| archive::can_change(a));
        let items = if tab.in_bin() {
            if chosen.is_empty() {
                vec![
                    i("Empty the recycle bin…", Command::EmptyBin).when(!tab.items.is_empty()),
                    line(),
                    i("Sort by…", Command::SortMenu),
                    i("Select all\tCtrl+A", Command::SelectAll),
                ]
            } else {
                vec![
                    i("Restore", Command::Restore),
                    i("Copy the path it had\tCtrl+Shift+C", Command::CopyPath),
                    line(),
                    i("Delete for ever…\tDel", Command::Delete),
                    line(),
                    i("Properties\tAlt+Enter", Command::Properties),
                ]
            }
        } else if let Some(first) = chosen.first() {
            let archives = chosen.iter().all(|c| !c.folder && archive::opens(&c.name));
            let is_archive = one && !archives && !first.folder && archive::kind(&first.name).is_some();
            let mut items = vec![i("Open\tEnter", Command::Open)];
            if first.folder {
                items.push(i("Open in a new tab\tCtrl+Enter", Command::OpenTab));
                if !inside {
                    items.push(i("Open terminal here", Command::Terminal).when(one));
                    if disk_space {
                        items.push(i("What fills it?", Command::DiskSpace).when(one));
                    }
                    if documents {
                        items.push(i("Search in its documents", Command::Documents).when(one));
                    }
                    items.push(pin(pinned(&first.path())).when(one));
                    let can = one && network::share::wrong_folder(&first.path()).is_none();
                    items.push(i("Share in the network…", Command::Share).when(can));
                }
            } else {
                if !inside && apps::NOTEPAD.path().is_some() && chosen.iter().all(|f| listing::is_text(f)) {
                    items.push(i("Edit in Fast Notepad", Command::Edit));
                }
                items.push(i("Open with…", Command::OpenWith).when(one));
                if is_archive {
                    items.push(i("Look inside", Command::LookInside));
                }
                if !inside && matches!(first.extension().as_str(), "exe" | "bat" | "cmd" | "msi") {
                    items.push(i("Run as administrator", Command::Admin).when(one));
                }
            }
            if searching {
                items.push(i("Show in its folder", Command::ShowFolder).when(one));
            }
            if archives && !inside {
                items.extend([
                    line(),
                    i("Extract", Command::Extract),
                    i("Extract here, without a folder", Command::ExtractHere),
                    i("Extract to…", Command::ExtractTo),
                ]);
            }
            items.push(line());
            if !inside {
                items.push(i("Cut\tCtrl+X", Command::Cut));
            }
            items.push(i("Copy\tCtrl+C", Command::Copy));
            items.push(i("Copy path\tCtrl+Shift+C", Command::CopyPath));
            if !inside {
                items.push(i("Create a shortcut", Command::Shortcut).when(!searching));
                items.push(i("Pack as ZIP", Command::Pack).when(!searching));
                items.push(i("Pack as…", Command::PackAs).when(!searching));
            }
            items.push(line());
            if !inside && !searching {
                items.push(i("Move into a new folder", Command::IntoNewFolder));
            }
            items.extend([
                i(if one { "Rename\tF2" } else { "Rename all\tF2" }, Command::Rename)
                    .when(changes && (one || !searching)),
                i("Delete\tDel", Command::Delete).when(changes),
            ]);
            if !inside && apps::ERASER.path().is_some() {
                items.push(i("Erase for good…", Command::Erase));
            }
            items.extend([line(), i("Properties\tAlt+Enter", Command::Properties)]);
            if !inside {
                // Explorer's menu is for the files of one folder
                items.push(i("More from other programs…", Command::FullMenu).when(!searching || one));
            }
            items
        } else if let Some(folder) = tab.place.folder().filter(|_| !searching) {
            let mut items = Vec::new();
            if inside {
                items.extend([i("Extract all", Command::ExtractAll), i("Extract all to…", Command::ExtractTo), line()]);
            }
            items.extend([
                i("New folder\tCtrl+Shift+N", Command::NewFolder).when(changes),
                i("New text file", Command::NewFile).when(changes),
                i("Paste\tCtrl+V", Command::Paste)
                    .when(changes && (ops::from_clipboard().is_some() || !inside && extra::has_picture())),
                i("Undo\tCtrl+Z", Command::Undo).when(!self.undo.is_empty()),
                i("Redo\tCtrl+Y", Command::Redo).when(!self.redo.is_empty()),
                line(),
                i("Sort by…", Command::SortMenu),
                i("Select all\tCtrl+A", Command::SelectAll),
                i("Select the others", Command::Invert).when(!tab.items.is_empty()),
                i("Copy path", Command::CopyPath),
            ]);
            if !inside {
                items.push(i("Open terminal here", Command::Terminal));
                items.push(i("What fills it?", Command::DiskSpace).when(disk_space));
                items.push(i("Search in its documents", Command::Documents).when(documents));
                items.push(pin(pinned(folder)));
            }
            items.extend([line(), i("Properties\tAlt+Enter", Command::Properties)]);
            items
        } else {
            return;
        };
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(command) = window::menu(hwnd, items) {
                poster.post(Message::Chose(command));
            }
        });
    }

    /// The menu of a place on the left.
    fn place_menu(&mut self, cx: Context, place: Place) {
        let path = place.folder().map(Path::to_path_buf).unwrap_or_default();
        let pinned = self.preferences.pinned.iter().any(|p| Path::new(p) == path);
        let item = |name: &str, command| MenuItem::new(name, command).symbol(symbol(command));
        let mut items = vec![item("Open in a new tab", Command::OpenTab)];
        if place == Place::Bin {
            items.extend([MenuItem::line(), item("Empty the recycle bin…", Command::EmptyBin)]);
        } else {
            let known = self.known.iter().any(|k| k.2 == path);
            let pin = item(if pinned { "Unpin" } else { "Pin to the side" }, Command::Pin).when(pinned || !known);
            items.extend([
                item("Open terminal here", Command::Terminal),
                item("What fills it?", Command::DiskSpace).when(apps::DISK_SPACE.path().is_some()),
                item("Search in its documents", Command::Documents).when(apps::DOCUMENTS.path().is_some()),
                item("Copy path", Command::CopyPath),
                if pinned { pin.symbol(UNPIN) } else { pin },
                MenuItem::line(),
            ]);
            if self.drives.iter().any(|d| d.removable && d.path == path) {
                items.push(item("Eject", Command::Eject));
            }
            if self.drives.iter().any(|d| d.network && d.path == path) {
                items.push(item("Disconnect", Command::Disconnect));
            } else {
                items.push(
                    item("Share in the network…", Command::Share).when(network::share::wrong_folder(&path).is_none()),
                );
            }
            items.extend([
                item("Properties", Command::Properties),
                item("More from other programs…", Command::FullMenu),
            ]);
        }
        self.marked = Some(place.clone());
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            let chosen = window::menu(hwnd, items);
            poster.post(Message::MenuClosed);
            if let Some(command) = chosen {
                poster.post(Message::ChoseFor(command, place));
            }
        });
        cx.redraw();
    }

    fn chose_for(&mut self, cx: Context, command: Command, place: Place) {
        match command {
            Command::OpenTab => return self.new_tab(cx, place),
            Command::EmptyBin => return self.command(cx, command),
            _ => {}
        }
        let Place::Folder(place) = place else { return };
        match command {
            Command::Terminal => ops::terminal(&place),
            Command::DiskSpace => drop_bool(apps::DISK_SPACE.start([place])),
            Command::Documents => drop_bool(apps::DOCUMENTS.start([place])),
            Command::CopyPath => shell::copy_text(&place.to_string_lossy()),
            Command::Pin => self.pin(place),
            Command::Share => self.show_network(cx, network::Tab::Share, Some(place)),
            Command::Eject | Command::Disconnect => {
                // it can't go while a tab looks into it
                for at in 0..self.tabs.len() {
                    if self.tabs[at].place.folder().is_some_and(|f| f.starts_with(&place)) {
                        let before = std::mem::replace(&mut self.at, at);
                        self.go(cx, Place::Home);
                        self.at = before;
                    }
                }
                self.switched(cx);
                if command == Command::Disconnect {
                    let letter = place.to_string_lossy().chars().next().unwrap_or_default();
                    cx.poster.run(move || {
                        let result = network::connect::disconnect(letter);
                        Message::Disconnected(result, network::connect::drives())
                    });
                    return;
                }
                let hwnd = cx.hwnd.0 as isize;
                cx.poster.run(move || {
                    let _ = unsafe { OleInitialize(None) };
                    // Windows says it if a program still uses it
                    shell::verb(HWND(hwnd as _), &place, "eject");
                    Message::Drives(network::connect::drives())
                });
            }
            Command::Properties => self.show_facts(cx, facts::item(&place).into_iter().collect()),
            _ => cx.later(move |hwnd| drop(ops::full_menu(hwnd, &[place]))),
        }
    }

    /// Adds a folder to the side, or takes it away.
    fn pin(&mut self, folder: PathBuf) {
        let path = folder.to_string_lossy().into_owned();
        let pinned = &mut self.preferences.pinned;
        match pinned.iter().position(|p| *p == path) {
            Some(at) => drop(pinned.remove(at)),
            None => pinned.push(path),
        }
        self.preferences.save();
    }

    /// Reads the text of what is selected, if the preview wants it.
    fn read_text(&mut self, cx: Context) {
        let tab = self.tab();
        let item = tab.focus.filter(|f| tab.selected.get(*f) == Some(&true)).and_then(|f| tab.items.get(f));
        let Some(item) = item.filter(|i| self.preferences.preview && listing::is_text(i)) else { return };
        let (path, modified) = (item.path(), item.modified);
        if self.text.as_ref().is_some_and(|t| t.0 == path && t.1 == modified) {
            return;
        }
        self.text = Some((path.clone(), modified, None));
        cx.poster.run(move || {
            let text = listing::beginning(&path);
            Message::Text(path, text)
        });
    }

    fn notify(&mut self, cx: Context, text: String) {
        self.notice = Some((text, false));
        cx.timer(TIMER_NOTICE, 6000);
        cx.redraw();
    }

    /// Moves the list a part of the way to where it should be, with every drawing.
    fn glide(&mut self, c: &Canvas) {
        let most = self.layout.most_scroll();
        let tab = self.tab_mut();
        tab.target = tab.target.clamp(0.0, most);
        let way = tab.target - tab.scroll;
        if way.abs() < 1.0 {
            tab.scroll = tab.target;
        } else {
            // the same on every screen, however often it is drawn
            tab.scroll += way * (1.0 - (-c.passed() / 0.03).exp());
            c.keep_moving();
        }
    }

    // ---- keyboard ----

    fn key(&mut self, cx: Context, key: Key) {
        if self.settings.is_some() {
            return self.settings_key(cx, key);
        }
        if std::mem::take(&mut self.keys) && key.code == VK_ESCAPE {
            return cx.redraw();
        }
        if self.editing_key(cx, &key) {
            return;
        }
        if self.facts.is_some() || self.ask.is_some() {
            match key.code {
                VK_ESCAPE | VK_RETURN => self.close_card(cx),
                VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
                VK_SPACE => {
                    if let Some(hit) = self.hot.clone() {
                        self.press(cx, hit);
                    }
                }
                _ => {}
            }
            return cx.redraw();
        }
        if key.code == VK_ESCAPE && self.working > 0 {
            archive::stop_all();
            return;
        }
        let Key { code, ctrl, shift, alt } = key;
        let digit = (VK_1.0..=VK_2.0).contains(&code.0);
        match code {
            VK_LEFT | VK_RIGHT if alt => self.go_back(cx, code == VK_RIGHT),
            VK_UP if alt => self.go_up(cx),
            VK_RETURN if alt => self.command(cx, Command::Properties),
            VK_D if alt => self.edit_address(cx),
            VK_P if alt => self.set(cx, Action::Preview),
            _ if alt => {}
            VK_TAB if ctrl => {
                let count = self.tabs.len();
                self.at = (self.at + if shift { count - 1 } else { 1 }) % count;
                self.switched(cx);
            }
            VK_T if ctrl && shift => self.reopen_tab(cx),
            VK_T if ctrl => {
                let place = self.tab().place.clone();
                self.new_tab(cx, place);
            }
            VK_W if ctrl => self.close_tab(cx, self.at),
            VK_F | VK_E if ctrl => self.edit_search(cx),
            VK_F3 => self.edit_search(cx),
            VK_L if ctrl => self.edit_address(cx),
            VK_N if ctrl && shift => self.command(cx, Command::NewFolder),
            VK_N if ctrl => {
                let folder = self.tab().place.folder().map(Path::to_path_buf);
                apps::FILES.start(folder);
            }
            VK_C if ctrl && shift => self.command(cx, Command::CopyPath),
            VK_C if ctrl => self.command(cx, Command::Copy),
            VK_X if ctrl => self.command(cx, Command::Cut),
            VK_V if ctrl => self.command(cx, Command::Paste),
            VK_Z if ctrl && shift => self.command(cx, Command::Redo),
            VK_Z if ctrl => self.command(cx, Command::Undo),
            VK_Y if ctrl => self.command(cx, Command::Redo),
            VK_A if ctrl => self.command(cx, Command::SelectAll),
            VK_H if ctrl => self.set(cx, Action::Hidden),
            VK_R if ctrl => self.refresh(cx),
            VK_OEM_COMMA if ctrl => self.press(cx, Hit::Settings),
            _ if ctrl && digit => self.set(cx, Action::Large(code == VK_2)),
            VK_F5 => self.refresh(cx),
            VK_F2 => self.command(cx, Command::Rename),
            VK_F1 => {
                self.keys = true;
                cx.redraw();
            }
            VK_DELETE => self.command(cx, if shift { Command::DeleteForever } else { Command::Delete }),
            VK_RETURN if self.pick.is_some() && self.tab().chosen().next().is_none() => self.choose(cx),
            VK_RETURN => self.command(cx, if ctrl { Command::OpenTab } else { Command::Open }),
            VK_BACK => self.go_back(cx, false),
            VK_ESCAPE if self.tab().searching() => self.clear_search(cx),
            VK_ESCAPE if self.pick.is_some() => cx.close(),
            VK_ESCAPE => {
                self.tab_mut().select_none();
                cx.redraw();
            }
            VK_APPS => self.menu(cx),
            VK_SPACE if ctrl => {
                if let Some(at) = self.tab().focus {
                    self.tab_mut().toggle(at);
                    cx.redraw();
                }
            }
            VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT | VK_HOME | VK_END | VK_PRIOR | VK_NEXT => self.walk(cx, &key),
            _ => {}
        }
    }

    /// The arrows and their neighbours.
    fn walk(&mut self, cx: Context, key: &Key) {
        let count = self.tab().items.len();
        if count == 0 {
            return;
        }
        let across = self.layout.across.max(1) as isize;
        let page = ((self.layout.list.bottom - self.layout.list.top) / self.layout.cell.1.max(1.0)) as isize * across;
        let last = count as isize - 1;
        let now = self.tab().focus.map(|f| f as isize);
        let to = match (key.code, now) {
            (VK_HOME, _) => 0,
            (VK_END, _) => last,
            (_, None) => 0,
            (VK_UP, Some(n)) => {
                if n >= across {
                    n - across
                } else {
                    n
                }
            }
            (VK_DOWN, Some(n)) => {
                if n + across <= last {
                    n + across
                } else {
                    last
                }
            }
            (VK_LEFT, Some(n)) if across > 1 => n - 1,
            (VK_RIGHT, Some(n)) if across > 1 => n + 1,
            (VK_PRIOR, Some(n)) => n - page,
            (VK_NEXT, Some(n)) => n + page,
            (_, Some(n)) => n,
        };
        let to = to.clamp(0, last) as usize;
        let tab = self.tab_mut();
        if key.shift {
            tab.select_to(to);
        } else if key.ctrl {
            tab.focus = Some(to);
        } else {
            tab.select_only(to);
        }
        self.reveal = Some(to);
        cx.redraw();
    }

    fn edit_search(&mut self, cx: Context) {
        self.tab_mut().search.select_all();
        self.editing = Editing::Search;
        cx.redraw();
    }

    fn edit_address(&mut self, cx: Context) {
        let path = self.tab().place.folder().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        self.editing = Editing::Address(Field::new(&path));
        (self.suggested, self.suggested_at) = (Vec::new(), None);
        cx.redraw();
    }

    /// Keys for the text that is being written. False if they mean something else.
    fn editing_key(&mut self, cx: Context, key: &Key) -> bool {
        let at = self.at;
        let field = match &mut self.editing {
            Editing::None => return false,
            Editing::Search => &mut self.tabs[at].search,
            Editing::Address(field) | Editing::Rename(_, field) | Editing::Password(field) => field,
            Editing::Name => match &mut self.pick {
                Some(pick) => &mut pick.name,
                None => return false,
            },
        };
        let edited = field.key(key);
        match (&self.editing, key.code) {
            (Editing::Search, VK_ESCAPE) => {
                self.editing = Editing::None;
                if self.tab().searching() {
                    self.clear_search(cx);
                }
            }
            // from the search box into what it found
            (Editing::Search, VK_RETURN | VK_DOWN) => {
                self.editing = Editing::None;
                if self.tab().searching() && !self.tab().items.is_empty() {
                    self.tab_mut().select_only(0);
                    self.reveal = Some(0);
                    if key.code == VK_RETURN {
                        self.command(cx, Command::Open);
                    }
                }
            }
            (Editing::Search, _) if edited == Edited::Text => self.search_typed(cx),
            (Editing::Address(_), _) if edited == Edited::Text => self.suggest(cx),
            (Editing::Address(_), VK_UP | VK_DOWN) => self.choose_suggested(key.code == VK_UP),
            (Editing::Address(_), VK_TAB) if !key.ctrl => {
                // takes the first one, and goes on inside it
                if self.suggested_at.is_none() {
                    self.choose_suggested(false);
                }
                if let (Editing::Address(field), false) = (&mut self.editing, self.suggested.is_empty()) {
                    field.typed('\\');
                    self.suggest(cx);
                }
            }
            (Editing::Address(_), VK_ESCAPE) if !self.suggested.is_empty() => {
                (self.suggested, self.suggested_for) = (Vec::new(), self.count());
            }
            (Editing::Address(field), VK_RETURN) => {
                let text = field.text();
                self.editing = Editing::None;
                self.go_to(cx, &text);
            }
            (Editing::Rename(..), VK_RETURN) => self.finish_rename(cx),
            (Editing::Name, VK_RETURN) => self.choose(cx),
            (Editing::Name, VK_ESCAPE) => cx.close(),
            (Editing::Password(_), VK_RETURN) => self.unlock(cx),
            (Editing::Password(_), VK_ESCAPE) => self.close_card(cx),
            (_, VK_ESCAPE) => self.editing = Editing::None,
            _ if edited == Edited::No && (key.ctrl || key.alt) => return false,
            _ => {}
        }
        cx.redraw();
        true
    }

    fn typed(&mut self, cx: Context, c: char) {
        if self.settings.is_some() {
            return;
        }
        let at = self.at;
        match &mut self.editing {
            Editing::Search => {
                if self.tabs[at].search.typed(c) {
                    self.search_typed(cx);
                }
            }
            Editing::Address(field) => {
                if field.typed(c) {
                    self.suggest(cx);
                }
            }
            Editing::Rename(_, field) | Editing::Password(field) => drop(field.typed(c)),
            Editing::Name => drop(self.pick.as_mut().map(|p| p.name.typed(c))),
            Editing::None => {
                if self.facts.is_some() {
                    return;
                }
                if c.is_control() || (c == ' ' && self.typed.0.is_empty()) {
                    return;
                }
                if self.typed.1.elapsed() > Duration::from_secs(1) {
                    self.typed.0.clear();
                }
                self.typed.0.push(c);
                self.typed.1 = Instant::now();
                // the same letter again: the next name with it
                let first = self.typed.0.chars().next();
                let repeated = self.typed.0.chars().count() > 1 && self.typed.0.chars().all(|d| Some(d) == first);
                let text = if repeated { c.to_string() } else { self.typed.0.clone() };
                let from = self.tab().focus.map_or(0, |f| f + (text.chars().count() == 1) as usize);
                if let Some(found) = self.tab().starting_with(&text, from) {
                    self.tab_mut().select_only(found);
                    self.reveal = Some(found);
                }
            }
        }
        cx.redraw();
    }

    // ---- mouse ----

    fn press(&mut self, cx: Context, hit: Hit) {
        match hit {
            Hit::Tab(at) => {
                self.at = at;
                self.switched(cx);
            }
            Hit::CloseTab(at) => self.close_tab(cx, at),
            Hit::NewTab => self.new_tab(cx, Place::Home),
            Hit::Back => self.go_back(cx, false),
            Hit::Forward => self.go_back(cx, true),
            Hit::Up => self.go_up(cx),
            Hit::Refresh => {
                self.refresh(cx);
                self.look_around(cx);
            }
            Hit::View => self.set(cx, Action::Large(!self.way.large)),
            Hit::Below(place) => match place.folder().map(Path::to_path_buf) {
                Some(folder) => cx.poster.run(move || Message::Below(extra::folders(&folder, "", 100))),
                None => self.below_menu(cx, self.drives.iter().map(|d| d.path.clone()).collect()),
            },
            Hit::Suggested(at) => {
                if let Some(folder) = self.suggested.get(at).cloned() {
                    self.go(cx, Place::Folder(folder));
                }
            }
            Hit::Checksum => {
                let Some((facts, file)) = self.facts.as_mut().and_then(|f| f.one_file().map(|p| (f, p))) else {
                    return;
                };
                match &facts.checksum {
                    Sum256::Is(sum) => {
                        shell::copy_text(sum);
                        self.notify(cx, "The checksum is on the clipboard".into());
                    }
                    Sum256::Counting => {}
                    Sum256::No => {
                        facts.checksum = Sum256::Counting;
                        let number = facts.number;
                        cx.poster.run(move || {
                            let sum = extra::checksum(&file, || facts::is_newest(number));
                            Message::Checksum(file, sum)
                        });
                    }
                }
            }
            Hit::Preview => self.set(cx, Action::Preview),
            Hit::Settings => self.show_settings(cx, Some(settings::Tab::General)),
            Hit::Address => self.edit_address(cx),
            Hit::Search => self.edit_search(cx),
            Hit::ClearSearch => {
                self.editing = Editing::None;
                self.clear_search(cx);
            }
            Hit::Scope(everywhere) => {
                self.tab_mut().everywhere = everywhere;
                self.search_typed(cx);
            }
            Hit::InstantSearch => self.show_settings(cx, Some(settings::Tab::Search)),
            Hit::Go(place) => {
                self.editing = Editing::None;
                self.go(cx, place);
            }
            Hit::Pause(at) => {
                self.transfers.get(at).iter().for_each(|t| t.pause());
                self.show_transfers(cx);
            }
            Hit::Stop(at) => self.transfers.get(at).iter().for_each(|t| t.stop()),
            Hit::Restore => self.command(cx, Command::Restore),
            Hit::EmptyBin => self.command(cx, Command::EmptyBin),
            Hit::Column(column) => self.sort_by(cx, column),
            Hit::Setting(action) => self.set(cx, action),
            Hit::Scroll | Hit::Card | Hit::Password | Hit::Name => {}
            Hit::Choose => self.choose(cx),
            Hit::Cancel => cx.close(),
            Hit::Filter => self.filter_menu(cx),
            Hit::WindowsDialog => self.give_back(cx),
            Hit::Network => self.show_network(cx, network::Tab::Connect, None),
            Hit::Share => self.show_network(cx, network::Tab::Share, None),
            Hit::ExtractAll(there) => {
                self.command(cx, if there { Command::ExtractTo } else { Command::ExtractAll });
            }
            Hit::CloseCard => self.close_card(cx),
            Hit::Unlock => self.unlock(cx),
            Hit::Switch(bit) => {
                if let Some(facts) = &mut self.facts {
                    let now = if bit == Bit::Hidden { facts.hidden } else { facts.read_only };
                    let result = facts::set(&mut facts.items, bit, now != Some(true));
                    facts.look_again();
                    if let Err(e) = result {
                        self.notify(cx, e);
                    }
                }
            }
            Hit::WindowsProperties => {
                if let Some(path) = self.facts.as_ref().and_then(|f| f.items.first()).map(Item::path) {
                    self.close_card(cx);
                    cx.later(move |hwnd| shell::properties(hwnd, &path));
                }
            }
        }
        cx.redraw();
    }

    fn sort_by(&mut self, cx: Context, column: Column) {
        // sizes and dates are most often wanted largest and newest first
        let natural = matches!(column, Column::Size | Column::Modified);
        if self.tab().searching() {
            let tab = self.tab_mut();
            tab.search_sort = match tab.search_sort {
                Some((c, descending)) if c == column && descending == natural => Some((c, !descending)),
                Some((c, _)) if c == column => None, // the third time: the best match first again
                _ => Some((column, natural)),
            };
            return self.search_typed(cx);
        }
        let folder = self.tab().place.folder().map(Path::to_path_buf);
        let descending = if self.way.sort == column { !self.way.descending } else { natural };
        self.preferences.set_way(folder.as_deref(), Way { sort: column, descending, ..self.way });
        self.sort_tabs();
    }

    /// After the order was changed, for one folder or for all.
    fn sort_tabs(&mut self) {
        self.preferences.save();
        self.way = self.preferences.way(self.tab().place.folder());
        for tab in self.tabs.iter_mut().filter(|t| !t.searching()) {
            let way = self.preferences.way(tab.place.folder());
            tab.sort(way.sort, way.descending);
        }
    }

    fn mouse_down(&mut self, cx: Context, canvas: MousePoint, button: Button, double: bool, ctrl: bool, shift: bool) {
        let MousePoint { x, y } = canvas;
        self.name_clicked = None;
        match button {
            Button::Back if self.settings.is_some() => return self.show_settings(cx, None),
            // nothing moves behind a card
            Button::Back | Button::Forward if self.settings.is_some() || self.facts.is_some() || self.ask.is_some() => {
                return;
            }
            Button::Back => return self.go_back(cx, false),
            Button::Forward => return self.go_back(cx, true),
            _ => {}
        }
        if self.notice.is_some() && button == Button::Left && self.on_notice(x, y) {
            if self.notice.take().is_some_and(|n| n.1) {
                apps::open_launcher();
            }
            return cx.redraw();
        }
        self.keys = false;
        let hit = page::hit(&self.spots, x, y);
        let on_item =
            self.settings.is_none() && !(self.tab().place == Place::Home && !self.tab().searching()) && hit.is_none();
        if self.facts.is_some() || self.ask.is_some() {
            if hit == Some(Hit::Password) {
                return self.click_text(cx, x, shift, double);
            }
            return if button == Button::Left {
                hit.into_iter().for_each(|h| self.press(cx, h))
            };
        }
        // a click anywhere else ends writing
        if let Editing::Rename(..) = self.editing {
            if inside(&self.layout.rename, x, y) {
                return self.click_text(cx, x, shift, double);
            }
            self.finish_rename(cx);
        } else if matches!(self.editing, Editing::Address(_)) && hit == Some(Hit::Address)
            || matches!(self.editing, Editing::Search) && hit == Some(Hit::Search)
            || hit == Some(Hit::Name)
        {
            if hit == Some(Hit::Name) {
                self.editing = Editing::Name;
            }
            return self.click_text(cx, x, shift, double);
        }
        if !matches!(self.editing, Editing::Search) || hit != Some(Hit::Search) {
            self.editing = Editing::None;
        }
        match (hit, button) {
            (Some(Hit::Scroll), Button::Left) => return self.grab_scroll(cx, y),
            (Some(hit), Button::Left) => {
                let on_tab = matches!(hit, Hit::Tab(_));
                self.press(cx, hit);
                if on_tab {
                    self.drag = Drag::Tab;
                    cx.capture();
                }
                return;
            }
            (Some(Hit::Tab(at) | Hit::CloseTab(at)), Button::Middle) => return self.close_tab(cx, at),
            (Some(Hit::Go(place)), Button::Middle) => return self.new_tab(cx, place),
            _ => {}
        }
        if !on_item || !inside(&self.layout.list, x, y) {
            return cx.redraw();
        }
        let scroll = self.tab().scroll.round();
        let item = self.layout.item_at(x, y, scroll, self.tab().items.len());
        match (item, button) {
            (Some(at), Button::Middle) => {
                let item = self.tab().items[at].clone();
                if item.folder {
                    self.open(cx, &item, true);
                }
            }
            (Some(at), Button::Right) => {
                if !self.tab().selected[at] {
                    self.tab_mut().select_only(at);
                }
            }
            (Some(at), _) if double && !ctrl && !shift => {
                let item = self.tab().items[at].clone();
                self.tab_mut().select_only(at);
                self.open(cx, &item, false);
            }
            (Some(at), _) => {
                let was = self.tab().selected[at];
                let tab = self.tab_mut();
                if shift {
                    tab.select_to(at);
                } else if ctrl {
                    tab.toggle(at);
                } else if !was {
                    tab.select_only(at);
                }
                // a click on one of several selected files means that one, but only if they aren't dragged
                self.drag = Drag::Press { x, y, item: at, only: was && !ctrl && !shift };
                let on_name = self.layout.name.is_some_and(|(i, area)| i == at && inside(&area, x, y));
                let alone = was && !ctrl && !shift && button == Button::Left && self.tab().chosen().count() == 1;
                if alone && on_name && !self.tab().in_bin() && self.in_front.elapsed().as_millis() > 300 {
                    self.name_clicked = Some(self.tab().items[at].path());
                }
                cx.capture();
            }
            (None, button) => {
                if !ctrl && !shift {
                    self.tab_mut().select_none();
                }
                if button == Button::Left {
                    let from = self.in_list(x, y);
                    self.drag = Drag::Select { from, to: from, before: self.tab().selected.clone() };
                    cx.capture();
                }
            }
        }
        cx.redraw();
    }

    /// A point of the window as a point of the list.
    fn in_list(&self, x: f32, y: f32) -> (f32, f32) {
        (x - self.layout.list.left, y - self.layout.list.top + self.tab().scroll.round())
    }

    /// The text that is being written, or the one in the search.
    fn written(&mut self) -> &mut Field {
        match (&mut self.editing, &mut self.pick) {
            (Editing::Address(field) | Editing::Rename(_, field) | Editing::Password(field), _) => field,
            (Editing::Name, Some(pick)) => &mut pick.name,
            _ => &mut self.tabs[self.at].search,
        }
    }

    fn click_text(&mut self, cx: Context, x: f32, extend: bool, double: bool) {
        self.written().press(x, double, extend);
        self.drag = Drag::Text;
        cx.capture();
        cx.redraw();
    }

    fn grab_scroll(&mut self, cx: Context, y: f32) {
        let d = self.dpi;
        let Some(thumb) = self.layout.thumb(self.tab().scroll, d) else { return };
        let inside_thumb = (thumb.top..thumb.bottom).contains(&y);
        let grab = if inside_thumb { y - thumb.top } else { (thumb.bottom - thumb.top) / 2.0 };
        self.drag = Drag::Scroll { grab };
        cx.capture();
        self.drag_scroll(cx, y, grab);
    }

    fn drag_scroll(&mut self, cx: Context, y: f32, grab: f32) {
        let l = self.layout;
        let Some(thumb) = l.thumb(0.0, self.dpi) else { return };
        let way = (l.list.bottom - l.list.top) - (thumb.bottom - thumb.top);
        let part = ((y - grab - l.list.top) / way.max(1.0)).clamp(0.0, 1.0);
        let tab = self.tab_mut();
        tab.scroll = part * l.most_scroll();
        tab.target = tab.scroll;
        cx.redraw();
    }

    fn mouse_moved(&mut self, cx: Context, x: f32, y: f32) {
        self.mouse = (x, y);
        match &self.drag {
            Drag::Press { x: from_x, y: from_y, .. } => {
                if (x - from_x).hypot(y - from_y) > 6.0 * self.dpi {
                    self.drag = Drag::None;
                    self.name_clicked = None;
                    if self.tab().in_bin() {
                        return cx.release();
                    }
                    let files = self.tab().paths();
                    if files.first().is_some_and(|f| archive::is_entry(f)) {
                        let tell = self.teller(cx);
                        cx.release();
                        if !self.locked(cx, &files) {
                            cx.later(move |_| ops::drag_lent(&files, tell));
                        }
                        return;
                    }
                    cx.later(move |hwnd| {
                        let _ = unsafe { ReleaseCapture() };
                        let _ = ops::drag(hwnd, &files);
                    });
                }
                return;
            }
            Drag::Select { from, before, .. } => {
                let l = self.layout;
                let (from, to) = (*from, self.in_list(x, y));
                let (left, right) = (from.0.min(to.0), from.0.max(to.0));
                let (top, bottom) = (from.1.min(to.1), from.1.max(to.1));
                let selected = before.iter().enumerate().map(|(at, was)| {
                    let (column, row) = ((at % l.across) as f32, (at / l.across) as f32);
                    let (cx, cy) = (column * l.cell.0, row * l.cell.1);
                    *was || (cx < right && cx + l.cell.0 > left && cy < bottom && cy + l.cell.1 > top)
                });
                let (selected, before) = (selected.collect(), before.clone());
                let tab = self.tab_mut();
                tab.selected = selected;
                // at the edge the list moves along
                if y < l.list.top {
                    tab.target -= l.list.top - y;
                } else if y > l.list.bottom {
                    tab.target += y - l.list.bottom;
                }
                self.drag = Drag::Select { from, to, before };
                return cx.redraw();
            }
            Drag::Scroll { grab } => {
                let grab = *grab;
                return self.drag_scroll(cx, y, grab);
            }
            Drag::Text => {
                self.written().drag(x);
                return cx.redraw();
            }
            Drag::Tab => {
                if let Some(Hit::Tab(to) | Hit::CloseTab(to)) = page::hit(&self.spots, x, y)
                    && to != self.at
                    && to < self.tabs.len()
                {
                    let tab = self.tabs.remove(self.at);
                    self.tabs.insert(to, tab);
                    self.at = to;
                    cx.redraw();
                }
                return;
            }
            Drag::None => {}
        }
        self.point(cx);
    }

    /// Finds what is under the mouse.
    fn point(&mut self, cx: Context) {
        let (x, y) = self.mouse;
        let hot = page::hit(&self.spots, x, y);
        let listed = self.settings.is_none() && (self.tab().searching() || self.tab().place != Place::Home);
        let hot_item = if hot.is_none() && listed {
            self.layout.item_at(x, y, self.tab().scroll.round(), self.tab().items.len())
        } else {
            None
        };
        if (&self.hot, self.hot_item) != (&hot, hot_item) {
            (self.hot, self.hot_item) = (hot, hot_item);
            cx.redraw();
        }
    }

    fn mouse_up(&mut self, cx: Context, button: Button) {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::None => {}
            Drag::Press { item, only, .. } => {
                if only {
                    self.tab_mut().select_only(item);
                }
                if self.name_clicked.is_some() {
                    // it could still become a double click
                    cx.timer(TIMER_RENAME, unsafe { GetDoubleClickTime() });
                }
                cx.release();
            }
            _ => cx.release(),
        }
        if button == Button::Right && self.settings.is_none() && self.facts.is_none() && self.ask.is_none() {
            let (x, y) = self.mouse;
            if let Some(Hit::Tab(at) | Hit::CloseTab(at)) = page::hit(&self.spots, x, y) {
                return self.tab_menu(cx, at);
            }
            if let Some(Hit::Go(place)) = page::hit(&self.spots, x, y).filter(|h| *h != Hit::Go(Place::Home)) {
                return self.place_menu(cx, place);
            }
            if inside(&self.layout.list, x, y) && page::hit(&self.spots, x, y).is_none() {
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                if shift && !self.tab().in_bin() { self.command(cx, Command::FullMenu) } else { self.menu(cx) }
            }
        }
        cx.redraw();
    }

    fn on_notice(&self, x: f32, y: f32) -> bool {
        inside(&self.notice_area, x, y)
    }

    // ---- settings ----

    fn show_settings(&mut self, cx: Context, tab: Option<settings::Tab>) {
        (self.settings, self.hot, self.hot_item, self.editing) = (tab, None, None, Editing::None);
        self.replaced = explorer::replaced();
        if tab.is_some() {
            // the numbers change while a drive is being read
            cx.timer(TIMER_SERVICE, 1000);
            cx.poster.run(|| Message::Service(service::state()));
        } else {
            cx.stop_timer(TIMER_SERVICE);
        }
        cx.redraw();
    }

    fn settings_key(&mut self, cx: Context, key: Key) {
        match key.code {
            VK_ESCAPE => self.show_settings(cx, None),
            VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
            VK_RETURN | VK_SPACE => {
                if let Some(hit) = self.hot.clone() {
                    self.press(cx, hit);
                }
            }
            VK_UP | VK_DOWN => {
                let at = settings::TABS.iter().position(|t| Some(t.0) == self.settings).unwrap_or(0);
                let count = settings::TABS.len();
                let next = (at + if key.code == VK_UP { count - 1 } else { 1 }) % count;
                self.settings = Some(settings::TABS[next].0);
            }
            _ => {}
        }
        cx.redraw();
    }

    fn set(&mut self, cx: Context, action: Action) {
        let p = &mut self.preferences;
        match action {
            Action::Tab(tab) => self.settings = Some(tab),
            Action::Close => return self.show_settings(cx, None),
            Action::Theme(choice) => cx.later(move |_| choice.save()),
            Action::Hidden => {
                p.hidden = !p.hidden;
                self.refresh(cx);
            }
            Action::FolderSizes => {
                p.folder_sizes = !p.folder_sizes;
                self.refresh(cx);
            }
            // on the settings page it is about all folders
            Action::Large(large) if self.settings.is_some() => p.large = large,
            Action::Large(large) => {
                let folder = self.tabs[self.at].place.folder();
                p.set_way(folder, Way { large, ..self.way });
                self.way.large = large;
                self.reveal = self.tab().focus;
            }
            Action::Reopen => p.reopen = !p.reopen,
            Action::ReplaceExplorer => {
                if self.replaced {
                    explorer::give_back();
                } else if let Ok(program) = std::env::current_exe() {
                    explorer::replace(&program);
                }
                self.replaced = explorer::replaced();
            }
            Action::Preview => p.preview = !p.preview,
            Action::Dialogs => {
                p.dialogs = !p.dialogs;
                let on = p.dialogs;
                cx.poster.run(move || {
                    dialogs::set_wanted(on);
                    Message::Further
                });
            }
            Action::Service(job) => {
                if !std::mem::replace(&mut self.service_busy, true) {
                    cx.poster.run(move || Message::ServiceDone(service::run(job)));
                }
            }
            Action::Author => shell::open(update::AUTHOR),
            Action::Project => shell::open(update::PROJECT),
            Action::Launcher => apps::open_launcher(),
        }
        self.preferences.save();
        cx.redraw();
    }

    // ---- news from other threads ----

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Listed { tab, number, result } => {
                let sizes = self.preferences.folder_sizes;
                let Some(at) = self.tabs.iter().position(|t| t.id == tab && t.number == number) else { return };
                let tab = &mut self.tabs[at];
                tab.loading = false;
                match result {
                    Ok((mut items, growing)) => {
                        // its size changes without Windows telling: look again soon, then less and less often
                        if at == self.at {
                            self.looks = if growing { self.looks + 1 } else { 0 };
                            if growing && self.looks < 8 {
                                cx.timer(TIMER_LOOK, 500 << self.looks);
                            }
                        }
                        // folders keep the sizes they had until the new ones are here
                        let old: std::collections::HashMap<_, _> =
                            tab.items.iter().filter(|i| i.folder).map(|i| (i.name.as_str(), i.size)).collect();
                        for item in items.iter_mut().filter(|i| i.folder && i.size.is_none()) {
                            item.size = old.get(item.name.as_str()).copied().flatten();
                        }
                        tab.error = None;
                        tab.set(items);
                        if tab.select_wanted() && at == self.at {
                            self.reveal = self.tabs[at].focus;
                        }
                        if let Some(folder) = self.tabs[at]
                            .place
                            .folder()
                            .map(Path::to_path_buf)
                            .filter(|f| sizes && !archive::is_inside(f))
                        {
                            cx.poster.run(move || {
                                let sizes = find::folder_sizes(&folder);
                                Message::Sizes(folder, sizes)
                            });
                        }
                    }
                    Err(e) => {
                        tab.set(Vec::new());
                        tab.error = Some(e.to_string());
                        let archive = tab.place.folder().and_then(archive::split).map(|s| s.0);
                        if let (Fail::Password(wrong), Some(archive), true) = (e, archive, at == self.at) {
                            self.ask_password(cx, archive, wrong, Task::Look);
                        }
                    }
                }
                if self.report_time {
                    self.listed = true;
                }
            }
            Message::Changed(place) => {
                for at in 0..self.tabs.len() {
                    let tab = &self.tabs[at];
                    if tab.place == place && !tab.searching() {
                        let before = std::mem::replace(&mut self.at, at);
                        self.refresh(cx);
                        self.at = before;
                    }
                }
            }
            Message::Sizes(folder, sizes) => {
                let sizes: std::collections::HashMap<String, u64> = sizes.into_iter().collect();
                let Way { sort, descending, .. } = self.preferences.way(Some(&folder));
                for tab in self.tabs.iter_mut().filter(|t| t.place.folder() == Some(&folder) && !t.searching()) {
                    for item in tab.items.iter_mut().filter(|i| i.folder) {
                        item.size = sizes.get(&item.name).copied();
                    }
                    if sort == Column::Size && !sizes.is_empty() {
                        tab.sort(sort, descending);
                    }
                }
            }
            Message::Found(answer) => {
                let hidden = self.preferences.hidden;
                let Some(at) = self.tabs.iter().position(|t| t.number == answer.number) else { return };
                let tab = &mut self.tabs[at];
                if !tab.searching() {
                    return;
                }
                let mut items = answer.items;
                if !hidden {
                    items.retain(|i| i.attributes & listing::HIDDEN == 0);
                }
                (tab.loading, tab.instant) = (answer.more, answer.instant);
                tab.total = if (answer.total as usize) < find::MOST { items.len() as u64 } else { answer.total };
                tab.set(items);
            }
            Message::Icon(key, pixels) => self.pictures.push((key, pixels)), // needs the canvas
            Message::Drives(drives) => self.drives = drives,
            Message::OwnDrives(drives) if self.drives.is_empty() => self.drives = drives,
            Message::OwnDrives(_) => {}
            Message::Disconnected(result, drives) => {
                self.drives = drives;
                self.notify(cx, result.map_or_else(|why| why, |()| "Disconnected. The files are still there".into()));
            }
            Message::Service(state) => {
                let running = |s: &service::State| matches!(s, service::State::Running(_));
                if self.settings.is_some() {
                    cx.timer(TIMER_SERVICE, state.pause());
                }
                let started = running(&state) && !running(&self.service);
                self.service = state;
                if started && self.settings.is_none() {
                    self.refresh(cx); // now with sizes
                }
            }
            Message::ServiceDone(result) => {
                self.service_busy = false;
                if let Err(e) = result {
                    self.notify(cx, e);
                }
                cx.poster.run(|| Message::Service(service::state()));
            }
            Message::Update(update::State::Available(version)) => {
                self.notify(cx, format!("Version {version} is available"));
                self.notice.as_mut().unwrap().1 = true;
            }
            Message::Update(_) => {}
            Message::Dropped { files, to, .. } if to == Path::new(ops::TO_SHARE) => {
                return self.in_network(cx, Event::Dropped(files));
            }
            Message::Dropped { files, to, copy } => {
                self.run(cx, if copy { Op::Copy { files, to } } else { Op::Move { files, to } })
            }
            Message::Done { result, select, rename, words } => {
                self.show_transfers(cx);
                words.into_iter().for_each(|w| self.notify(cx, w));
                match result {
                    Ok(undo) => {
                        if undo.is_some() {
                            self.redo.clear();
                        }
                        self.undo.extend(undo);
                        // unless another folder is shown by now
                        let new = rename.filter(|new| new.parent() == self.tab().place.folder());
                        if let (Some(new), Some(name)) = (new, select.first()) {
                            self.editing = Editing::Rename(new, Field::new(name));
                        }
                        self.tab_mut().wanted = select;
                    }
                    Err(e) => self.notify(cx, e),
                }
                self.refresh(cx);
            }
            Message::Back { redo, result, select } => {
                self.show_transfers(cx);
                let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
                match result {
                    Ok(again) => to.extend(again),
                    Err((words, left)) => {
                        // what is left can be taken back once nothing is in the way
                        from.extend(Some(left).filter(|l| !l.files().is_empty()));
                        self.notify(cx, words);
                    }
                }
                self.tab_mut().wanted = select;
                self.refresh(cx);
            }
            Message::ForTab(work, id) => self.for_tab(cx, work, id),
            Message::Below(folders) => self.below_menu(cx, folders),
            Message::Suggested(number, folders) => {
                if number == self.suggested_for {
                    self.suggested = folders;
                }
            }
            Message::Checksum(file, sum) => {
                let copied = extra::copied_checksum();
                let facts = self.facts.as_mut().filter(|f| f.one_file().as_ref() == Some(&file));
                match (facts, sum) {
                    (Some(facts), Ok(Some(sum))) => facts.show_checksum(sum, copied),
                    (Some(facts), Err(e)) => {
                        facts.checksum = Sum256::No;
                        self.notify(cx, e);
                    }
                    _ => {}
                }
            }
            Message::Chose(command) => self.command(cx, command),
            Message::ChoseFor(command, place) => self.chose_for(cx, command, place),
            Message::MenuClosed => self.marked = None,
            Message::Several(several) => {
                if let Some(pick) = &mut self.pick {
                    (pick.several, pick.chosen) = (several, Vec::new());
                }
            }
            Message::Filter(filter) => {
                if let Some(pick) = &mut self.pick {
                    let before = std::mem::replace(&mut pick.filter, filter);
                    let filters = &pick.asked.filters;
                    if pick.asked.kind == Kind::Save
                        && let Some(now) = filters.get(filter)
                        && let Some(name) = dialogs::renamed(&pick.name.text(), filters.get(before), now)
                    {
                        pick.name = Field::new(&name);
                    }
                    self.refresh(cx);
                }
            }
            Message::Answered(answer) => self.answered(cx, answer),
            Message::Network(message) => return self.in_network(cx, Event::Message(message)),
            Message::Folders(message) => {
                self.folders.receive(message, cx, Message::Folders);
                return;
            }
            Message::Text(path, text) => {
                if let Some(shown) = self.text.as_mut().filter(|t| t.0 == path) {
                    shown.2 = Some(text.unwrap_or_default());
                }
            }
            Message::Working(words) => self.notify(cx, words),
            Message::Further => self.show_transfers(cx),
            Message::Over(task, result) => self.over(cx, task, result),
            Message::Facts(facts) => {
                // counting goes on, but a card that was closed stays closed
                let first = self.facts.is_none() && !facts.rows.is_empty() && facts::is_newest(facts.number);
                if first || self.facts.as_ref().is_some_and(|f| f.number <= facts.number) {
                    self.facts = Some(*facts);
                }
            }
            Message::Typed { tab, from, path, file } => {
                if self.tab().id == tab && self.tab().place == from {
                    self.go_to_typed(cx, path, file);
                }
            }
            Message::Follow(folder) => {
                if !folder.as_os_str().is_empty() {
                    self.go(cx, Place::Folder(folder));
                }
            }
        }
        cx.redraw();
    }
}

fn drop_bool(_: bool) {}

fn work_is_all(work: TabWork) -> bool {
    matches!(work, TabWork::CloseOthers)
}

struct MousePoint {
    x: f32,
    y: f32,
}

impl App for Files {
    type Message = Message;

    fn draw(&mut self, canvas: &Canvas) -> windows::core::Result<()> {
        self.dpi = canvas.dpi;
        self.notice_area = canvas.notice_box();
        for (key, pixels) in std::mem::take(&mut self.pictures) {
            self.icons.loaded(canvas, key, pixels);
        }
        self.paint(canvas)?;
        if self.folders.is_open() {
            self.drops.areas.lock().unwrap().clear(); // nothing is dropped behind the card
            self.folders.draw(canvas)?;
        }
        if self.listed {
            let count = self.tab().items.len();
            let _ = writeln!(std::io::stdout(), "{count} items on screen {:.0} ms after launch", shell::since_launch());
            fast_common::window::leave();
        }
        Ok(())
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        let held = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) } < 0;
        let event = if self.network.is_some() {
            match event.input() {
                Ok(event) => return self.in_network(cx, event),
                Err(event) => event,
            }
        } else {
            event
        };
        let event = match self.folders.event(event, cx, Message::Folders) {
            Step::App(event) => event,
            Step::Taken => return,
            Step::Chosen(folder, archives) => {
                let tasks = archives.into_iter().map(|a| Task::Extract(a, To::New(folder.clone())));
                return tasks.for_each(|t| self.start(cx, t));
            }
        };
        match event {
            Event::Key(key) => {
                self.name_clicked = None;
                self.key(cx, key);
            }
            Event::Char(c) => self.typed(cx, c),
            Event::Move(x, y) => self.mouse_moved(cx, x, y),
            Event::Leave => {
                if self.hot.take().is_some() | self.hot_item.take().is_some() {
                    cx.redraw();
                }
            }
            Event::Down { button, x, y, double } => {
                self.mouse = (x, y);
                self.mouse_down(cx, MousePoint { x, y }, button, double, held(VK_CONTROL), held(VK_SHIFT));
            }
            Event::Up { button, x, y } => {
                self.mouse = (x, y);
                self.mouse_up(cx, button);
            }
            Event::Lost => self.drag = Drag::None,
            Event::Wheel { by, ctrl } => {
                if ctrl {
                    return self.set(cx, Action::Large(by > 0.0));
                }
                let step = if self.layout.across > 1 { self.layout.cell.1 } else { self.layout.cell.1 * 3.0 };
                self.tab_mut().target -= by * step;
                self.hot_item = None;
                cx.redraw();
            }
            Event::Timer(TIMER_NOTICE) => {
                cx.stop_timer(TIMER_NOTICE);
                self.notice = None;
                cx.redraw();
            }
            Event::Timer(TIMER_SERVICE) => {
                if !self.service_busy {
                    cx.poster.run(|| Message::Service(service::state()));
                }
            }
            Event::Timer(TIMER_LOOK) => {
                cx.stop_timer(TIMER_LOOK);
                if !self.tab().searching() && self.tab().place.folder().is_some() {
                    self.refresh(cx);
                }
            }
            Event::Timer(network::NOTICE) => self.in_network(cx, Event::Timer(network::NOTICE)),
            Event::Timer(TIMER_PICK) => self.look_after_pick(cx),
            Event::Timer(TIMER_RENAME) => {
                cx.stop_timer(TIMER_RENAME);
                let clicked = self.name_clicked.take();
                let still = clicked.is_some() && self.tab().paths().first() == clicked.as_ref();
                if still && self.settings.is_none() && matches!(self.editing, Editing::None) {
                    self.command(cx, Command::Rename);
                    cx.redraw();
                }
            }
            Event::Timer(_) => {}
            Event::Active(true) => {
                self.in_front = Instant::now();
                self.look_around(cx);
            }
            Event::Active(false) => self.name_clicked = None,
            Event::Dropped(_) => {} // see `ops::accept_drops`
            Event::Handed(_) | Event::Changed => {}
            Event::Settings => {
                self.preferences = Preferences::load();
                self.sort_tabs();
                self.refresh(cx);
            }
            Event::Message(message) => self.receive(cx, message),
        }
        // whatever happened may have selected another file
        self.name_choice();
        self.read_text(cx);
    }

    fn draggable(&self, x: f32, y: f32) -> bool {
        if let Some(network) = &self.network {
            return network.draggable(x, y);
        }
        y < TITLE * self.dpi && page::hit(&self.spots, x, y).is_none()
    }
}

impl Files {
    // ---- the network ----

    fn show_network(&mut self, cx: Context, tab: network::Tab, folder: Option<PathBuf>) {
        (self.hot, self.hot_item, self.settings, self.editing) = (None, None, None, Editing::None);
        self.network = Some(Box::new(cx.part(Message::Network, |cx| Network::new(cx, tab, folder))));
        cx.redraw();
    }

    fn in_network(&mut self, cx: Context, event: Event<network::Message>) {
        let Some(network) = &mut self.network else { return };
        cx.part(Message::Network, |cx| network.event(event, cx));
        let Some(done) = network.done.take() else { return };
        self.network = None;
        if let network::Done::Open(folder) = done {
            self.go(cx, Place::Folder(folder));
        }
        self.look_around(cx);
        cx.redraw();
    }

    // ---- a file for another program ----

    fn begin_pick(&mut self, cx: Context, asked: Asked) {
        let mut name = Field::new(if asked.kind == Kind::Folder { "" } else { &asked.name });
        if asked.kind == Kind::Save {
            let stem = Path::new(&asked.name).file_stem().map_or(0, |s| s.to_string_lossy().chars().count());
            name.select(0, stem);
        }
        // as Windows' own: a list, whatever is chosen for Fast Files itself is not changed
        let (for_later, filter) = (asked.clone(), asked.filter);
        self.pick = Some(Pick { asked, name, filter, several: false, chosen: Vec::new(), answering: false });
        cx.poster.run(move || Message::Several(dialogs::takes_several(&for_later)));
        cx.timer(TIMER_PICK, 250);
        let dialog = self.pick.as_ref().map_or(0, |p| p.asked.dialog());
        cx.later(move |hwnd| {
            dialogs::belongs_to(hwnd, Some(dialog));
            window::to_front(hwnd);
        });
    }

    /// Which files are shown. Folders always are.
    fn wanted_files(&self) -> impl Fn(&str) -> bool + Send + 'static {
        let filter = self.pick.as_ref().and_then(|p| p.asked.filters.get(p.filter)).cloned();
        let folders = self.pick.as_ref().is_some_and(|p| p.asked.kind == Kind::Folder);
        move |name| !folders && filter.as_ref().is_none_or(|f| f.fits(name))
    }

    /// What is selected becomes the name.
    fn name_choice(&mut self) {
        let one = self.pick.as_ref().is_some_and(|p| !p.several);
        if one && matches!(self.drag, Drag::None) && self.tab().chosen().count() > 1 {
            // it takes one: the one that was chosen last
            let tab = self.tab_mut();
            match tab.focus.filter(|f| tab.selected[*f]) {
                Some(at) => tab.select_only(at),
                None => tab.select_none(),
            }
        }
        let paths = self.tab().paths();
        let folders: Vec<bool> = self.tab().chosen().map(|i| i.folder).collect();
        let Some(pick) = &mut self.pick else { return };
        if pick.chosen == paths {
            return;
        }
        let meant = |folder: &bool| *folder == (pick.asked.kind == Kind::Folder);
        let names: Vec<String> =
            paths.iter().zip(&folders).filter(|(_, f)| meant(f)).map(|(p, _)| tab::name_of(p)).collect();
        pick.chosen = paths;
        match names.as_slice() {
            [] => {}
            [name] => pick.name = Field::new(name),
            all => pick.name = Field::new(&all.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(" ")),
        }
    }

    /// The files that are meant by what is written, or a folder to go to.
    fn meant(&self) -> Result<Vec<PathBuf>, String> {
        let Some(pick) = &self.pick else { return Ok(Vec::new()) };
        let (text, folder) = (pick.name.text(), self.tab().place.folder().map(Path::to_path_buf));
        let text = text.trim();
        if pick.asked.kind == Kind::Folder {
            let chosen = self.tab().chosen().find(|i| i.folder).map(Item::path);
            return chosen.or(folder).map(|f| vec![f]).ok_or("Open or select a folder first.".into());
        }
        // what is selected, if that is what is written
        let chosen: Vec<PathBuf> = self.tab().chosen().filter(|i| !i.folder).map(Item::path).collect();
        let names: Vec<String> = if text.starts_with('"') {
            text.split('"').map(str::trim).filter(|n| !n.is_empty()).map(String::from).collect()
        } else {
            vec![text.to_string()]
        };
        if !chosen.is_empty() && chosen.iter().map(|p| tab::name_of(p)).eq(names.iter().cloned()) {
            return Ok(chosen);
        }
        if text.is_empty() {
            return Err("Select a file, or write its name.".into());
        }
        let place = |name: &String| {
            let path = Path::new(name);
            let bad = |c: char| c.is_control() || "<>|?*\"".contains(c);
            if name.contains(bad) {
                return Err("A name can’t have any of these: < > | ? * \"".to_string());
            }
            match &folder {
                _ if path.is_absolute() => Ok(path.to_path_buf()),
                Some(folder) => Ok(folder.join(path)),
                None => Err("Open a folder first.".into()),
            }
        };
        names.iter().map(place).collect()
    }

    fn choose(&mut self, cx: Context) {
        let mut paths = match self.meant() {
            Ok(paths) => paths,
            Err(words) => return self.notify(cx, words),
        };
        let Some(pick) = &mut self.pick else { return };
        if pick.asked.kind != Kind::Folder
            && let [one] = paths.as_slice()
            && one.is_dir()
        {
            // a folder that was written or is selected: go there
            (pick.name, pick.chosen) = (Field::default(), Vec::new());
            let place = Place::Folder(one.clone());
            return self.go(cx, place);
        }
        if paths.iter().any(|p| archive::is_entry(p) || archive::is_copy(p)) {
            return self.notify(cx, "That is in an archive. Extract it first.".into());
        }
        if !pick.several {
            paths.truncate(1);
        }
        if paths.is_empty() || std::mem::replace(&mut pick.answering, true) {
            return;
        }
        let (asked, filter) = (pick.asked.clone(), pick.filter);
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            let _ = unsafe { ShowWindow(hwnd, SW_HIDE) };
            // Windows closes a window together with the one it belongs to, and this one still waits for the answer
            dialogs::belongs_to(hwnd, None);
            poster.run(move || Message::Answered(dialogs::answer(&asked, &paths, filter)));
        });
    }

    /// Windows' own window instead, this time.
    fn give_back(&mut self, cx: Context) {
        if let Some(pick) = &self.pick {
            dialogs::answers_for(0);
            dialogs::reveal(pick.asked.dialog());
            cx.close();
        }
    }

    fn filter_menu(&self, cx: Context) {
        let Some(pick) = &self.pick else { return };
        let item = |(i, f): (usize, &dialogs::Filter)| {
            MenuItem::new(f.name.replace('&', "&&"), i).symbol(if i == pick.filter { "\u{E73E}" } else { "" })
        };
        let items = pick.asked.filters.iter().enumerate().map(item).collect();
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(filter) = window::menu(hwnd, items) {
                poster.post(Message::Filter(filter));
            }
        });
    }

    fn look_after_pick(&mut self, cx: Context) {
        let Some(pick) = self.pick.as_ref().filter(|p| !p.answering) else { return };
        if !dialogs::still_asks(&pick.asked) {
            cx.close(); // the program that asked is gone
        } else if dialogs::is_in_front(&pick.asked) {
            cx.later(window::to_front);
        }
    }

    fn answered(&mut self, cx: Context, answer: dialogs::Answer) {
        let Some(pick) = &mut self.pick else { return };
        pick.answering = false;
        if answer == dialogs::Answer::Again {
            let dialog = pick.asked.dialog();
            return cx.later(move |hwnd| {
                dialogs::belongs_to(hwnd, Some(dialog));
                let _ = unsafe { ShowWindow(hwnd, SW_SHOW) };
                window::to_front(hwnd);
            });
        }
        dialogs::answers_for(0);
        cx.close();
    }
}

fn at_the_end() {
    if !window::is_broken() {
        dialogs::cancel(); // else Windows' own window comes back
    }
    ops::leave_on_clipboard();
}

fn main() {
    let mut arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let report_time = arguments.first().is_some_and(|a| a == "--time");
    if report_time {
        arguments.remove(0);
    }
    // called by the uninstaller
    if arguments.first().is_some_and(|a| a == "--give-back") {
        resident::DIALOGS.quit();
        return explorer::give_back();
    }
    if arguments.first().is_some_and(|a| a == network::share::SWITCH) {
        return network::share::help(&arguments.get(1).map(|a| a.to_string_lossy()).unwrap_or_default());
    }
    if arguments.first().is_some_and(|a| a == "--stop-sharing") {
        // the launcher and the uninstaller ask for this
        std::process::exit(network::share::stop_all().is_err().into());
    }
    let network = [(network::SWITCH, network::Tab::Connect), (network::SHARE, network::Tab::Share)]
        .into_iter()
        .find(|(switch, _)| arguments.first().is_some_and(|a| a == switch))
        .map(|(_, tab)| (tab, arguments.drain(..).nth(1).map(PathBuf::from)));
    // the launcher changed the setting
    if arguments.first().is_some_and(|a| a == "--dialogs-changed") {
        return dialogs::set_wanted(dialogs::wanted());
    }
    if arguments.first().is_some_and(|a| a == "--dialogs") {
        let _ = dialogs::watch();
        return;
    }
    let mut asked = None;
    if arguments.first().is_some_and(|a| a == "--pick") {
        let Some(dialog) = arguments.get(1).and_then(|a| a.to_str()).and_then(|a| a.parse().ok()) else { return };
        asked = dialogs::ask(dialog);
        let Some(asked) = &asked else { return dialogs::reveal(dialog) };
        dialogs::answers_for(dialog);
        window::only_once();
        arguments = asked.folder.clone().or_else(dialogs::last_folder).map(Into::into).into_iter().collect();
    }
    // from the Start menu: with the words that are looked for
    let find = arguments.first().is_some_and(|a| a == "--find").then(|| arguments.drain(..).nth(1)).flatten();
    let search = arguments.first().is_some_and(|a| a == "--search");
    if search {
        arguments.remove(0);
    }
    let start = arguments.first().map(|a| {
        // "C:\" arrives as C:" because \" means a quotation mark
        let text = a.to_string_lossy().trim_end_matches('"').to_string();
        let text = if text.ends_with(':') { text + "\\" } else { text };
        if bin::is_meant(&text) { text.into() } else { std::path::absolute(&text).unwrap_or(text.into()) }
    });
    let (key, size, smallest) = match asked {
        Some(_) => (settings::PICK_KEY, (980, 640), (640, 440)),
        None => (settings::KEY, (1180, 760), (640, 720)),
    };
    let options = Options { name: "Fast Files", key, size, smallest, video: false };
    window::at_the_end(at_the_end);
    window::run(options, |cx, canvas| {
        let mut files = Files::new(cx, canvas, start, report_time, asked);
        if let Some(words) = find {
            files.tabs[0].search = Field::new(&words.to_string_lossy());
            files.tabs[0].everywhere = true;
            files.search(cx);
        }
        if search {
            files.edit_search(cx);
        }
        if let Some((tab, folder)) = network {
            files.show_network(cx, tab, folder);
        }
        files
    })
}

#[cfg(test)]
mod tests {
    use super::with_variables;

    #[test]
    fn variables() {
        let windows = std::env::var("SystemRoot").unwrap();
        assert_eq!(with_variables("%SystemRoot%\\Temp"), format!("{windows}\\Temp"));
        for plain in ["C:\\50% off", "%no such thing%", "100%", "%%", ""] {
            assert_eq!(with_variables(plain), plain);
        }
        assert_eq!(with_variables("5% of %SystemRoot%"), format!("5% of {windows}"));
    }
}
