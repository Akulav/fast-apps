//! Fast Video Viewer: open a video and it plays. `player.rs` is Windows' media engine, `subtitles.rs` reads subtitles.
//! See docs/ARCHITECTURE.md.
#![windows_subsystem = "windows"]

mod decoders;
mod player;
mod subtitles;

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fast_common::canvas::{Align, CONTROL, Canvas, Image, Rect, inside, rect};
use fast_common::folders::{self, Ask, Files, Folders, Step};
use fast_common::page::{self, Page, Spot, TabItem};
use fast_common::theme::Choice;
use fast_common::window::{self, App, BUTTONS, Button, Buttons, Cx, Event, Item, Key, NAME, Options, TITLE};
use fast_common::{apps, registry, settings, shell, update};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_CENTER;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::System::Power::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;
use windows_numerics::Matrix3x2;

use player::{News, Player, Sound};
use subtitles::Line;

const KEY: &str = "Software\\Akulav\\Fast Video Viewer";
/// What Windows can open. Kept in step with installer/fast-apps.iss by a test.
const EXTENSIONS: &[&str] =
    &["mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "asf", "mpg", "mpeg", "ts", "m2ts", "mts", "vob", "3gp", "3g2"];
const HIDE: usize = 1;
const NOTICE: usize = 2;
const SPEEDS: [f64; 8] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 3.0];
/// How long the controls stay after the mouse was moved.
const STAY: Duration = Duration::from_millis(2500);

