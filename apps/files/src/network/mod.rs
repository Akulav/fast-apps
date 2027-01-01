//! The pages for the network, in the window of Fast Files: connecting to folders of other PCs, and sharing one's own,
//! step by step. `connect.rs` and `share.rs` do the work, `view.rs` draws.

pub mod connect;
pub mod share;
mod view;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use fast_common::canvas::{Canvas, Rect, inside};
use fast_common::folders::{self, Ask, Folders, Step};
use fast_common::page::{self, Spot};
use fast_common::text::{Edited, Field};
use fast_common::window::{self, Button, Cx, Event, Item, Key, Poster};
use fast_common::{shell, update};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::Result;

use connect::Refused;
use share::{Job, Shared};

/// The switches that open these pages. After the second can come the folder to share.
pub const SWITCH: &str = "--network";
pub const SHARE: &str = "--share";
/// Fast Files has the smaller numbers.
pub const NOTICE: usize = 40;

/// The pages are left: back to the files, or to a folder.
pub enum Done {
    Close,
    Open(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tab {
    Connect,
    Share,
    Now,
}

/// What the keyboard writes into.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Focus {
    Address,
    User,
    Password,
    Name,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Platform {
    Apple,
    Mac,
    Windows,
    Android,
    Linux,
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Tab(Tab),
    Field(Focus),
    /// A PC that was found.
    Server(String),
    Guest(bool),
    ShowPassword,
    NewPassword,
    Folder(String),
    /// All letters, as a menu.
    Letters,
    Again,
    Next,
    Back,
    Open(PathBuf),
    /// From the beginning.
    Anew,
    Choose,
    Write(bool),
    Own(bool),
    Home,
    Platform(Platform),
    Copy(String),
    How(Shared),
    Stop(Shared),
    Disconnect(char),
    Author,
    Close,
}

pub enum Message {
    Found(Vec<String>),
    /// With the number of the try: an answer to an earlier one is too late.
    SignedIn(u64, std::result::Result<Vec<String>, Refused>),
    Connected(u64, std::result::Result<char, Refused>),
    Folders(folders::Message),
    Letter(char),
    Shared(std::result::Result<Shared, String>),
    Stopped(std::result::Result<(), String>),
    Now(Vec<Shared>, Vec<(char, String)>),
    /// Is the network a public one, and is Windows' sharing off?
    Public(bool, bool),
    Edit(VIRTUAL_KEY),
}

/// Connecting: which PC, who one is there, which folder, done.
#[derive(Default)]
struct Connecting {
    step: usize,
    address: Field,
    /// None while Windows looks around.
    found: Option<Vec<String>>,
    server: String,
    /// The folder that was typed with the address.
    wanted: Option<String>,
    user: Field,
    password: Field,
    guest: bool,
    /// Nobody was asked for a name: Windows knew one, or guests may come in.
    known: bool,
    folders: Vec<String>,
    folder: Field,
    letters: Vec<char>,
    letter: char,
    again: bool,
}

/// Sharing: which folder, for whom, done.
#[derive(Default)]
struct Sharing {
    step: usize,
    folder: Option<PathBuf>,
    name: Field,
    write: bool,
    /// With the user's own account rather than a new one.
    own: bool,
    user: Field,
    password: Field,
    public: bool,
    /// Windows' sharing is turned off altogether.
    off: bool,
    home: bool,
    /// What was shared, and the password while this window is open.
    done: Option<Shared>,
}

pub struct Network {
    /// Set when the pages are to be left.
    pub done: Option<Done>,
    folders: Folders<()>,
    tab: Tab,
    connecting: Connecting,
    sharing: Sharing,
    shares: Vec<Shared>,
    connections: Vec<(char, String)>,
    platform: Platform,
    name: String,
    address: Option<String>,
    focus: Option<Focus>,
    shown: bool,
    busy: bool,
    tries: u64,
    wrong: String,
    spots: Vec<Spot<Hit>>,
    hot: Option<Hit>,
    notice: Option<String>,
    notice_area: Rect,
    poster: Poster<Message>,
}

type Context<'a> = &'a Cx<Message>;

/// A number for every try, also when the pages were left and opened again meanwhile.
fn next_try() -> u64 {
    static TRIES: AtomicU64 = AtomicU64::new(1);
    TRIES.fetch_add(1, Relaxed)
}

fn secret() -> Field {
    let mut field = Field::default();
    field.secret = true;
    field
}

fn own_name() -> String {
    std::env::var("USERNAME").unwrap_or_default()
}

impl Network {
    pub fn new(cx: Context, tab: Tab, folder: Option<PathBuf>) -> Self {
        let (name, address) = share::addresses();
        let mut network = Network {
            done: None,
            folders: Folders::default(),
            tab,
            connecting: Connecting::default(),
            sharing: Sharing::default(),
            shares: share::list(),
            connections: Vec::new(),
            platform: Platform::Apple,
            name,
            address,
            focus: None,
            shown: false,
            busy: false,
            tries: 0,
            wrong: String::new(),
            spots: Vec::new(),
            hot: None,
            notice: None,
            notice_area: Rect::default(),
            poster: cx.poster.clone(),
        };
        network.begin_connecting();
        network.begin_sharing();
        network.look();
        network.first_field();
        if let Some(folder) = folder {
            network.chosen(folder);
        } else if tab == Tab::Share {
            network.choose(cx);
        }
        network
    }

    fn look(&self) {
        self.poster.run(|| Message::Now(share::current(), connect::connections()));
    }

    fn begin_connecting(&mut self) {
        let found = self.connecting.found.take();
        self.connecting = Connecting { found, password: secret(), again: true, ..Connecting::default() };
        self.poster.run(|| Message::Found(connect::look_around()));
    }

    fn begin_sharing(&mut self) {
        self.sharing = Sharing { password: secret(), user: Field::new("shared"), ..Sharing::default() };
        self.sharing.name.select_all();
        self.poster.run(|| Message::Public(share::in_public(), share::is_off()));
    }

    /// The field that is written into first on this page.
    fn first_field(&mut self) {
        self.show(false);
        self.wrong.clear();
        self.focus = match (self.tab, self.connecting.step, self.sharing.step) {
            (Tab::Connect, 0, _) => Some(Focus::Address),
            (Tab::Connect, 1, _) if !self.connecting.guest => Some(Focus::User),
            (Tab::Connect, 2, _) if self.connecting.folders.is_empty() => Some(Focus::Name),
            (Tab::Share, _, 0) if self.sharing.folder.is_some() => Some(Focus::Name),
            (Tab::Share, _, 1) if !self.sharing.own => Some(Focus::Password),
            _ => None,
        };
    }

    /// The passwords as text, or as dots.
    fn show(&mut self, shown: bool) {
        self.shown = shown;
        (self.connecting.password.secret, self.sharing.password.secret) = (!shown, !shown);
    }

    /// The fields that can be written into on this page, in order.
    fn fields(&self) -> &'static [Focus] {
        match (self.tab, self.connecting.step, self.sharing.step) {
            (Tab::Connect, 0, _) => &[Focus::Address],
            (Tab::Connect, 1, _) if !self.connecting.guest => &[Focus::User, Focus::Password],
            (Tab::Connect, 2, _) if self.connecting.folders.is_empty() => &[Focus::Name],
            (Tab::Share, _, 0) if self.sharing.folder.is_some() => &[Focus::Name],
            (Tab::Share, _, 1) if !self.sharing.own => &[Focus::User, Focus::Password],
            _ => &[],
        }
    }

    fn field_of(&mut self, focus: Focus) -> &mut Field {
        match (self.tab, focus) {
            (Tab::Connect, Focus::User) => &mut self.connecting.user,
            (Tab::Connect, Focus::Password) => &mut self.connecting.password,
            (Tab::Connect, Focus::Name) => &mut self.connecting.folder,
            (_, Focus::User) => &mut self.sharing.user,
            (_, Focus::Password) => &mut self.sharing.password,
            (_, Focus::Name) => &mut self.sharing.name,
            (_, Focus::Address) => &mut self.connecting.address,
        }
    }

    fn field(&mut self) -> Option<&mut Field> {
        let focus = self.focus.filter(|f| self.fields().contains(f))?;
        Some(self.field_of(focus))
    }

    fn chosen(&mut self, folder: PathBuf) {
        self.wrong.clear();
        if let Some(wrong) = share::wrong_folder(&folder) {
            self.wrong = wrong.into();
            return;
        }
        // "D:\" has no name
        let name = folder.file_name().map_or_else(|| "Files".into(), |n| n.to_string_lossy().into_owned());
        self.sharing.name = Field::new(&name);
        self.sharing.name.select_all();
        self.sharing.folder = Some(folder);
        self.sharing.step = 0;
        self.focus = Some(Focus::Name);
    }

    // ---- connecting ----

    fn who(&self) -> Option<(String, String)> {
        let c = &self.connecting;
        (!c.guest && !c.known).then(|| (c.user.text().trim().to_string(), c.password.text()))
    }

    fn sign_in(&mut self) {
        let (server, who) = (self.connecting.server.clone(), self.who());
        (self.busy, self.tries) = (true, next_try());
        let number = self.tries;
        self.poster.run(move || {
            let who = who.as_ref().map(|w| (&*w.0, &*w.1));
            Message::SignedIn(number, connect::sign_in(&server, who))
        });
    }

    /// Is this the page with the list of folders?
    fn choosing(&self) -> bool {
        self.tab == Tab::Connect && self.connecting.step == 2 && !self.connecting.folders.is_empty() && !self.busy
    }

    /// The next folder in the list, or the one before.
    fn other_folder(&mut self, by: isize) {
        let c = &mut self.connecting;
        let chosen = c.folder.text();
        let at = c.folders.iter().position(|f| f.eq_ignore_ascii_case(&chosen));
        let to = at.map_or(0, |at| at.saturating_add_signed(by).min(c.folders.len() - 1));
        c.folder = Field::new(&c.folders[to]);
        self.wrong.clear();
    }

    fn next_connecting(&mut self) {
        match self.connecting.step {
            0 => {
                let Some((server, wanted)) = connect::parse(&self.connecting.address.text()) else {
                    self.wrong = "Type the name of the PC or NAS, or its address, such as 192.168.1.20.".into();
                    return;
                };
                (self.connecting.server, self.connecting.wanted) = (server, wanted);
                // perhaps nobody has to ask
                self.connecting.known = true;
                self.sign_in();
            }
            1 => {
                self.connecting.known = false;
                if !self.connecting.guest && self.connecting.user.text().trim().is_empty() {
                    self.wrong = "Type the user name you have there.".into();
                    return;
                }
                self.sign_in();
            }
            2 => {
                let c = &self.connecting;
                let (server, folder, letter, again) =
                    (c.server.clone(), c.folder.text().trim().to_string(), c.letter, c.again);
                if folder.is_empty() || folder.contains(['\\', '/']) {
                    self.wrong = "Choose a folder first.".into();
                    return;
                }
                let who = self.who();
                (self.busy, self.tries) = (true, next_try());
                let number = self.tries;
                self.poster.run(move || {
                    let who = who.as_ref().map(|w| (&*w.0, &*w.1));
                    let done = connect::connect(&server, &folder, letter, who, again);
                    Message::Connected(number, done.map(|()| letter))
                });
            }
            _ => {}
        }
    }

    fn signed_in(&mut self, result: std::result::Result<Vec<String>, Refused>) {
        self.busy = false;
        match result {
            Ok(folders) => {
                let c = &mut self.connecting;
                let wanted = c.wanted.clone().or_else(|| (folders.len() == 1).then(|| folders[0].clone()));
                c.folder = Field::new(&wanted.unwrap_or_default());
                c.folders = folders;
                c.letters = connect::free_letters();
                c.letter = c.letters.first().copied().unwrap_or('Z');
                c.step = 2;
                self.first_field();
            }
            // the first try was without a name
            Err(Refused::WhoAreYou | Refused::NoGuests(_)) if self.connecting.step == 0 => {
                self.connecting.step = 1;
                self.connecting.known = false;
                self.first_field();
            }
            Err(Refused::WhoAreYou) if self.connecting.guest => {
                self.wrong = format!("{} doesn’t let guests in. Use a name and a password.", self.connecting.server);
            }
            Err(why) => self.wrong = why.to_string(),
        }
    }

    // ---- sharing ----

    fn choose(&mut self, cx: Context) {
        let ask = Ask {
            title: "Which folder do you want to share?",
            button: "Share",
            start: self.sharing.folder.clone(),
            create: true,
            before: Vec::new(),
            files: None,
        };
        self.hot = None;
        self.folders.ask(cx, Message::Folders, ask, ());
    }

    fn next_sharing(&mut self) {
        let s = &self.sharing;
        let Some(folder) = s.folder.clone() else {
            self.wrong = "Choose a folder first.".into();
            return;
        };
        let (name, user, password) = (s.name.text().trim().to_string(), s.user.text(), s.password.text());
        if s.step == 0 {
            let taken = self.shares.iter().any(|o| o.name.eq_ignore_ascii_case(&name));
            let taken = taken.then_some("You share a folder under this name already.");
            match share::wrong_name(&name).or(taken) {
                Some(wrong) => self.wrong = wrong.into(),
                None => {
                    self.sharing.step = 1;
                    self.first_field();
                }
            }
            return;
        }
        let user = if s.own { own_name() } else { user };
        if !s.own
            && let Some(wrong) = share::wrong_user(&user).or(share::wrong_password(&password))
        {
            self.wrong = wrong.into();
            return;
        }
        // two of them would take the right to open the folder away from each other
        let same = |o: &Shared| o.folder == folder && o.user.eq_ignore_ascii_case(&user);
        if let Some(o) = self.shares.iter().find(|o| same(o)) {
            self.wrong = format!("You share this folder with {user} already, as {}. Take another user name.", o.name);
            return;
        }
        let what = Shared { name, folder, user, ours: !s.own };
        let job = Job::Share {
            what: what.clone(),
            password: if s.own { String::new() } else { password },
            write: s.write,
            sid: if s.own { crate::bin::user().unwrap_or_default() } else { String::new() },
            home: s.public && s.home,
        };
        self.busy = true;
        self.poster.run(move || Message::Shared(share::ask(&[job]).map(|()| what)));
    }

    fn press(&mut self, cx: Context, hit: Hit) {
        if self.busy {
            return;
        }
        match hit {
            Hit::Tab(tab) => {
                self.tab = tab;
                self.first_field();
                if tab == Tab::Now {
                    self.look();
                } else if tab == Tab::Share && self.sharing.step == 0 && self.sharing.folder.is_none() {
                    self.choose(cx);
                }
            }
            Hit::Field(focus) => self.focus = Some(focus),
            Hit::Server(name) => {
                self.connecting.address = Field::new(&name);
                self.wrong.clear();
                self.next_connecting();
            }
            Hit::Guest(guest) => {
                self.connecting.guest = guest;
                self.first_field();
            }
            Hit::ShowPassword => self.show(!self.shown),
            Hit::NewPassword => {
                if let Some(password) = share::new_password() {
                    self.sharing.password = Field::new(&password);
                    self.focus = Some(Focus::Password);
                    self.show(true);
                    self.wrong.clear();
                }
            }
            Hit::Folder(name) => {
                self.connecting.folder = Field::new(&name);
                self.wrong.clear();
            }
            Hit::Letters => {
                let items: Vec<_> =
                    self.connecting.letters.iter().map(|l| Item::new(format!("{l}:"), Message::Letter(*l))).collect();
                self.menu(cx, items);
            }
            Hit::Again => self.connecting.again = !self.connecting.again,
            Hit::Next => {
                self.wrong.clear();
                if self.tab == Tab::Connect { self.next_connecting() } else { self.next_sharing() }
            }
            Hit::Back => {
                let step = if self.tab == Tab::Connect { &mut self.connecting.step } else { &mut self.sharing.step };
                *step = step.saturating_sub(1);
                if self.tab == Tab::Connect && self.connecting.step == 1 && self.connecting.known {
                    self.connecting.step = 0; // nobody was asked for a name
                }
                self.first_field();
            }
            Hit::Open(folder) => {
                self.done = Some(Done::Open(folder));
            }
            Hit::Anew => {
                if self.tab == Tab::Connect {
                    self.begin_connecting()
                } else {
                    self.begin_sharing();
                    self.choose(cx);
                }
                self.first_field();
            }
            Hit::Choose => self.choose(cx),
            Hit::Write(write) => self.sharing.write = write,
            Hit::Own(own) => {
                self.sharing.own = own;
                self.first_field();
            }
            Hit::Home => self.sharing.home = !self.sharing.home,
            Hit::Platform(platform) => self.platform = platform,
            Hit::Copy(text) => {
                shell::copy_text(&text);
                self.notify(cx, "Copied");
            }
            Hit::How(shared) => {
                self.begin_sharing();
                (self.tab, self.sharing.step, self.sharing.done) = (Tab::Share, 2, Some(shared));
                self.first_field();
            }
            Hit::Stop(what) => {
                self.busy = true;
                self.poster.run(move || Message::Stopped(share::ask(&[share::stopping(what)])));
            }
            Hit::Disconnect(letter) => {
                self.busy = true;
                self.poster.run(move || Message::Stopped(connect::disconnect(letter)));
            }
            Hit::Author => shell::open(update::AUTHOR),
            Hit::Close => self.done = Some(Done::Close),
        }
        cx.redraw();
    }

    fn menu(&self, cx: Context, items: Vec<Item<Message>>) {
        let poster = cx.poster.clone();
        cx.later(move |hwnd| {
            if let Some(message) = window::menu(hwnd, items) {
                poster.post(message);
            }
        });
    }

    fn notify(&mut self, cx: Context, words: &str) {
        self.notice = Some(words.into());
        cx.timer(NOTICE, 2500);
        cx.redraw();
    }

    fn receive(&mut self, cx: Context, message: Message) {
        match message {
            Message::Found(found) => self.connecting.found = Some(found),
            Message::SignedIn(number, result) if number == self.tries => self.signed_in(result),
            Message::Connected(number, result) if number == self.tries => {
                self.busy = false;
                match result {
                    Ok(_) => {
                        self.connecting.step = 3;
                        self.connecting.password = secret();
                        self.first_field();
                        self.look();
                    }
                    Err(why) => self.wrong = why.to_string(),
                }
            }
            Message::SignedIn(..) | Message::Connected(..) => return,
            Message::Folders(message) => {
                self.folders.receive(message, cx, Message::Folders);
                return;
            }
            Message::Letter(letter) => self.connecting.letter = letter,
            Message::Shared(result) => {
                self.busy = false;
                match result {
                    Ok(what) => {
                        (self.sharing.step, self.sharing.done) = (2, Some(what));
                        self.first_field();
                        self.look();
                    }
                    Err(why) => self.wrong = why,
                }
            }
            Message::Stopped(result) => {
                self.busy = false;
                self.wrong = result.err().unwrap_or_default();
                self.look();
            }
            Message::Now(shares, connections) => (self.shares, self.connections) = (shares, connections),
            Message::Public(public, off) => (self.sharing.public, self.sharing.off) = (public, off),
            Message::Edit(code) => {
                if let Some(field) = self.field() {
                    field.edit(code);
                }
            }
        }
        cx.redraw();
    }

    fn key(&mut self, cx: Context, key: Key) {
        match key.code {
            VK_TAB if key.ctrl => {
                let tabs = [Tab::Connect, Tab::Share, Tab::Now];
                let at = tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
                return self.press(cx, Hit::Tab(tabs[(at + if key.shift { 2 } else { 1 }) % 3]));
            }
            VK_TAB => {
                // first through the fields, then through everything that can be pressed
                let fields = self.fields();
                let at = self.focus.and_then(|f| fields.iter().position(|o| *o == f));
                let to = at.and_then(|at| if key.shift { at.checked_sub(1) } else { Some(at + 1) });
                match to.and_then(|to| fields.get(to)) {
                    Some(next) => {
                        self.focus = Some(*next);
                        self.field_of(*next).select_all();
                    }
                    None => {
                        self.focus = None;
                        self.hot = page::next_spot(&self.spots, self.hot.as_ref(), key.shift);
                        if let Some(Hit::Field(focus)) = self.hot {
                            self.focus = Some(focus);
                        }
                    }
                }
            }
            VK_ESCAPE if self.busy => {
                // whatever comes later isn't waited for. Windows' own question can't be taken back like this
                if self.tab == Tab::Connect {
                    (self.busy, self.tries) = (false, next_try());
                }
            }
            VK_ESCAPE => self.done = Some(Done::Close),
            VK_RETURN if self.focus.is_some() => self.press(cx, Hit::Next),
            VK_RETURN | VK_SPACE if self.focus.is_none() => {
                let hit = self.hot.clone();
                return self.press(cx, hit.unwrap_or(Hit::Next));
            }
            VK_UP | VK_DOWN if self.choosing() => self.other_folder(if key.code == VK_UP { -1 } else { 1 }),
            _ => {
                if !self.busy
                    && let Some(field) = self.field()
                    && field.key(&key) == Edited::Text
                {
                    self.wrong.clear();
                }
            }
        }
        cx.redraw();
    }
}

impl Network {
    pub fn draw(&mut self, c: &Canvas) -> Result<()> {
        self.notice_area = c.notice_box();
        self.paint(c)?;
        self.folders.draw(c)?;
        match &self.notice {
            Some(words) => c.notice(words),
            None => Ok(()),
        }
    }

