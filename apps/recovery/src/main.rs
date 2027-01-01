//! Fast File Recovery: finds deleted files. The engine is `crates/recovery`; `work.rs` runs it, `view.rs` draws. See
//! docs/ARCHITECTURE.md. Nothing is ever written to the disk that is searched.
#![windows_subsystem = "windows"]

mod preview;
mod results;
mod view;
mod work;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use fast_common::canvas::{Canvas, Image, Rect, inside};
use fast_common::folders::{self, Ask, Files, Folders, Step};
use fast_common::page::{self, Spot};
use fast_common::scroll::Wheel;
use fast_common::shell::{self, Taskbar};
use fast_common::text::{Edited, Field};
use fast_common::theme::Choice;
use fast_common::window::{self, App, Busy, Button, Cx, Event, Item, Key, Options, Poster};
use fast_common::{dialog, text, update};
use fast_recovery::device::{self, DeviceInfo};
use fast_recovery::error::ScanError;
use fast_recovery::kinds::Category;
use fast_recovery::recover::Layout;
use fast_recovery::scan::{self, HitId, Summary};
use fast_recovery::{ImageEvent, RecoverEvent, ScanEvent, ScanMode, Session, SourceSpec};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

use preview::{Look, Looker};
use results::{Column, List, Ticks, View};
use work::{Begin, Job, Search, Shared};

const KEY: &str = "Software\\Akulav\\Fast File Recovery";
/// The timers: a message that goes away, and the next time the list is made while files are being found.
const NOTICE: usize = 1;
const LIST: usize = 2;
const IMAGES: dialog::Kinds<'static> = &[("Disk images", "*.img;*.dd;*.raw;*.bin;*.iso;*.vhd"), ("All files", "*.*")];
const IMAGE: &[&str] = &["img", "dd", "raw", "bin", "iso", "vhd"];
const SEARCH: &[&str] = &["ffrscan"];
const SEARCHES: dialog::Kinds<'static> = &[("Saved searches", "*.ffrscan")];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Screen {
    /// The disks.
    Start,
    /// One disk: which part of it, and how.
    Plan,
    /// What was found.
    Found,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Section {
    General,
    About,
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Home,
    Settings,
    Disk(usize),
    OpenImage,
    OpenSearch,
    SaveSearch,
    /// The whole disk, or a partition.
    Part(Option<u32>),
    Quick(bool),
    Lock,
    Start,
    CopyDisk,
    Pause,
    Stop,
    StopJob,
    Kind(Option<Category>),
    Sound,
    Field,
    Column(Column),
    TickAll,
    Tick(usize),
    Row(usize),
    Scroll,
    Recover,
    /// Behind a question, so that nothing under it can be pressed.
    Card,
    CloseCard,
    Resume(bool),
    WithoutLock,
    Folder(PathBuf),
    Section(Section),
    CloseSettings,
    Theme(Choice),
    Layout(Layout),
    DeleteNotes,
    Author,
    Project,
    Launcher,
}

enum Message {
    Folders(folders::Message),
    Disks(Vec<DeviceInfo>),
    ImageOpened(std::result::Result<DeviceInfo, String>),
    SearchOpened(std::result::Result<Box<Session>, String>),
    Saved(std::result::Result<(), String>),
    /// An earlier search of the same place, if there is one.
    Stopped(Option<Box<Session>>),
    Search(u64, ScanEvent),
    /// More files are in the session.
    Found(u64),
    Listed(Option<List>),
    Looked(HitId, Look),
    /// A folder to bring the files to, and what speaks against it.
    To(PathBuf, Option<String>),
    CopyTo(PathBuf),
    Recover(RecoverEvent),
    Image(ImageEvent),
    Elevated(bool),
    Notes(usize, u64),
    Tick(bool, Vec<HitId>),
    Update(update::State),
}

/// A question or an answer in the middle of the window.
struct Card {
    title: String,
    words: String,
    buttons: Vec<(String, bool, Hit)>,
}

type Context<'a> = &'a Cx<Message>;

struct Recovery {
    /// Where the files of this search go, or without one: which file to open.
    folders: Folders<Option<Shared>>,
    screen: Screen,
    section: Option<Section>,
    /// None until they were read.
    disks: Option<Vec<DeviceInfo>>,
    elevated: bool,
    disk: Option<DeviceInfo>,
    part: Option<u32>,
    quick: bool,
    lock: bool,
    /// What the app was started with, until the disks are known.
    begin: Option<Begin>,
    /// Waiting for an answer before a search can start.
    starting: bool,
    resume: Option<Box<Session>>,

    /// Counts searches: news about older ones is not wanted.
    number: u64,
    search: Option<Search>,
    session: Option<Shared>,
    summary: Option<Summary>,
    view: View,
    list: List,
    /// Counts lists, for those that are being made.
    lists: Arc<AtomicU64>,
    listing: bool,
    /// The list is older than what was found.
    stale: bool,
    field: Field,
    typing: bool,
    ticks: Ticks,
    /// The file that is looked at, and what it looks like.
    focus: Option<HitId>,
    look: Option<(HitId, Look, Option<Image>)>,
    looker: Looker,
    /// The first row on the screen, and how many fit.
    scroll: usize,
    wheel: Wheel,
    rows: usize,
    /// Where the list is, and its scroll bar while it is held.
    list_area: Rect,
    held: Option<f32>,