const KEYS: &[(&str, &str)] = &[
    ("Space", "Play, pause"),
    ("←  →", "Five seconds, with Ctrl a minute"),
    (",  .", "One picture back or on"),
    ("↑  ↓", "Louder, quieter"),
    ("M", "Sound off and on"),
    ("[  ]", "Slower, faster"),
    ("0 … 9", "To this tenth of the video"),
    ("F, double click", "Full screen"),
    ("Page ↑  ↓", "The video before or after it"),
    ("S", "Subtitles"),
    ("A", "Next sound track"),
    ("L", "Again and again"),
    ("T", "Stay above other windows"),
    ("Ctrl O", "Open"),
    ("F1", "These keys"),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Section {
    General,
    Keys,
    About,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Open,
    Play,
    Before,
    After,
    Time,
    Speed,
    Subtitles,
    Sound,
    Mute,
    Volume,
    Full,
    Settings,
    Section(Section),
    Close,
    Theme(Choice),
    Loop,
    OnTop,
    GoOn,
    Default,
    Author,
    Project,
    Launcher,
}

enum Message {
    Folders(folders::Message),
    News(u32, News),
    Open(PathBuf),
    Files(PathBuf, Vec<PathBuf>),
    Subtitles(PathBuf, Vec<(String, Vec<Line>)>),
    Press(Hit),
    Show,
    Update(update::State),
}

type Context<'a> = &'a Cx<Message>;

#[derive(PartialEq)]
enum Stage {
    Empty,
    Opening,
    Open,
    Failed(String),
}

struct Viewer {
    folders: Folders<()>,
    device: ID3D11Device,
    player: Option<Player>,
    /// News about an older file are not wanted anymore.
    number: u32,
    stage: Stage,
    path: Option<PathBuf>,
    /// The videos in the same folder.
    files: Vec<PathBuf>,
    length: f64,
    volume: f32,
    muted: bool,
    speed: f64,
    again: bool,
    /// Stays above the other windows.
    on_top: bool,
    go_on: bool,
    sounds: Vec<Sound>,
    sound: usize,
    /// Name and lines of each subtitle file, and which is shown.
    subtitles: Vec<(String, Vec<Line>)>,
    subtitle: Option<usize>,
    want_subtitles: bool,
    /// The mouse was last moved: the controls hide after a while.
    moved: Instant,
    mouse: (f32, f32),
    full: bool,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    /// The slider that is being dragged, and if the film was playing before.
    held: Option<(Hit, bool)>,
    section: Option<Section>,
    keys: bool,
    icon: Option<Image>,
    notice: Option<(String, bool)>,
    notice_area: Rect,
    /// Of the last drawing.
    drawn: Instant,
    hwnd: HWND,
    awake: bool,
    report: Option<Report>,
}

/// `--time`: the first picture. `--play`: and how well five seconds of it play.
struct Report {
    play: bool,
    first: Option<(f64, Instant)>,
}

fn is_video(path: &Path) -> bool {
    path.extension().is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// The videos of a folder in the order Explorer shows them.
fn videos(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let file = |e: &std::fs::DirEntry| e.file_type().is_ok_and(|t| !t.is_dir());
    let mut files: Vec<PathBuf> = entries.flatten().filter(file).map(|e| e.path()).filter(|p| is_video(p)).collect();
    shell::sort_by_name(&mut files, |f| f.file_name().unwrap_or_default());
    files
}

fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl Viewer {
    fn new(cx: Context, canvas: &Canvas, start: Option<PathBuf>, report: Option<Report>) -> Self {
        let device = unsafe { canvas.swapchain.GetDevice() }.expect("the window is drawn with it");
        let volume = registry::read_number(KEY, "Volume").unwrap_or(100).min(100) as f32 / 100.0;
        let mut viewer = Viewer {
            folders: Folders::default(),
            device,
            player: None,
            number: 0,
            stage: Stage::Empty,
            path: None,
            files: Vec::new(),
            length: 0.0,
            volume,
            muted: registry::read_flag(KEY, "Muted", false),
            speed: 1.0,
            again: settings::LOOP.on(),
            on_top: false,
            go_on: settings::GO_ON.on(),
            sounds: Vec::new(),
            sound: 0,
            subtitles: Vec::new(),
            subtitle: None,
            want_subtitles: registry::read_flag(KEY, "Subtitles", true),
            moved: Instant::now(),
            mouse: (0.0, 0.0),
            full: false,
            spots: Vec::new(),
            hot: None,
            held: None,
            section: None,
            keys: false,
            icon: canvas.icon(include_bytes!("../../../assets/icons/fast-video-viewer.ico")),
            notice: None,
            notice_area: canvas.notice_box(),
            drawn: Instant::now(),
            hwnd: cx.hwnd,
            awake: false,
            report,
        };
        cx.accept_files();
        if let Some(path) = start {
            viewer.open(cx, path);
        }
        if viewer.report.is_none() {
            cx.poster.run(|| Message::Update(update::soon()));
        }
        viewer
    }

    fn open(&mut self, cx: Context, path: PathBuf) {
        self.number += 1;
        let (number, poster) = (self.number, cx.poster.clone());
        // a new engine each time: the old one may still have something to say about its file
        let result = Player::new(&self.device, move |news| {
            poster.post(Message::News(number, news));
        })
        .and_then(|mut p| {
            p.volume(if self.report.is_some() { 0.0 } else { self.volume }, self.muted);
            p.speed(self.speed);
            p.open(&path)?;
            Ok(p)
        });
        self.player = None;
        self.stage = match result {
            Ok(player) => {
                self.player = Some(player);
                Stage::Opening
            }
            Err(e) => Stage::Failed(e.message()),
        };
        (self.length, self.sound, self.subtitle) = (0.0, 0, None);
        (self.sounds, self.subtitles) = Default::default();
        (self.section, self.keys, self.moved) = (None, false, Instant::now());
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        cx.title(&format!("{name} – Fast Video Viewer"));
        let film = path.clone();
        cx.poster.run(move || {
            let read = |p: PathBuf| {
                Some((p.file_name().unwrap_or_default().to_string_lossy().into_owned(), subtitles::load(&p)?))
            };
            Message::Subtitles(film.clone(), subtitles::beside(&film).into_iter().filter_map(read).collect())
        });
        if !self.files.contains(&path) {
            let film = path.clone();
            cx.poster.run(move || {
                let files = film.parent().map(videos).unwrap_or_default();
                Message::Files(film, files)
            });
        }
        self.path = Some(path);
        self.stay_awake();
        cx.timer(HIDE, 500);
        cx.redraw();
    }

    /// The video `by` places further in the folder.
    fn neighbour(&self, by: isize) -> Option<PathBuf> {
        let at = self.files.iter().position(|f| Some(f) == self.path.as_ref())?;
        self.files.get(at.checked_add_signed(by)?).cloned()
    }

    fn go(&mut self, cx: Context, by: isize) {
        if let Some(path) = self.neighbour(by) {
            cx.poster.post(Message::Open(path));
        }
    }

    fn playing(&self) -> bool {
        self.player.as_ref().is_some_and(Player::playing)
    }

    /// The screen stays on while something plays.
    fn stay_awake(&mut self) {
        let playing = self.stage == Stage::Open && self.playing();
        if std::mem::replace(&mut self.awake, playing) != playing {
            let more = if playing { ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { EXECUTION_STATE(0) };
            unsafe { SetThreadExecutionState(ES_CONTINUOUS | more) };
        }
    }

    fn notify(&mut self, cx: Context, words: impl Into<String>) {
        self.notice = Some((words.into(), false));
        cx.timer(NOTICE, 1500);
        cx.redraw();
    }

    fn play(&mut self, on: bool) {
        if let Some(p) = &self.player {
            if on && self.length > 0.0 && p.time() >= self.length - 0.1 {
                p.seek(0.0, false);
            }
            p.play(on);
        }
    }

    fn jump(&mut self, cx: Context, time: f64) {
        if let Some(p) = &self.player {
            p.seek(time, false);
            self.moved = Instant::now();
        }
        cx.redraw();
    }

    fn set_volume(&mut self, volume: f32, muted: bool) {
        (self.volume, self.muted) = (volume.clamp(0.0, 1.0), muted);
        if let Some(p) = &self.player {
            p.volume(self.volume, muted);
        }
    }

    fn save_volume(&self) {
        registry::write_number(KEY, "Volume", (self.volume * 100.0).round() as u32);
        registry::write_number(KEY, "Muted", self.muted as u32);
    }

    fn louder(&mut self, cx: Context, by: f32) {
        let volume = self.volume + by;
        // whole steps end at whole fives; the small ones of a touchpad would be rounded away
        self.set_volume(if by.abs() < 0.05 { volume } else { (volume * 20.0).round() / 20.0 }, false);
        self.save_volume();
        self.notify(cx, format!("Volume {:.0} %", self.volume * 100.0));
    }

    fn faster(&mut self, cx: Context, by: isize) {
        let at = SPEEDS.iter().position(|s| *s == self.speed).unwrap_or(3);
        self.set_speed(cx, SPEEDS[at.saturating_add_signed(by).min(SPEEDS.len() - 1)]);
    }

    fn set_speed(&mut self, cx: Context, speed: f64) {
        self.speed = speed;
        if let Some(p) = &self.player {
            p.speed(speed);
        }
        self.notify(cx, format!("Speed {speed}×"));
    }

    fn next_subtitle(&mut self, cx: Context) {
        let next = self.subtitle.map_or(0, |s| s + 1);
        self.subtitle = (next < self.subtitles.len()).then_some(next);
        self.want_subtitles = self.subtitle.is_some();
        if !self.subtitles.is_empty() {
            registry::write_number(KEY, "Subtitles", self.want_subtitles as u32);
        }
        let words = match self.subtitle {
            Some(s) => format!("Subtitles: {}", self.subtitles[s].0),
            None if self.subtitles.is_empty() => "No subtitle file (.srt, .vtt) next to this video".into(),
            None => "Subtitles off".into(),
        };
        self.notify(cx, words);
    }

    fn next_sound(&mut self, cx: Context) {
        if self.sounds.len() < 2 {
            return self.notify(cx, "This video has no other sound track");
        }
        self.sound = (self.sound + 1) % self.sounds.len();
        if let Some(p) = &self.player {
            p.choose_sound(&self.sounds, self.sound);
        }
        self.notify(cx, format!("Sound track {}", self.sounds[self.sound].name));
    }

    fn set_full(&mut self, cx: Context, on: bool) {
        if self.full != on {
            self.full = on;
            cx.full_screen(on);
        }
    }

    fn show(&mut self, cx: Context, section: Option<Section>) {
        if section.is_some() {
            self.play(false);
            self.set_full(cx, false);
        }
        (self.section, self.hot) = (section, None);
        cx.redraw();
    }

    fn ask(&mut self, cx: Context) {
        self.play(false);
        self.hot = None;
        let here = self.path.as_ref().and_then(|p| p.parent());
        let ask = Ask {
            title: "Open a video",
            button: "Open",
            start: folders::start(here, KEY, "Videos"),
            create: false,
            before: Vec::new(),
            files: Some(Files { what: "videos", kinds: EXTENSIONS, previews: true }),
        };
        self.folders.ask(cx, Message::Folders, ask, ());
    }

    fn chosen(&mut self, cx: Context, path: PathBuf) {
        folders::keep(KEY, &path);
        self.open(cx, path);
    }

    fn press(&mut self, cx: Context, hit: Hit) {
        match hit {
            Hit::Open => self.ask(cx),
            Hit::Play => self.play(!self.playing()),
            Hit::Before => self.go(cx, -1),
            Hit::After => self.go(cx, 1),
            Hit::Speed => {
                let at = SPEEDS.iter().position(|s| *s == self.speed).unwrap_or(3);
                self.set_speed(cx, SPEEDS[(at + 1) % SPEEDS.len()]);
            }
            Hit::Subtitles => self.next_subtitle(cx),
            Hit::Sound => self.next_sound(cx),
            Hit::Mute => {
                self.set_volume(self.volume, !self.muted);
                self.save_volume();
            }
            Hit::Time | Hit::Volume => {
                self.held = Some((hit, self.playing()));
                if hit == Hit::Time {
                    self.play(false);
                }
                cx.capture();
                self.slide(true);
            }
            Hit::Full => self.set_full(cx, !self.full),
            Hit::Settings => self.show(cx, Some(Section::General)),
            Hit::Section(section) => self.show(cx, Some(section)),
            Hit::Close => self.show(cx, None),
            Hit::Theme(choice) => cx.later(move |_| choice.save()),
            Hit::Loop => {
                self.again = !self.again;
                settings::LOOP.write(self.again as u32);
                if self.section.is_none() {
                    self.notify(cx, if self.again { "Again and again" } else { "Only once" });
                }
            }
            Hit::OnTop => {
                self.on_top = !self.on_top;
                let on = self.on_top;
                cx.later(move |hwnd| window::on_top(hwnd, on));
                self.notify(cx, if on { "Stays above other windows" } else { "Like other windows" });
            }
            Hit::GoOn => {
                self.go_on = !self.go_on;
                settings::GO_ON.write(self.go_on as u32);
            }
            Hit::Default => shell::open("ms-settings:defaultapps?registeredAppUser=Fast%20Video%20Viewer"),
            Hit::Author => shell::open(update::AUTHOR),
            Hit::Project => shell::open(update::PROJECT),
            Hit::Launcher => apps::open_launcher(),
        }
        self.moved = Instant::now();
        cx.redraw();
    }

    /// Where on a slider the mouse is.
    fn along(&self, slider: Hit) -> Option<f32> {
        let (area, _) = self.spots.iter().find(|s| s.1 == slider)?;
        Some(((self.mouse.0 - area.left) / (area.right - area.left)).clamp(0.0, 1.0))
    }

    /// The slider follows the mouse. `rough`: it is still held.
    fn slide(&mut self, rough: bool) {
        let Some((hit, _)) = self.held else { return };
        let Some(part) = self.along(hit) else { return };
        match hit {
            Hit::Time if self.length <= 0.0 => {} // nobody knows how long it is
            Hit::Time => {
                let to = part as f64 * self.length;
                // one after the other, or the picture never arrives
                if let Some(p) = self.player.as_ref().filter(|p| !rough || !p.seeking()) {
                    p.seek(to, rough);
                }
            }
            _ => self.set_volume(part, false),
        }
    }

    fn let_go(&mut self, cx: Context) {
        let Some((hit, playing)) = self.held else { return };
        self.slide(false);
        self.held = None;
        cx.release();
        if hit == Hit::Time {
            self.play(playing);
        } else {
            self.save_volume();
        }
        cx.redraw();
    }

    /// The controls are there while something is to be done with them.
    fn controls(&self) -> bool {
        self.folders.is_open()
            || self.stage != Stage::Open
            || !self.playing()
            || self.held.is_some()
            || self.moved.elapsed() < STAY
    }

    fn point(&mut self, cx: Context) {
        let hot = page::hit(&self.spots, self.mouse.0, self.mouse.1);
        if hot != self.hot || matches!(hot, Some(Hit::Time)) {
            self.hot = hot;
            cx.redraw();
        }
    }

    fn key(&mut self, cx: Context, key: Key) {
        if let Some(section) = self.section {
            match key.code {
                VK_ESCAPE => self.show(cx, None),
                VK_TAB => {
                    self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift);
                    cx.redraw();
                }
                VK_RETURN | VK_SPACE => {
                    if let Some(hit) = self.hot {
                        self.press(cx, hit);
                    }
                }
                VK_F1 if section != Section::Keys => self.show(cx, Some(Section::Keys)),
                _ => {}
            }
            return;
        }
        let time = self.player.as_ref().map_or(0.0, Player::time);
        let far = if key.ctrl { 60.0 } else { 5.0 };
        if key.ctrl(VK_O) {
            return self.ask(cx);
        }
        if key.alt {
            if key.code == VK_RETURN {
                self.set_full(cx, !self.full);
            }
            return;
        }
        match key.code {
            VK_ESCAPE if self.keys => self.keys = false,
            VK_ESCAPE if self.full => self.set_full(cx, false),
            VK_ESCAPE => cx.close(),
            VK_F1 => self.keys = !self.keys,
            VK_SPACE | VK_K => self.press(cx, Hit::Play),
            VK_RETURN if self.stage == Stage::Empty => self.ask(cx),
            VK_LEFT => self.jump(cx, time - far),
            VK_RIGHT => self.jump(cx, time + far),
            VK_HOME => self.jump(cx, 0.0),
            VK_END if self.length > 0.0 => self.jump(cx, self.length),
            VK_UP => self.louder(cx, 0.05),
            VK_DOWN => self.louder(cx, -0.05),
            VK_PRIOR => self.go(cx, -1),
            VK_NEXT => self.go(cx, 1),
            VK_F | VK_F11 => self.set_full(cx, !self.full),
            VK_M => self.press(cx, Hit::Mute),
            VK_S => self.next_subtitle(cx),
            VK_A => self.next_sound(cx),
            VK_L => self.press(cx, Hit::Loop),
            VK_T => self.press(cx, Hit::OnTop),
            VK_OEM_4 => self.faster(cx, -1),
            VK_OEM_6 => self.faster(cx, 1),
            VK_OEM_COMMA | VK_OEM_PERIOD => {
                self.play(false);
                if let Some(p) = &self.player {
                    p.step(key.code == VK_OEM_PERIOD);
                }
            }
            VIRTUAL_KEY(digit @ 0x30..=0x39) if !key.ctrl && !key.shift && self.length > 0.0 => {
                self.jump(cx, self.length * (digit - 0x30) as f64 / 10.0);
            }
            _ => {}
        }
        cx.redraw();
    }

    fn menu(&self, cx: Context) {
        let i = |name: String, symbol, hit| Item::new(name, Message::Press(hit)).symbol(symbol);
        let open = self.stage == Stage::Open;
        let subtitle = self.subtitle.map_or("off", |s| self.subtitles[s].0.as_str()).replace('&', "&&");
        let sound = self.sounds.get(self.sound).map_or(String::new(), |s| format!(": {}", s.name));
        let play = if self.playing() { ("Pause", "\u{E769}") } else { ("Play", "\u{E768}") };
        let mut items = vec![
            i(format!("{}\tSpace", play.0), play.1, Hit::Play).when(open),
            i("Next video\tPage ↓".into(), "\u{E893}", Hit::After).when(self.neighbour(1).is_some()),
            i("Video before\tPage ↑".into(), "\u{E892}", Hit::Before).when(self.neighbour(-1).is_some()),
            Item::line(),
            i(format!("Speed: {}×\t[  ]", self.speed), "\u{EC57}", Hit::Speed).when(open),
            i(format!("Subtitles: {subtitle}\tS"), "\u{E7F0}", Hit::Subtitles).when(!self.subtitles.is_empty()),
            i(format!("Sound track{sound}\tA"), "\u{E8D6}", Hit::Sound).when(self.sounds.len() > 1),
            i(format!("{}\tL", if self.again { "Play only once" } else { "Again and again" }), "\u{E8EE}", Hit::Loop),
            Item::line(),
            i("Full screen\tF".into(), "\u{E740}", Hit::Full),
            i(
                format!("{}\tT", if self.on_top { "Like other windows" } else { "Always on top" }),
                "\u{E718}",
                Hit::OnTop,
            ),
            i("Open…\tCtrl+O".into(), "\u{E8E5}", Hit::Open),
            i("Settings".into(), "\u{E713}", Hit::Settings),
        ];
        if self.path.is_some() {
            items.insert(items.len() - 1, Item::new("Show in its folder", Message::Show).symbol("\u{E838}"));
        }
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(message) = window::menu(hwnd, items) {
                poster.post(message);
            }
        });
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::News(number, news) if number == self.number => self.news(cx, news),
            Message::News(..) => {}
            Message::Open(path) => {
                self.folders.close();
                self.open(cx, path);
            }
            Message::Folders(message) => {
                if let Step::Chosen(path, ()) = self.folders.receive(message, cx, Message::Folders) {
                    self.chosen(cx, path);
                }
            }
            Message::Files(film, files) => {
                if Some(&film) == self.path.as_ref() {
                    self.files = files;
                }
            }
            Message::Subtitles(film, found) => {
                if Some(&film) == self.path.as_ref() {
                    self.subtitle = (self.want_subtitles && !found.is_empty()).then_some(0);
                    self.subtitles = found;
                }
            }
            Message::Press(hit) => self.press(cx, hit),
            Message::Show => {
                if let Some(path) = self.path.clone() {
                    self.set_full(cx, false);
                    cx.later(move |_| shell::show_in_folder(&path));
                }
            }
            Message::Update(update::State::Available(version)) => {
                self.notice = Some((format!("Version {version} is available"), true));
                cx.timer(NOTICE, 8000);
            }
            Message::Update(_) => {}
        }
        cx.redraw();
    }

    fn news(&mut self, cx: Context, news: News) {
        let Some(p) = &mut self.player else { return };
        match news {
            News::Opened => {
                self.length = p.length();
                self.sounds = p.sounds();
                self.stage = Stage::Open;
            }
            News::Picture => p.ready = true,
            News::Failed => {
                self.player = None;
                self.stage = Stage::Failed(self.path.as_deref().map(why_not).unwrap_or_default());
                if self.report.is_some() {
                    let _ = writeln!(std::io::stdout(), "can’t be played");
                    std::process::exit(1);
                }
            }
            News::Ended => {
                if self.again {
                    p.seek(0.0, false);
                    p.play(true);
                } else if self.go_on && self.report.is_none() && self.neighbour(1).is_some() {
                    self.go(cx, 1);
                }
            }
            News::Changed => {}
        }
        self.stay_awake();
    }

    fn paint_film(&mut self, c: &Canvas) -> Result<()> {
        c.fill(rect(0.0, 0.0, c.width, c.height), 0x000000, 1.0); // black around a film, in every theme
        let Some(p) = &mut self.player else { return Ok(()) };
        let mut bottom = c.height;
        if let Some((w, h)) = p.size() {
            let scale = (c.width / w).min(c.height / h);
            let (w, h) = ((w * scale).round(), (h * scale).round());
            let (x, y) = (((c.width - w) / 2.0).floor(), ((c.height - h) / 2.0).floor());
            p.draw(c, rect(x, y, x + w, y + h))?;
            bottom = y + h;
        } else if self.stage == Stage::Open {
            c.symbol("\u{E8D6}", rect(0.0, 0.0, c.width, c.height), 96.0, 0x707784)?; // only sound
        }
        let words = self.subtitle.map(|s| subtitles::at(&self.subtitles[s].1, p.time())).unwrap_or_default();
        if !words.is_empty() && !self.keys {
            // white on black, whatever the theme is: it stands on the film
            let size = (c.height / c.dpi / 26.0).clamp(15.0, 44.0);
            let layout = c.layout(&words, size, true, c.width * 0.86)?;
            unsafe { layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)? };
            let (width, height) = c.size_of(&layout)?;
            let low = if self.controls() { c.height - 104.0 * c.dpi } else { bottom - c.height * 0.04 };
            let (x, y) = ((c.width * 0.07).round(), (low.min(c.height - 12.0 * c.dpi) - height).round());
            let (middle, side) = (c.width / 2.0, width / 2.0 + 12.0 * c.dpi);
            let behind = rect(middle - side, y - 4.0 * c.dpi, middle + side, y + height + 5.0 * c.dpi);
            c.round_box(behind, 6.0, 0x000000, 0.62);
            c.draw_layout(&layout, x, y, 0xffffff);
        }
        Ok(())
    }

    /// A round button with a symbol. Returns where the next one goes.
    fn button(&mut self, c: &Canvas, x: f32, y: f32, symbol: &str, hit: Hit, enabled: bool) -> Result<f32> {
        let (d, t) = (c.dpi, c.theme);
        let area = rect(x, y - 18.0 * d, x + 36.0 * d, y + 18.0 * d);
        if enabled {
            c.round_box(area, 8.0, t.raised, c.fade("button", area, self.hot == Some(hit)));
            self.spots.push((area, hit));
        }
        if enabled {
            c.symbol(symbol, area, 15.0, t.text)?
        } else {
            c.resting(symbol, area, 15.0)?
        }
        Ok(area.right + 2.0 * d)
    }

    fn paint_controls(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        // the name on top
        if !self.full {
            c.fill(rect(0.0, 0.0, c.width, TITLE * d), t.background, 0.88);
        }
        let name = self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        if let Some(name) = name.filter(|_| !self.full) {
            let area = rect(16.0 * d, 0.0, c.width - (BUTTONS + 16.0) * d, (TITLE - 4.0) * d);
            c.line_in(&name, area, 13.0, false, Align::Left, t.text)?;
        }
        if self.stage != Stage::Open {
            return Ok(());
        }
        let width = (c.width - 24.0 * d).min(1100.0 * d);
        let left = ((c.width - width) / 2.0).round();
        let bar = rect(left, c.height - 92.0 * d, left + width, c.height - 12.0 * d);
        c.round_box(bar, 14.0, t.surface, 0.94);

        // where in the film
        let time = self.player.as_ref().map_or(0.0, Player::time);
        let line = rect(bar.left + 18.0 * d, bar.top + 8.0 * d, bar.right - 18.0 * d, bar.top + 30.0 * d);
        let held = matches!(self.held, Some((Hit::Time, _)));
        self.spots.push((line, Hit::Time));
        let part = if held { self.along(Hit::Time).unwrap_or(0.0) } else { (time / self.length.max(0.01)) as f32 };
        self.slider(c, line, part, held || self.hot == Some(Hit::Time));
        if self.hot == Some(Hit::Time) || held {
            let words = clock(self.along(Hit::Time).unwrap_or(0.0) as f64 * self.length);
            let (half, x) = (34.0 * d, self.mouse.0.clamp(line.left, line.right));
            let tip = rect(x - half, bar.top - 32.0 * d, x + half, bar.top - 6.0 * d);
            c.round_box(tip, 7.0, t.surface, 0.96);
            c.line_in(&words, tip, 12.5, true, Align::Centre, t.text)?;
        }

        let y = bar.top + 53.0 * d;
        let play = if self.playing() { "\u{E769}" } else { "\u{E768}" };
        let (before, after) = (self.neighbour(-1).is_some(), self.neighbour(1).is_some());
        let mut x = bar.left + 10.0 * d;
        x = self.button(c, x, y, "\u{E892}", Hit::Before, before)?;
        x = self.button(c, x, y, play, Hit::Play, true)?;
        x = self.button(c, x, y, "\u{E893}", Hit::After, after)?;
        let words = format!("{} / {}", clock(if held { part as f64 * self.length } else { time }), clock(self.length));
        let room = c.measure(&words, 13.0, false)?;
        c.line_in(
            &words,
            rect(x + 8.0 * d, y - 18.0 * d, x + 12.0 * d + room, y + 18.0 * d),
            13.0,
            false,
            Align::Left,
            t.dim,
        )?;

        // from the right
        let step = 38.0 * d;
        let mut x = bar.right - 10.0 * d - 36.0 * d;
        self.button(c, x, y, if self.full { "\u{E73F}" } else { "\u{E740}" }, Hit::Full, true)?;
        x -= step;
        self.button(c, x, y, "\u{E713}", Hit::Settings, true)?;
        let volume = rect(x - 96.0 * d, y - 12.0 * d, x - 12.0 * d, y + 12.0 * d);
        self.spots.push((volume, Hit::Volume));
        let hot = self.hot == Some(Hit::Volume) || matches!(self.held, Some((Hit::Volume, _)));
        self.slider(c, volume, if self.muted { 0.0 } else { self.volume }, hot);
        x = volume.left - 44.0 * d;
        let symbol = match (self.muted || self.volume == 0.0, self.volume) {
            (true, _) => "\u{E74F}",
            (_, v) if v < 0.34 => "\u{E993}",
            (_, v) if v < 0.67 => "\u{E994}",
            _ => "\u{E995}",
        };
        self.button(c, x, y, symbol, Hit::Mute, true)?;
        // these only where there is room and something to choose
        let mut room = x - (bar.left + 300.0 * d);
        if self.sounds.len() > 1 && room > step {
            (x, room) = (x - step, room - step);
            self.button(c, x, y, "\u{E8D6}", Hit::Sound, true)?;
        }
        if !self.subtitles.is_empty() && room > step {
            (x, room) = (x - step, room - step);
            self.button(c, x, y, "\u{E7F0}", Hit::Subtitles, true)?;
            if self.subtitle.is_some() {
                c.fill(rect(x + 11.0 * d, y + 14.0 * d, x + 25.0 * d, y + 16.0 * d), t.accent, 1.0);
            }
        }
        if room > step + 10.0 * d {
            let area = rect(x - 50.0 * d, y - 18.0 * d, x - 4.0 * d, y + 18.0 * d);
            if self.hot == Some(Hit::Speed) {
                c.round_box(area, 8.0, t.raised, 1.0);
            }
            let ink = if self.speed == 1.0 { t.dim } else { t.text };
            c.line_in(&format!("{}×", self.speed), area, 13.0, true, Align::Centre, ink)?;
            self.spots.push((area, Hit::Speed));
        }
        Ok(())
    }

    fn slider(&self, c: &Canvas, area: Rect, part: f32, hot: bool) {
        let (d, t) = (c.dpi, c.theme);
        let (y, half) = ((area.top + area.bottom) / 2.0, if hot { 3.0 * d } else { 2.0 * d });
        let part = part.clamp(0.0, 1.0);
        let x = area.left + (area.right - area.left) * part;
        c.round_box(rect(area.left, y - half, area.right, y + half), half / d, t.dim, 0.35);
        if part > 0.0 {
            c.round_box(rect(area.left, y - half, x, y + half), half / d, t.accent, 1.0);
        }
        c.circle(x, y, if hot { 8.0 * d } else { 6.0 * d }, t.accent);
    }

    fn paint_start(&mut self, c: &Canvas, title: &str, words: &str) -> Result<()> {
        let t = c.theme;
        let hot = self.hot == Some(Hit::Open);
        let button = ("Open a video", Hit::Open, hot);
        page::start(c, &mut self.spots, self.icon.as_ref(), (title, words), button)?;
        window::name(c, "Fast Video Viewer", NAME)?;
        let gear = window::gear(c);
        c.round_box(gear, CONTROL, t.raised, c.fade("gear", gear, self.hot == Some(Hit::Settings)));
        c.symbol("\u{E713}", gear, 14.0, t.text)?;
        self.spots.push((gear, Hit::Settings));
        Ok(())
    }

    fn paint_settings(&mut self, c: &Canvas, section: Section) -> Result<()> {
        let tabs = [
            (Section::General, "\u{E713}", "General"),
            (Section::Keys, "\u{E765}", "Keys"),
            (Section::About, "\u{EB52}", "About"),
        ];
        let tabs = tabs.map(|(s, symbol, name)| TabItem { symbol, name, open: s == section, action: Hit::Section(s) });
        let top = TITLE * c.dpi;
        let mut p = Page::new(c, "Settings", &tabs, self.hot, top, Some(Hit::Close), Hit::Author)?;
        p.scrolled(section as u32, |p| {
        match section {
            Section::General => {
                p.title("General")?;
                p.theme(Hit::Theme)?;
                p.setting(&settings::GO_ON, self.go_on as u32, |_| Hit::GoOn)?;
                p.setting(&settings::LOOP, self.again as u32, |_| Hit::Loop)?;
                p.card_buttons(
                    "Open videos with this app",
                    "Windows asks you which types it should open.",
                    &[("Choose…", false, Hit::Default)],
                )?;
                p.card(
                    "Subtitles",
                    "A file with the same name next to the video is used by itself: film.srt, film.en.srt or film.vtt.",
                    0.0,
                )?;
                p.card(
                    "What can be played",
                    "MP4, MOV, MKV, WebM, AVI, WMV, MPEG and more, with the decoders of Windows and of your graphics card. \
                     The app itself brings none.",
                    0.0,
                )?;
            }
            Section::Keys => {
                p.title("Keys")?;
                let (d, t) = (c.dpi, c.theme);
                for (key, what) in KEYS {
                    let row = rect(p.left, p.y, p.right, p.y + 30.0 * d);
                    c.line_in(key, row, 13.5, true, Align::Left, t.text)?;
                    let right = rect(row.left + 170.0 * d, row.top, row.right, row.bottom);
                    c.line_in(what, right, 13.5, false, Align::Left, t.dim)?;
                    p.y = row.bottom;
                }
            }
            Section::About => p.about(
                "Fast Video Viewer",
                "Open it and it plays",
                "windows-rs, and the media engine of Windows, which decodes and keeps picture and sound together.",
                self.icon.as_ref(),
                [Hit::Author, Hit::Project, Hit::Launcher],
            )?,
        }
        Ok(())
        })?;
        self.spots = p.spots;
        Ok(())
    }

    /// For `--time` and `--play`.
    fn measure(&mut self) {
        let Some(report) = &mut self.report else { return };
        let Some(p) = self.player.as_ref().filter(|p| p.ready) else { return };
        let (at, since) = *report.first.get_or_insert((shell::since_launch(), Instant::now()));
        let mut out = std::io::stdout();
        if !report.play {
            let _ = writeln!(out, "first picture {at:.0} ms after launch");
        } else if since.elapsed() > Duration::from_secs(5) {
            let (shown, dropped) = p.counts();
            let (time, sounds) = (p.time(), self.sounds.len());
            let _ = writeln!(
                out,
                "first picture {at:.0} ms after launch, at {time:.1} s after 5 s, {shown} pictures, {dropped} left out, \
                 {sounds} sound tracks, {:.0} s long, {:?}",
                self.length,
                p.size()
            );
        } else {
            return;
        }
        std::process::exit(0);
    }
}