    pub fn event(&mut self, event: Event<Message>, cx: &Cx<Message>) {
        let event = match self.folders.event(event, cx, Message::Folders) {
            Step::App(event) => event,
            Step::Taken => return,
            Step::Chosen(folder, ()) => return self.chosen(folder),
        };
        match event {
            Event::Message(message) => self.receive(cx, message),
            Event::Key(key) => self.key(cx, key),
            Event::Char(c) => {
                if !self.busy && self.field().is_some_and(|f| f.typed(c)) {
                    self.wrong.clear();
                    cx.redraw();
                }
            }
            Event::Move(x, y) => {
                if self.field().is_some_and(|f| f.drag(x)) {
                    return cx.redraw();
                }
                let hot = page::hit(&self.spots, x, y);
                if hot != self.hot {
                    self.hot = hot;
                    cx.redraw();
                }
            }
            Event::Wheel { by, .. } if self.choosing() => {
                self.other_folder(if by > 0.0 { -1 } else { 1 });
                cx.redraw();
            }
            Event::Leave => {
                self.hot = None;
                cx.redraw();
            }
            Event::Down { button: Button::Left, x, y, double } => {
                if self.notice.is_some() && inside(&self.notice_area, x, y) {
                    return;
                }
                let Some(hit) = page::hit(&self.spots, x, y) else { return };
                let field = matches!(hit, Hit::Field(_));
                self.press(cx, hit);
                if field && let Some(field) = self.field() {
                    let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                    field.press(x, double, shift);
                    cx.capture();
                }
            }
            // a step back, and from the first one to the files
            Event::Down { button: Button::Back, .. } => {
                let step = match self.tab {
                    Tab::Connect => self.connecting.step,
                    Tab::Share => self.sharing.step,
                    Tab::Now => 0,
                };
                self.press(cx, if step == 1 || self.choosing() { Hit::Back } else { Hit::Close });
            }
            Event::Up { button: Button::Left, .. } => {
                if self.field().is_some_and(Field::let_go) {
                    cx.release();
                    cx.redraw();
                }
            }
            Event::Lost => {
                if let Some(field) = self.field() {
                    field.let_go();
                }
            }
            Event::Up { button: Button::Right, x, y } => {
                if let Some(Hit::Field(focus)) = page::hit(&self.spots, x, y) {
                    self.focus = Some(focus);
                    let items = self.field_of(focus).menu(Message::Edit);
                    self.menu(cx, items);
                }
            }
            Event::Dropped(files) => {
                if let Some(folder) = files.into_iter().find(|f| f.is_dir())
                    && !self.busy
                {
                    self.folders.close();
                    self.begin_sharing();
                    self.tab = Tab::Share;
                    self.chosen(folder);
                    cx.redraw();
                }
            }
            Event::Timer(NOTICE) => {
                cx.stop_timer(NOTICE);
                self.notice = None;
                cx.redraw();
            }
            _ => {}
        }
    }

    pub fn draggable(&self, x: f32, y: f32) -> bool {
        page::hit(&self.spots, x, y).is_none()
    }
}