    job: Option<Job>,
    layout: Layout,
    notes: (usize, u64),
    card: Option<Card>,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    mouse: (f32, f32),
    icon: Option<Image>,
    /// A message at the bottom, and if it is about an update.
    notice: Option<(String, bool)>,
    notice_area: Rect,
}

impl Recovery {
    fn new(cx: Context, canvas: &Canvas, begin: Begin) -> Self {
        window::at_the_end(work::end);
        let looks = cx.poster.clone();
        let app = Recovery {
            folders: Folders::default(),
            screen: Screen::Start,
            section: None,
            disks: None,
            elevated: work::elevated(),
            disk: None,
            part: None,
            quick: begin.quick,
            lock: !begin.unlocked,
            begin: None,
            starting: false,
            resume: None,
            number: 0,
            search: None,
            session: None,
            summary: None,
            view: View::default(),
            list: List::default(),
            lists: Default::default(),
            listing: false,
            stale: false,
            field: Field::new(""),
            typing: false,
            ticks: Ticks::default(),
            focus: None,
            look: None,
            looker: Looker::new(move |id, look| {
                looks.post(Message::Looked(id, look));
            }),
            scroll: 0,
            wheel: Wheel::default(),
            rows: 0,
            list_area: Rect::default(),
            held: None,
            job: None,
            layout: work::layout(),
            notes: (0, 0),
            card: None,
            spots: Vec::new(),
            hot: None,
            mouse: (0.0, 0.0),
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-file-recovery.ico")),
            notice: None,
            notice_area: canvas.notice_box(),
        };
        cx.accept_files();
        if let Some(image) = begin.image.clone() {
            Self::open(&cx.poster, image);
        }
        cx.poster.run(|| Message::Disks(work::disks()));
        cx.poster.run(|| Message::Update(update::soon()));
        Recovery { begin: Some(begin), ..app }
    }