impl App for Viewer {
    type Message = Message;

    fn draw(&mut self, c: &Canvas) -> Result<()> {
        // a window nobody can see is drawn without waiting for the screen: don't do that a thousand times a second
        if self.drawn.elapsed() < Duration::from_millis(3) && self.playing() {
            std::thread::sleep(Duration::from_millis(4));
        }
        self.drawn = Instant::now();
        self.spots.clear();
        self.notice_area = c.notice_box();
        if let Some(section) = self.section {
            self.paint_settings(c, section)?;
        } else {
            match &self.stage {
                Stage::Empty => {
                    self.paint_start(c, "Fast Video Viewer", "Open a video, or drop one here.")?;
                }
                Stage::Failed(words) => {
                    let words = words.clone();
                    self.paint_start(c, "This video can’t be played", &words)?;
                    self.paint_controls(c)?;
                }
                Stage::Opening | Stage::Open => {
                    self.paint_film(c)?;
                    if self.controls() {
                        self.paint_controls(c)?;
                    }
                }
            }
            if self.keys {
                c.list(KEYS, 150.0)?;
            }
        }
        if let Some((words, update)) = &self.notice {
            // not over the controls
            let up = if self.section.is_none() { 92.0 * c.dpi } else { 0.0 };
            if *update {
                self.notice_area = rect(
                    self.notice_area.left,
                    self.notice_area.top - up,
                    self.notice_area.right,
                    self.notice_area.bottom - up,
                );
            }
            unsafe { c.context.SetTransform(&Matrix3x2::translation(0.0, -up)) };
            c.notice(words)?;
            unsafe { c.context.SetTransform(&Matrix3x2::identity()) };
        }
        self.measure();
        let waits = self.player.as_ref().is_some_and(|p| p.seeking());
        if self.section.is_none() && (self.playing() || waits) {
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) }; // the next picture
        }
        self.folders.draw(c)
    }

    fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        let event = match self.folders.event(event, cx, Message::Folders) {
            Step::App(event) => event,
            Step::Taken => return,
            Step::Chosen(path, ()) => return self.chosen(cx, path),
        };
        match event {
            Event::Key(key) => self.key(cx, key),
            Event::Move(x, y) => {
                // Windows also says so when only the picture under the mouse has changed
                if (x, y) != self.mouse {
                    (self.mouse, self.moved) = ((x, y), Instant::now());
                    cx.show_cursor(true);
                    self.slide(true);
                    self.point(cx);
                    cx.redraw();
                }
            }
            Event::Leave => {
                self.hot = None;
                cx.redraw();
            }
            Event::Down { button: Button::Left, x, y, double } => {
                self.mouse = (x, y);
                self.point(cx);
                if self.notice.as_ref().is_some_and(|n| n.1) && inside(&self.notice_area, x, y) {
                    self.notice = None;
                    return apps::open_launcher();
                }
                if self.keys {
                    self.keys = false;
                    return cx.redraw();
                }
                if let Some(hit) = self.hot {
                    self.press(cx, hit);
                } else if self.section.is_none() && self.stage == Stage::Open {
                    // the first click of a double click has paused it: this one goes on
                    self.press(cx, Hit::Play);
                    if double {
                        self.press(cx, Hit::Full);
                    }
                }
            }
            Event::Down { button: Button::Back, .. } if self.section.is_some() => self.show(cx, None),
            Event::Down { button: Button::Back, .. } => self.go(cx, -1),
            Event::Down { button: Button::Forward, .. } if self.section.is_none() => self.go(cx, 1),
            Event::Up { button: Button::Left, x, y } => {
                self.mouse = (x, y);
                self.let_go(cx);
            }
            Event::Up { button: Button::Right, .. } if self.section.is_none() => self.menu(cx),
            Event::Lost => self.let_go(cx),
            Event::Wheel { by, .. } if self.section.is_none() => self.louder(cx, by * 0.05),
            Event::Timer(HIDE) => {
                self.stay_awake();
                if self.section.is_none() && !self.controls() {
                    cx.show_cursor(false);
                    self.hot = None;
                } else {
                    cx.show_cursor(true);
                }
            }
            Event::Timer(NOTICE) => {
                cx.stop_timer(NOTICE);
                self.notice = None;
                cx.redraw();
            }
            Event::Dropped(files) => {
                if let Some(path) = files.into_iter().next() {
                    cx.poster.post(Message::Open(path));
                }
            }
            Event::Settings => {
                (self.go_on, self.again) = (settings::GO_ON.on(), settings::LOOP.on());
                cx.redraw();
            }
            Event::Message(message) => self.receive(cx, message),
            _ => {}
        }
    }

    fn draggable(&self, x: f32, y: f32) -> bool {
        page::hit(&self.spots, x, y).is_none()
    }

    fn buttons(&self) -> Buttons {
        match self.section {
            _ if self.folders.is_open() => Buttons::Clear,
            Some(_) => Buttons::Solid,
            None if self.controls() => Buttons::Clear,
            None => Buttons::Hidden,
        }
    }
}

/// Why Windows does not play a file, and what would help.
fn why_not(path: &Path) -> String {
    // the first and the last part of a file say what is in it
    const PART: u64 = 256 << 10;
    let mut bytes = Vec::new();
    if let Ok(file) = File::open(path) {
        let _ = (&file).take(PART).read_to_end(&mut bytes);
        let left = file.metadata().map_or(0, |m| m.len().saturating_sub(PART)).min(PART);
        if left > 0 && (&file).seek(SeekFrom::End(-(left as i64))).is_ok() {
            let _ = file.take(left).read_to_end(&mut bytes);
        }
    }
    let has = |name: &str| bytes.windows(name.len()).any(|w| w == name.as_bytes());
    let extension = path.extension().unwrap_or_default().to_string_lossy().to_uppercase();
    let store =
        |what, name| format!("Windows cannot play {what} yet. The free “{name}” from the Microsoft Store adds it.");
    if has("V_VP9") || has("vp09") || has("V_VP8") {
        store(if has("V_VP8") { "VP8" } else { "VP9" }, "VP9 Video Extensions")
    } else if has("V_AV1") || has("av01") {
        store("AV1", "AV1 Video Extension")
    } else if has("V_MPEG2") || matches!(&*extension, "MPG" | "MPEG" | "VOB" | "M2V") {
        store("MPEG-2", "MPEG-2 Video Extension")
    } else if has("theora") || has("V_THEORA") {
        store("Theora", "Web Media Extensions")
    } else {
        format!("Windows has no decoder for what is in this {extension} file, or the file is damaged.")
            .replace("  ", " ")
    }
}

fn main() {
    let mut arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let word = arguments.first().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    let report = matches!(word.as_str(), "--time" | "--play").then(|| Report { play: word == "--play", first: None });
    if report.is_some() {
        arguments.remove(0);
    }
    let start = arguments.first().map(|a| std::path::absolute(a).unwrap_or(a.into()));
    let options = Options { name: "Fast Video Viewer", key: KEY, size: (1120, 700), smallest: (560, 380), video: true };
    window::run(options, |cx, canvas| Viewer::new(cx, canvas, start, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_knows_all_extensions() {
        let setup = include_str!("../../../installer/fast-apps.iss");
        assert!(setup.contains(&format!("#define VideoExtensions \"{}\"", EXTENSIONS.join(","))));
    }

    #[test]
    fn times() {
        assert_eq!([clock(-1.0), clock(65.9), clock(3725.0)], ["0:00", "1:05", "1:02:05"]);
        assert!(is_video(Path::new("a.b.MKV")) && !is_video(Path::new("mkv")));
    }
}