    /// An image of a disk, or a saved search.
    fn open(poster: &Poster<Message>, path: PathBuf) {
        poster.run(move || {
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ffrscan")) {
                Message::SearchOpened(scan::load_session(&path).map(Box::new).map_err(|e| e.to_string()))
            } else {
                Message::ImageOpened(device::image_device(&path).map_err(|e| e.to_string()))
            }
        });
    }

    fn notify(&mut self, cx: Context, words: impl Into<String>) {
        self.notice = Some((words.into(), false));
        cx.timer(NOTICE, 6000);
        cx.redraw();
    }

    fn say(&mut self, title: impl Into<String>, words: impl Into<String>, buttons: Vec<(&str, bool, Hit)>) {
        let buttons = buttons.into_iter().map(|(name, main, hit)| (name.to_string(), main, hit)).collect();
        self.card = Some(Card { title: title.into(), words: words.into(), buttons });
        self.hot = None;
    }

    fn searching(&self) -> bool {
        self.search.as_ref().is_some_and(|s| s.running)
    }

    /// Something that must not be left behind is going on.
    fn occupied(&mut self, cx: Context) -> bool {
        let words = match (self.searching(), &self.job) {
            (true, _) => "Stop the search first",
            (_, Some(_)) => "Wait until this is done, or stop it first",
            _ => return false,
        };
        self.notify(cx, words);
        true
    }

    fn go(&mut self, cx: Context, screen: Screen) {
        (self.screen, self.hot, self.typing) = (screen, None, false);
        let name = self.disk.as_ref().filter(|_| screen != Screen::Start).map(|d| format!("{} – ", d.model));
        cx.title(&format!("{}Fast File Recovery", name.unwrap_or_default()));
        cx.redraw();
    }

    fn choose(&mut self, cx: Context, disk: DeviceInfo) {
        (self.disk, self.part) = (Some(disk), None);
        self.go(cx, Screen::Plan);
    }

    // ---- searching ----

    fn source(&self) -> Option<SourceSpec> {
        let device = self.disk.clone()?;
        let part = self.part.and_then(|p| device.partitions.iter().find(|x| x.index == p));
        let range = part.map(|p| p.offset..p.offset + p.len);
        Some(SourceSpec { device, range })
    }

    fn mode(&self) -> ScanMode {
        if self.quick { ScanMode::Quick } else { ScanMode::Full }
    }

    /// Does Windows have to be asked before this disk can be read?
    fn closed(&self) -> bool {
        self.disk.as_ref().is_some_and(|d| !work::is_image(d) && !d.readable && !self.elevated)
    }

    fn begin_again(&self) -> Begin {
        let disk = self.disk.as_ref().map(|d| d.id.0.clone());
        Begin { disk, part: self.part, quick: self.quick, unlocked: !self.lock, now: true, image: None }
    }

    /// The start button: an administrator first, then an earlier search, then the search.
    fn start(&mut self, cx: Context) {
        let Some(source) = self.source() else { return };
        if self.occupied(cx) || std::mem::replace(&mut self.starting, true) {
            return;
        }
        if self.closed() {
            let (begin, poster) = (self.begin_again(), cx.poster.clone());
            return cx.later(move |hwnd| {
                poster.post(Message::Elevated(begin.as_administrator(hwnd)));
            });
        }
        let quick = self.quick;
        cx.poster.run(move || {
            work::delete_notes(work::KEPT); // this search makes some of its own
            Message::Stopped(if quick { None } else { work::stopped(&source) })
        });
    }

    fn search_now(&mut self, cx: Context, lock: bool, resume: Option<Box<Session>>) {
        let Some(source) = self.source() else { return };
        self.forget(cx);
        let (search, session) = work::search(&cx.poster, self.number, source, self.mode(), lock, resume);
        (self.search, self.session) = (Some(search), Some(session));
        self.go(cx, Screen::Found);
    }

    /// Makes room for another search.
    fn forget(&mut self, cx: Context) {
        self.number += 1;
        self.lists.fetch_add(1, Relaxed);
        cx.stop_timer(LIST);
        (self.search, self.session, self.summary, self.card) = (None, None, None, None);
        (self.view, self.list, self.listing, self.stale) = (View::default(), List::default(), false, false);
        (self.field, self.ticks, self.focus, self.look, self.scroll) =
            (Field::new(""), Ticks::default(), None, None, 0);
    }

    /// Makes the list anew: at once if `view` changed, a little later if only more was found.
    fn make_list(&mut self, cx: Context, changed: bool) {
        self.stale = true;
        if changed {
            self.listing = false;
            self.scroll = 0;
        }
        if self.listing {
            return; // once this one is done
        }
        let Some(session) = self.session.clone() else { return };
        (self.stale, self.listing) = (false, true);
        let number = self.lists.fetch_add(1, Relaxed) + 1;
        let (view, newest) = (self.view.clone(), self.lists.clone());
        cx.poster.run(move || Message::Listed(results::list(&session, &view, number, &newest)));
    }

    fn on_search(&mut self, cx: Context, event: ScanEvent) {
        let Some(search) = &mut self.search else { return };
        match event {
            ScanEvent::Phase(phase) => search.phase = phase,
            ScanEvent::Progress { bytes_done, bytes_total, bytes_per_sec, eta } => {
                (search.done, search.all, search.speed, search.left) = (bytes_done, bytes_total, bytes_per_sec, eta);
            }
            ScanEvent::Warning(words) => self.notify(cx, words),
            ScanEvent::Done(summary) => {
                search.running = false;
                if let Some(session) = &self.session {
                    session.write().unwrap().finished = !summary.cancelled;
                }
                if !summary.cancelled && summary.hits == 0 {
                    let more = "Nothing that was deleted could be found here.";
                    let deeper = "Try the thorough search: it looks at the whole disk, not only at its lists.";
                    let words = if self.quick { format!("{more} {deeper}") } else { more.into() };
                    self.say("No files found", words, vec![("Close", true, Hit::CloseCard)]);
                }
                self.summary = Some(summary);
                self.make_list(cx, false);
            }
            ScanEvent::Failed(error) => {
                search.running = false;
                self.go(cx, Screen::Plan);
                match error {
                    ScanError::LockFailed(places) => self.say(
                        format!("{} is in use", places.join(", ")),
                        "Close the programs and windows that use it, then try again. You can also search without \
                         locking it, but then Windows can write over the files you want back.",
                        vec![
                            ("Try again", true, Hit::Start),
                            ("Search anyway", false, Hit::WithoutLock),
                            ("Cancel", false, Hit::CloseCard),
                        ],
                    ),
                    error => self.say("The search stopped", error.to_string(), vec![("Close", true, Hit::CloseCard)]),
                }
            }
            _ => {}
        }
        self.taskbar(cx);
    }

    // ---- bringing back ----

    fn ask_where(&mut self, cx: Context) {
        let Some(session) = self.session.clone().filter(|_| self.ticks.count > 0) else { return };
        if self.occupied(cx) {
            return;
        }
        (self.card, self.hot, self.typing) = (None, None, false);
        let ask = Ask {
            title: "Bring the files back to which folder, on another disk?",
            button: "Bring back to",
            start: None,
            // it could be made on the disk that is searched
            create: false,
            before: Vec::new(),
            files: None,
        };
        self.folders.ask(cx, Message::Folders, ask, Some(session));
    }

    fn chosen(&mut self, cx: Context, path: PathBuf, session: Option<Shared>) {
        match session {
            Some(session) => self.chose_where(cx, session, path),
            None => Self::open(&cx.poster, path),
        }
    }

    fn chose_where(&mut self, cx: Context, session: Shared, to: PathBuf) {
        let needed = self.ticks.bytes;
        cx.poster.run(move || {
            let source = session.read().unwrap().source.device.clone();
            let objection = work::objection(&source, &to, needed);
            Message::To(to, objection)
        });
    }

    fn on_recover(&mut self, cx: Context, event: RecoverEvent) {
        match event {
            RecoverEvent::Progress { bytes_done, bytes_total, bytes_per_sec, current, .. } => {
                if let Some(job) = &mut self.job {
                    (job.done, job.all, job.speed, job.now) = (bytes_done, bytes_total, bytes_per_sec, current);
                }
            }
            RecoverEvent::Done(done) => {
                self.job = None;
                let title = match () {
                    _ if done.cancelled => "Stopped",
                    _ if done.recovered + done.partial == 0 => "Nothing could be read",
                    _ => "Your files are back",
                };
                let mut words = format!("{}, {}.", text::plural(done.recovered, "file"), text::size(done.bytes));
                if done.partial > 0 {
                    words += &format!(" {} more with gaps, marked “partial”.", text::count(done.partial));
                }
                if done.failed > 0 {
                    words += &format!(" {} could not be read.", text::count(done.failed));
                }
                words += " A list of all of them is in the folder.";
                let folder = Hit::Folder(done.folder);
                self.say(title, words, vec![("Open the folder", true, folder), ("Close", false, Hit::CloseCard)]);
            }
            RecoverEvent::Failed(why) => {
                self.job = None;
                self.say("That did not work", why, vec![("Close", true, Hit::CloseCard)]);
            }
        }
        self.taskbar(cx);
    }

    fn on_image(&mut self, cx: Context, event: ImageEvent) {
        match event {
            ImageEvent::Progress { bytes_done, bytes_total, bytes_per_sec, .. } => {
                if let Some(job) = &mut self.job {
                    (job.done, job.all, job.speed) = (bytes_done, bytes_total, bytes_per_sec);
                }
            }
            ImageEvent::Done { path, cancelled: false, bad_ranges, .. } => {
                self.job = None;
                let words = match bad_ranges {
                    0 => "Every part of the disk could be read. Search in the copy from now on.".to_string(),
                    n => format!("{} could not be read and are empty in it.", text::plural(n as u64, "place")),
                };
                self.say("The disk is copied", words, vec![("Close", true, Hit::CloseCard)]);
                Self::open(&cx.poster, path);
            }
            ImageEvent::Done { .. } => {
                self.job = None;
                self.notify(cx, "Stopped. The copy is not complete.");
            }
            ImageEvent::Failed(why) => {
                self.job = None;
                self.say("The disk was not copied", why, vec![("Close", true, Hit::CloseCard)]);
            }
        }
        self.taskbar(cx);
    }

    /// How far it is, on the button in the taskbar.
    fn taskbar(&self, cx: Context) {
        let part = |done: u64, all: u64| (done as f32 / all.max(1) as f32).min(1.0);
        let bar = match (&self.job, &self.search) {
            (Some(job), _) => Taskbar::Part(part(job.done, job.all)),
            (_, Some(s)) if s.running && s.handle.is_paused() => Taskbar::Paused(part(s.done, s.all)),
            (_, Some(s)) if s.running => Taskbar::Part(part(s.done, s.all)),
            _ => Taskbar::Nothing,
        };
        Busy::show(self.job.is_some());
        cx.later(move |hwnd| shell::on_taskbar(hwnd, bar));
    }

    // ---- the list ----

    fn focus_on(&mut self, cx: Context, row: usize) {
        let Some(id) = self.list.rows.get(row).copied() else { return };
        if self.focus != Some(id)
            && let Some(session) = &self.session
        {
            (self.focus, self.look) = (Some(id), None);
            self.looker.ask(session, id);
        }
        self.scroll = self.scroll.clamp((row + 1).saturating_sub(self.rows), row);
        cx.redraw();
    }

    fn focused_row(&self) -> Option<usize> {
        let id = self.focus?;
        self.list.rows.iter().position(|r| *r == id)
    }

    fn tick(&mut self, ids: &[HitId], on: bool) {
        let Some(session) = &self.session else { return };
        let session = session.read().unwrap();
        ids.iter().for_each(|id| self.ticks.set(&session, *id, on));
    }

    fn all_ticked(&self) -> bool {
        !self.list.rows.is_empty() && self.list.rows.iter().all(|r| self.ticks.has(*r))
    }

    /// Ticks a row. With Shift everything from the one before.
    fn tick_row(&mut self, cx: Context, row: usize, shift: bool) {
        let Some(id) = self.list.rows.get(row).copied() else { return };
        let on = !self.ticks.has(id);
        let from = self.focused_row().filter(|_| shift).unwrap_or(row);
        let ids = self.list.rows[from.min(row)..=from.max(row)].to_vec();
        self.tick(&ids, on);
        self.focus_on(cx, row);
    }

    fn menu(&mut self, cx: Context) {
        let Some(Hit::Row(row) | Hit::Tick(row)) = self.hot else { return };
        self.focus_on(cx, row);
        let (Some(id), Some(session)) = (self.focus, &self.session) else { return };
        let session = session.read().unwrap();
        let Some(hit) = session.hits.get(id as usize) else { return };
        let folder = session.extra(hit).and_then(|e| e.path.clone()).filter(|p| !p.is_empty());
        let in_folder = |f: &str| -> Vec<HitId> {
            let same = |id: &&HitId| {
                let other = session.hits.get(**id as usize).and_then(|h| session.extra(h));
                other.and_then(|e| e.path.as_deref()) == Some(f)
            };
            self.list.rows.iter().filter(same).copied().collect()
        };
        let extension = session.display_ext(hit);
        let same = |id: &&HitId| session.hits.get(**id as usize).is_some_and(|h| session.display_ext(h) == extension);
        let on = self.ticks.has(id);
        let mut items = vec![
            Item::new(if on { "Don’t bring back" } else { "Bring back" }, (!on, vec![id])).symbol("\u{E73A}"),
            Item::line(),
        ];
        let kind: Vec<HitId> = self.list.rows.iter().filter(same).copied().collect();
        let count = text::count(kind.len() as u64);
        items.push(Item::new(format!("Tick all .{extension} files\t{count}"), (true, kind)).symbol("\u{E8B3}"));
        if let Some(folder) = &folder {
            let ids = in_folder(folder);
            let count = text::count(ids.len() as u64);
            items.push(Item::new(format!("Tick everything from this folder\t{count}"), (true, ids)).symbol("\u{E838}"));
        }
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some((on, ids)) = window::menu(hwnd, items) {
                poster.post(Message::Tick(on, ids));
            }
        });
    }

    fn look_up(&mut self, cx: Context) {
        self.view.words = self.field.text();
        self.make_list(cx, true);
    }

    fn save_search(&mut self, cx: Context) {
        let Some(session) = self.session.clone() else { return };
        if self.occupied(cx) {
            return;
        }
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            let Some(to) = dialog::save(hwnd, "Keep this search", "Search.ffrscan", SEARCHES) else { return };
            poster.run(move || {
                let session = session.read().unwrap();
                // the disk that was searched is not for writing on
                if !scan::may_keep(&session.source.device, to.parent().unwrap_or(Path::new(""))) {
                    return Message::Saved(
                        Err("Choose a folder on another disk than the one that was searched".into()),
                    );
                }
                Message::Saved(scan::save_session(&to, &session).map_err(|e| e.to_string()))
            });
        });
    }

    // ---- what the user does ----

    fn press(&mut self, cx: Context, hit: Hit, shift: bool) {
        self.typing = hit == Hit::Field;
        match hit {
            Hit::Home => {
                if !self.occupied(cx) {
                    self.forget(cx);
                    self.disk = None;
                    self.go(cx, Screen::Start);
                    cx.poster.run(|| Message::Disks(work::disks()));
                }
            }
            Hit::Settings => self.show_section(cx, Some(Section::General)),
            Hit::Section(section) => self.show_section(cx, Some(section)),
            Hit::CloseSettings => self.show_section(cx, None),
            Hit::Disk(at) => {
                if let Some(disk) = self.disks.as_ref().and_then(|d| d.get(at)).cloned() {
                    self.choose(cx, disk);
                }
            }
            Hit::OpenImage | Hit::OpenSearch => {
                let (title, what, kinds, start) = match hit {
                    Hit::OpenImage => ("Open a disk image", "disk images", IMAGE, None),
                    _ => ("Open a saved search", "saved searches", SEARCH, work::notes().filter(|n| n.exists())),
                };
                let files = Some(Files { what, kinds, previews: false });
                let ask = Ask { title, button: "Open", start, create: false, before: Vec::new(), files };
                self.hot = None;
                self.folders.ask(cx, Message::Folders, ask, None);
            }
            Hit::SaveSearch => self.save_search(cx),
            Hit::Part(part) => self.part = part,
            Hit::Quick(quick) => self.quick = quick,
            Hit::Lock => self.lock = !self.lock,
            Hit::Start => {
                self.card = None;
                self.start(cx);
            }
            Hit::WithoutLock => {
                self.card = None;
                self.search_now(cx, false, None);
            }
            Hit::Resume(go_on) => {
                self.card = None;
                let resume = self.resume.take().filter(|_| go_on);
                self.search_now(cx, self.lock, resume);
            }
            Hit::CopyDisk => self.copy_disk(cx),
            Hit::Pause => {
                if let Some(search) = &self.search {
                    if search.handle.is_paused() { search.handle.resume() } else { search.handle.pause() }
                }
                self.taskbar(cx);
            }
            Hit::Stop => {
                if let Some(search) = &self.search {
                    search.handle.cancel();
                }
            }
            Hit::StopJob => {
                if let Some(job) = &self.job {
                    job.handle.cancel();
                }
            }
            Hit::Kind(kind) => {
                self.view.kind = kind;
                self.make_list(cx, true);
            }
            Hit::Sound => {
                self.view.sound = !self.view.sound;
                self.make_list(cx, true);
            }
            Hit::Column(column) => {
                let largest = column == Column::Size;
                (self.view.sort, self.view.down) = match self.view.sort {
                    Some(now) if now != column => (Some(column), largest),
                    None => (Some(column), largest),
                    // once more turns it around, and then back to how they lie on the disk
                    _ if self.view.down == largest => (Some(column), !largest),
                    _ => (None, false),
                };
                self.make_list(cx, true);
            }
            Hit::TickAll => {
                let on = !self.all_ticked();
                let ids = std::mem::take(&mut self.list.rows);
                self.tick(&ids, on);
                self.list.rows = ids;
            }
            Hit::Tick(row) => self.tick_row(cx, row, shift),
            Hit::Row(row) => self.focus_on(cx, row),
            Hit::Recover => self.ask_where(cx),
            Hit::Folder(folder) => {
                self.card = None;
                work::open_folder(&folder);
            }
            Hit::CloseCard => (self.card, self.resume) = (None, None),
            Hit::Field | Hit::Scroll | Hit::Card => {}
            Hit::Theme(choice) => cx.later(move |_| choice.save()),
            Hit::Layout(layout) => {
                self.layout = layout;
                work::save_layout(layout);
            }
            Hit::DeleteNotes => cx.poster.run(|| {
                work::delete_notes(0);
                let (count, bytes) = work::notes_size();
                Message::Notes(count, bytes)
            }),
            Hit::Author => work::open(update::AUTHOR),
            Hit::Project => work::open(update::PROJECT),
            Hit::Launcher => work::open_launcher(),
        }
        cx.redraw();
    }

    fn copy_disk(&mut self, cx: Context) {
        let Some(disk) = self.disk.clone() else { return };
        if self.occupied(cx) {
            return;
        }
        if self.closed() {
            let (begin, poster) = (Begin { now: false, ..self.begin_again() }, cx.poster.clone());
            return cx.later(move |hwnd| {
                poster.post(Message::Elevated(begin.as_administrator(hwnd)));
            });
        }
        let name: String = disk.model.chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { ' ' }).collect();
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            let title = "Copy the disk into a file, on another disk";
            if let Some(to) = dialog::save(hwnd, title, &format!("{}.img", name.trim()), IMAGES) {
                poster.post(Message::CopyTo(to));
            }
        });
    }

    fn show_section(&mut self, cx: Context, section: Option<Section>) {
        if self.section.is_none() && section.is_some() {
            cx.poster.run(|| {
                let (count, bytes) = work::notes_size();
                Message::Notes(count, bytes)
            });
        }
        (self.section, self.hot, self.typing) = (section, None, false);
        cx.redraw();
    }

    fn key(&mut self, cx: Context, key: Key) {
        if self.typing && self.section.is_none() && self.card.is_none() {
            match key.code {
                VK_ESCAPE if !self.field.is_empty() => {
                    if self.field.let_go() {
                        cx.release();
                    }
                    self.field = Field::new("");
                    self.look_up(cx);
                }
                VK_ESCAPE | VK_RETURN | VK_DOWN | VK_TAB => self.typing = false,
                _ => match self.field.key(&key) {
                    Edited::Text => self.look_up(cx),
                    Edited::Caret => {}
                    Edited::No => return,
                },
            }
            return cx.redraw();
        }
        let list = self.screen == Screen::Found && self.section.is_none() && self.card.is_none();
        let row = self.focused_row();
        match key.code {
            VK_ESCAPE if self.section.is_some() => self.show_section(cx, None),
            VK_ESCAPE if self.card.is_some() => self.press(cx, Hit::CloseCard, false),
            VK_TAB => self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift),
            VK_RETURN | VK_SPACE if self.hot.is_some() && !(list && row.is_some()) => {
                if let Some(hit) = self.hot.clone() {
                    self.press(cx, hit, false);
                }
            }
            VK_RETURN if self.card.is_some() => {
                let main = self.card.as_ref().and_then(|c| c.buttons.iter().find(|b| b.1)).map(|b| b.2.clone());
                if let Some(hit) = main {
                    self.press(cx, hit, false);
                }
            }
            VK_OEM_COMMA if key.ctrl => self.press(cx, Hit::Settings, false),
            VK_F5 if self.screen == Screen::Start => cx.poster.run(|| Message::Disks(work::disks())),
            VK_BACK | VK_ESCAPE if self.section.is_none() && self.card.is_none() => match self.screen {
                Screen::Start => {}
                Screen::Plan => self.press(cx, Hit::Home, false),
                Screen::Found if self.searching() => {}
                Screen::Found => self.press(cx, Hit::Home, false),
            },
            VK_F if key.ctrl && list => (self.typing, self.hot) = (true, None),
            VK_A if key.ctrl && list => self.press(cx, Hit::TickAll, false),
            VK_SPACE if list => {
                if let Some(row) = row {
                    self.tick_row(cx, row, false);
                }
            }
            VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_HOME | VK_END if list => {
                let (last, page) = (self.list.rows.len().saturating_sub(1), self.rows.saturating_sub(1).max(1));
                let to = match (key.code, row) {
                    (VK_HOME, _) | (_, None) => 0,
                    (VK_END, _) => last,
                    (VK_UP, Some(r)) => r.saturating_sub(1),
                    (VK_DOWN, Some(r)) => r + 1,
                    (VK_PRIOR, Some(r)) => r.saturating_sub(page),
                    (_, Some(r)) => r + page,
                };
                self.focus_on(cx, to.min(last));
            }
            _ => return,
        }
        cx.redraw();
    }

    fn point(&mut self, cx: Context) {
        let hot = page::hit(&self.spots, self.mouse.0, self.mouse.1);
        if self.hot != hot {
            self.hot = hot;
            cx.redraw();
        }
    }

    /// Moves the list to where the scroll bar is held.
    fn drag(&mut self, cx: Context) {
        let (Some(held), Some(thumb)) = (self.held, self.thumb()) else { return };
        let room = self.list_area.bottom - self.list_area.top - (thumb.bottom - thumb.top);
        let part = ((self.mouse.1 - held - self.list_area.top) / room.max(1.0)).clamp(0.0, 1.0);
        self.scroll = (part as f64 * self.list.rows.len().saturating_sub(self.rows) as f64).round() as usize;
        cx.redraw();
    }

    // ---- news ----

    fn begin(&mut self, cx: Context) {
        let Some(begin) = self.begin.take() else { return };
        let disks = self.disks.iter().flatten();
        let wanted = begin.disk.as_ref().and_then(|id| disks.into_iter().find(|d| d.id.0 == *id).cloned());
        if let Some(disk) = wanted {
            self.choose(cx, disk);
            self.part = begin.part;
            if begin.now {
                self.start(cx);
            }
        }
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Disks(disks) => {
                self.disks = Some(disks);
                // an image that was asked for comes by itself
                if self.begin.as_ref().is_some_and(|b| b.image.is_none()) {
                    self.begin(cx);
                }
            }
            Message::ImageOpened(Ok(image)) => {
                if self.searching() || self.job.is_some() {
                    return;
                }
                let begin = self.begin.take();
                self.forget_unless_asking(cx);
                self.choose(cx, image);
                if let Some(begin) = begin {
                    self.part = begin.part;
                    if begin.now {
                        self.start(cx);
                    }
                }
            }
            Message::SearchOpened(Ok(session)) => {
                self.begin = None;
                if !self.occupied(cx) {
                    self.forget(cx);
                    self.disk = Some(session.source.device.clone());
                    self.session = Some(Arc::new((*session).into()));
                    self.go(cx, Screen::Found);
                    self.make_list(cx, true);
                }
            }
            Message::ImageOpened(Err(why)) | Message::SearchOpened(Err(why)) | Message::Saved(Err(why)) => {
                self.begin = None;
                self.notify(cx, why);
            }
            Message::Saved(Ok(())) => self.notify(cx, "The search is saved"),
            Message::Elevated(true) => cx.close(),
            Message::Elevated(false) => {
                self.starting = false;
                self.notify(cx, "Only an administrator can read a whole disk");
            }
            Message::Stopped(None) => {
                self.starting = false;
                self.search_now(cx, self.lock, None);
            }
            Message::Stopped(Some(earlier)) => {
                self.starting = false;
                let words = format!(
                    "This disk was searched before and stopped after {}, with {} found.",
                    text::size(earlier.bytes_scanned()),
                    text::plural(earlier.hits.len() as u64, "file")
                );
                self.resume = Some(earlier);
                let buttons = vec![
                    ("Go on", true, Hit::Resume(true)),
                    ("Start over", false, Hit::Resume(false)),
                    ("Cancel", false, Hit::CloseCard),
                ];
                self.say("Go on with the last search?", words, buttons);
            }
            Message::Search(number, event) if number == self.number => self.on_search(cx, event),
            Message::Found(number) if number == self.number => {
                self.stale = true;
                cx.timer(LIST, 400);
                return;
            }
            Message::Search(..) | Message::Found(_) => return,
            // of a search that was closed, or in another order by now
            Message::Listed(Some(list)) if list.number != self.lists.load(Relaxed) => return,
            Message::Listed(Some(list)) => {
                self.listing = false;
                self.list = list;
                if self.stale {
                    cx.timer(LIST, 400);
                }
            }
            Message::Listed(None) => return,
            Message::Looked(id, look) => {
                if self.focus == Some(id) {
                    self.look = Some((id, look, None));
                }
            }
            Message::Folders(message) => {
                if let Step::Chosen(path, session) = self.folders.receive(message, cx, Message::Folders) {
                    self.chosen(cx, path, session);
                }
                return;
            }
            Message::To(_, Some(objection)) => self.say(
                "Not there",
                objection,
                vec![("Choose another folder", true, Hit::Recover), ("Cancel", false, Hit::CloseCard)],
            ),
            Message::To(to, None) => {
                if let Some(session) = &self.session
                    && self.job.is_none()
                {
                    let session = session.read().unwrap();
                    self.job = Some(work::bring_back(&cx.poster, &session, self.ticks.all(), to, self.layout));
                }
                self.taskbar(cx);
            }
            Message::CopyTo(to) => {
                if let Some(source) = self.source().filter(|_| self.job.is_none()) {
                    self.job = Some(work::copy_disk(&cx.poster, source, to));
                    self.taskbar(cx);
                }
            }
            Message::Recover(event) => self.on_recover(cx, event),
            Message::Image(event) => self.on_image(cx, event),
            Message::Notes(count, bytes) => self.notes = (count, bytes),
            Message::Tick(on, ids) => self.tick(&ids, on),
            Message::Update(update::State::Available(version)) => {
                self.notify(cx, format!("Version {version} is available"));
                self.notice.as_mut().unwrap().1 = true;
            }
            Message::Update(_) => return,
        }
        cx.redraw();
    }

    /// Opening the copy of a disk that was just made must not take the words about it away.
    fn forget_unless_asking(&mut self, cx: Context) {
        let card = self.card.take();
        self.forget(cx);
        self.card = card;
    }
}

impl App for Recovery {
    type Message = Message;

    fn draw(&mut self, c: &Canvas) -> Result<()> {
        self.paint(c)?;
        self.folders.draw(c)
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        let event = match self.folders.event(event, cx, Message::Folders) {
            Step::App(event) => event,
            Step::Taken => return,
            Step::Chosen(to, session) => return self.chosen(cx, to, session),
        };
        match event {
            Event::Key(key) => self.key(cx, key),
            Event::Char(letter) => {
                let list = self.screen == Screen::Found && self.section.is_none() && self.card.is_none();
                // typing without clicking the field first looks for it, too
                if list && !self.typing && letter > ' ' {
                    (self.typing, self.field) = (true, Field::new(""));
                }
                if self.typing && self.field.typed(letter) {
                    self.look_up(cx);
                    cx.redraw();
                }
            }
            Event::Move(x, y) => {
                self.mouse = (x, y);
                if self.held.is_some() {
                    return self.drag(cx);
                }
                if self.field.drag(x) {
                    return cx.redraw();
                }
                self.point(cx);
            }
            Event::Leave => {
                self.hot = None;
                cx.redraw();
            }
            Event::Down { button, x, y, double } => {
                self.mouse = (x, y);
                self.point(cx);
                match button {
                    Button::Back if self.section.is_some() => self.show_section(cx, None),
                    Button::Back if self.card.is_none() && !self.searching() && self.screen != Screen::Start => {
                        self.press(cx, Hit::Home, false)
                    }
                    Button::Left => {
                        if self.notice.as_ref().is_some_and(|n| n.1) && inside(&self.notice_area, x, y) {
                            self.notice = None;
                            return work::open_launcher();
                        }
                        self.typing = false;
                        match self.hot.clone() {
                            Some(Hit::Scroll) => {
                                let thumb = self.thumb().unwrap_or_default();
                                // beside the thumb: it jumps there
                                let on = y >= thumb.top && y < thumb.bottom;
                                self.held = Some(if on { y - thumb.top } else { (thumb.bottom - thumb.top) / 2.0 });
                                cx.capture();
                                self.drag(cx);
                            }
                            Some(Hit::Field) => {
                                self.typing = true;
                                self.field.press(x, double, shift());
                                cx.capture();
                                cx.redraw();
                            }
                            Some(Hit::Row(row)) if double => self.tick_row(cx, row, false),
                            Some(hit) => self.press(cx, hit, shift()),
                            None => cx.redraw(),
                        }
                    }
                    _ => {}
                }
            }
            Event::Up { button: Button::Right, .. } if self.section.is_none() => self.menu(cx),
            Event::Up { button: Button::Left, .. } if self.held.take().is_some() | self.field.let_go() => cx.release(),
            Event::Lost => {
                self.held = None;
                self.field.let_go();
            }
            Event::Wheel { by, .. }
                if self.screen == Screen::Found && self.section.is_none() && self.card.is_none() =>
            {
                self.scroll = self.wheel.scroll(by, self.scroll, self.list.rows.len(), self.rows);
                cx.redraw();
            }
            // a disk may have been plugged in meanwhile
            Event::Active(true) if self.screen == Screen::Start && self.disks.is_some() => {
                cx.poster.run(|| Message::Disks(work::disks()));
            }
            Event::Dropped(files) => {
                if let Some(file) = files.into_iter().next()
                    && !self.occupied(cx)
                {
                    Self::open(&cx.poster, file);
                }
            }
            Event::Timer(NOTICE) => {
                cx.stop_timer(NOTICE);
                self.notice = None;
                cx.redraw();
            }
            Event::Timer(LIST) => {
                cx.stop_timer(LIST);
                if self.stale {
                    self.make_list(cx, false);
                }
            }
            Event::Message(message) => self.receive(cx, message),
            _ => {}
        }
    }

    fn draggable(&self, x: f32, y: f32) -> bool {
        page::hit(&self.spots, x, y).is_none()
    }
}

fn shift() -> bool {
    unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 }
}

fn main() {
    let begin = Begin::read(std::env::args().skip(1));
    let options =
        Options { name: "Fast File Recovery", key: KEY, size: (1180, 760), smallest: (820, 520), video: false };
    window::run(options, |cx, canvas| Recovery::new(cx, canvas, begin))
}
