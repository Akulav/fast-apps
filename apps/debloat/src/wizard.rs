//! Step by step: asks what the user does with this PC, and turns off or removes what belongs to none of it. It asks only
//! about what is there and still on. An answer is never given for the user, one that is left open changes nothing, and
//! before anything happens a page says all of it.

use std::collections::HashMap;

use fast_common::canvas::{Align, CARD, CONTROL, Canvas, rect};
use fast_common::page::Page;
use fast_common::theme::Tint;
use fast_common::{apps, defaults, explorer, notepad, settings, text};
use windows::core::Result;

use crate::classic::Classic;
use crate::{Hit, Lock, Row, Subject, carry_out, store, winget};

/// Something people do with a PC, and the switches of `tweaks.rs` that nobody else needs.
struct Use {
    asks: &'static str,
    what: &'static str,
    off: &'static [&'static str],
}

const fn ask(asks: &'static str, what: &'static str, off: &'static [&'static str]) -> Use {
    Use { asks, what, off }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Uses(&'static [Use]),
    /// The apps that came with Windows, as many as there are.
    Apps,
    /// Ours in place of Windows' own.
    Ours,
    Programs,
}

impl PartialEq for Use {
    fn eq(&self, other: &Use) -> bool {
        self.asks == other.asks
    }
}

struct Topic {
    name: &'static str,
    what: &'static str,
    symbol: &'static str,
    tint: Tint,
    kind: Kind,
}

const fn topic(name: &'static str, what: &'static str, symbol: &'static str, tint: Tint, kind: Kind) -> Topic {
    Topic { name, what, symbol, tint, kind }
}

const TOPICS: &[Topic] = &[
    topic(
        "Printing and scanning",
        "Printers, scanners and fax",
        "\u{E749}",
        Tint::Grey,
        Kind::Uses(&[
            ask("Do you print?", "Also counts: saving something as a PDF with “Print”.", &["printing"]),
            ask("Do you scan, or use an older camera?", "A scanner, or a camera on a cable.", &["scanners"]),
            ask("Do you send faxes?", "With a modem in this PC.", &["fax"]),
        ]),
    ),
    topic(
        "Wireless",
        "Wi-Fi, Bluetooth and mobile data",
        "\u{E701}",
        Tint::Blue,
        Kind::Uses(&[
            ask("Do you use Wi-Fi?", "Without it only a cable brings the internet.", &["wifi", "wifi-button"]),
            ask("Do you use Bluetooth?", "Headphones, mice, keyboards, game controllers.", &["bluetooth"]),
            ask(
                "Do you show your screen on a TV without a cable?",
                "Miracast, and the other way round.",
                &["wireless-screens"],
            ),
            ask("Do you share this PC’s internet with your phone?", "The mobile hotspot.", &["hotspot"]),
            ask("Is there a SIM card in this PC?", "For internet on the way.", &["mobile-data"]),
            ask("Do you pay by holding a card to this PC?", "Near field communication.", &["touch-payment"]),
        ]),
    ),
    topic(
        "Parts of this PC",
        "Fingerprint, cards and sensors",
        "\u{E928}",
        Tint::Violet,
        Kind::Uses(&[
            ask("Do you sign in with your finger or your face?", "Windows Hello.", &["fingerprint"]),
            ask("Do you use a smart card?", "An identity card or one from work, in a reader.", &["smart-cards"]),
            ask(
                "Does the screen turn or dim by itself?",
                "That takes sensors, as in tablets and some laptops.",
                &["sensors"],
            ),
            ask("May apps know where you are?", "Maps, the weather and finding a lost PC.", &["location"]),
            ask("Do you make phone calls with this PC?", "Through a phone that is connected to it.", &["phone-calls"]),
            ask("Do you have a Windows headset for virtual reality?", "Microsoft has ended them.", &["headsets"]),
        ]),
    ),
    topic(
        "Other PCs",
        "Sharing, and working from far away",
        "\u{E968}",
        Tint::Teal,
        Kind::Uses(&[
            ask(
                "Do other PCs open folders on this one?",
                "Folders or printers you share at home or at work.",
                &["sharing"],
            ),
            ask(
                "Do you look for other PCs, TVs or disks in the network?",
                "They show up in Explorer by themselves.",
                &["discovery", "network-map", "asking-names"],
            ),
            ask("Do you play music or films from this PC on a TV?", "Over the network.", &["media-sharing"]),
            ask("Do you work on this PC from another one?", "With Remote Desktop.", &["remote-desktop"]),
            ask(
                "Does somebody help you from far away, or look after this PC?",
                "Remote assistance, and commands from an administrator.",
                &["remote-help", "remote-commands", "remote-registry"],
            ),
            ask(
                "Did you set up a VPN in Windows’ settings?",
                "Apps of a VPN company mostly bring their own.",
                &["windows-vpn"],
            ),
            ask(
                "Do you use disks of a server as if they were in this PC?",
                "iSCSI, mostly at work.",
                &["network-disks"],
            ),
            ask(
                "Is this PC from a company or a school?",
                "Parts that only their networks use.",
                &[
                    "virtual-apps",
                    "roaming-settings",
                    "work-folders",
                    "shared-downloads",
                    "offline-files",
                    "single-app",
                ],
            ),
        ]),
    ),
    topic(
        "Games",
        "Xbox, and recording",
        "\u{E7FC}",
        Tint::Green,
        Kind::Uses(&[
            ask(
                "Do you play games from the Microsoft Store or Game Pass?",
                "They sign in with Xbox and save games there. Steam and others don’t need it.",
                &["xbox"],
            ),
            ask(
                "Do you have an Xbox controller or headset?",
                "For their special buttons and updates.",
                &["xbox-devices", "xbox-button"],
            ),
            ask("Should Windows record what you play?", "In the background, to save the last minutes.", &["recording"]),
        ]),
    ),
    topic(
        "News and AI",
        "Widgets, Copilot and the web",
        "\u{E99A}",
        Tint::Sky,
        Kind::Uses(&[
            ask("Do you use Copilot?", "Microsoft’s AI assistant.", &["copilot-button", "edge-sidebar"]),
            ask(
                "May Windows remember what was on your screen?",
                "Recall, and Click to Do. Only some PCs have them.",
                &["recall", "click-to-do"],
            ),
            ask("Do you read the news in Windows’ widgets?", "The board with weather and news.", &["widgets"]),
            ask("Do you search the web from the Start menu?", "With Bing.", &["web-in-search"]),
            ask(
                "Do you dictate to Windows?",
                "Speech recognition over the internet, and its voices.",
                &["speech", "speech-models"],
            ),
            ask(
                "Do you use Windows’ maps without internet?",
                "Maps that are kept on the PC.",
                &["offline-maps", "maps-tasks"],
            ),
        ]),
    ),
    topic(
        "Ads and privacy",
        "What Windows shows you, and tells Microsoft",
        "\u{E72E}",
        Tint::Orange,
        Kind::Uses(&[
            ask(
                "Do you want tips, offers and suggestions?",
                "In the Start menu, in Explorer, in the settings and on the lock screen.",
                &[
                    "apps-by-themselves",
                    "start-suggestions",
                    "tips",
                    "settings-suggestions",
                    "finish-setup",
                    "lock-screen-facts",
                    "explorer-ads",
                ],
            ),
            ask("Should ads fit what you do?", "With a number that apps know you by.", &["advertising-id", "tailored"]),
            ask(
                "Do you want to send Microsoft more than it needs?",
                "How you use Windows, what you type, which programs you have.",
                &[
                    "diagnostics",
                    "typing",
                    "feedback",
                    "programme-tasks",
                    "inventory",
                    "more-reports",
                    "telemetry-service",
                ],
            ),
            ask(
                "Should Microsoft hear of programs that crash?",
                "Sometimes that helps to repair them.",
                &["error-reports", "error-service"],
            ),
            ask(
                "Do you copy here and paste on another device?",
                "The clipboard, and the history of what you did.",
                &["shared-clipboard", "activity"],
            ),
            ask("Should Edge start before you open it?", "And stay when it is closed.", &["edge-background"]),
            ask("Should this PC send updates of Windows to others?", "With your internet.", &["sharing-updates"]),
        ]),
    ),
    topic("Apps of Windows", "Those that came with it", "\u{E71D}", Tint::Pink, Kind::Apps),
    topic("Fast Apps", "In place of Windows’ own", "\u{E945}", Tint::Red, Kind::Ours),
    topic("Your programs", "Getting and updating them", "\u{E896}", Tint::Blue, Kind::Programs),
];

/// An app of ours, and what Windows has for the same.
pub struct Ours {
    app: apps::App,
    theirs: &'static str,
    /// Apps from the store: the family and the name.
    families: &'static [(&'static str, &'static str)],
    classic: Option<Classic>,
}

const OURS: [Ours; 3] = [
    Ours {
        app: apps::NOTEPAD,
        theirs: "Notepad",
        families: &[("Microsoft.WindowsNotepad_8wekyb3d8bbwe", "Notepad")],
        classic: Some(Classic::Notepad),
    },
    Ours {
        app: apps::PHOTOS,
        theirs: "Photos",
        families: &[("Microsoft.Windows.Photos_8wekyb3d8bbwe", "Photos")],
        classic: None,
    },
    Ours {
        app: apps::VIDEOS,
        theirs: "Media Player",
        families: &[
            ("Microsoft.ZuneMusic_8wekyb3d8bbwe", "Media Player"),
            ("Microsoft.ZuneVideo_8wekyb3d8bbwe", "Films & TV"),
        ],
        classic: Some(Classic::Player),
    },
];

/// How far ours has taken the place of Windows' own. Asking takes a moment.
#[derive(Clone, Copy, Default)]
struct Place {
    /// Ours is installed.
    here: bool,
    /// It opens what Windows' own did.
    ours: bool,
    /// Windows' own is still there.
    theirs: bool,
}

impl Ours {
    fn classic(&self) -> Option<Classic> {
        self.classic.filter(|c| c.is_there())
    }

    fn look(&self) -> Place {
        let here = self.app.path().is_some();
        let default = || match self.app.exe == apps::NOTEPAD.exe {
            true => notepad::replaced(),
            false => defaults::elsewhere(&self.app).is_empty(),
        };
        Place {
            here,
            ours: here && default(),
            theirs: here && (self.classic().is_some() || self.families.iter().any(|f| store::package(f.0).is_some())),
        }
    }

    /// Puts ours in the place of Windows' own, and takes that away if it is wanted. Says how it went.
    fn take(&self, alone: bool) -> Vec<(bool, String)> {
        let (name, mut told) = (self.app.name, Vec::new());
        let Some(program) = self.app.path() else { return vec![(false, format!("{name} is not installed."))] };
        if alone {
            for (family, shown) in self.families.iter().filter(|f| store::package(f.0).is_some()) {
                told.push(match store::remove_package(family) {
                    Ok(()) => {
                        store::write_down(family, shown);
                        (true, format!("Windows’ {shown} is removed."))
                    }
                    Err(why) => (false, format!("Windows’ {shown} stayed: {why}")),
                });
            }
            if let Some(classic) = self.classic() {
                told.push(match classic.remove() {
                    Ok(()) => (true, format!("{} is removed.", classic.name())),
                    Err(why) => (false, format!("{}: {why}", classic.name())),
                });
            }
        }
        if self.app.exe == apps::NOTEPAD.exe {
            notepad::replace(&program);
        }
        defaults::take(&self.app); // what nothing opens by now
        let open = defaults::elsewhere(&self.app);
        told.push(match &open[..] {
            [] => (true, format!("{name} is the default.")),
            some => {
                defaults::open_page(&self.app);
                let types = some.iter().map(|t| format!(".{t}")).collect::<Vec<_>>().join(", ");
                let words = "Windows lets only you choose these, and its page is open now";
                (false, format!("{name} opens everything but {types}. {words}."))
            }
        });
        told
    }
}

/// The parts of Windows that one switch of ours stands in for.
const PLACES: [(apps::App, &str, &str); 4] = [
    (apps::FILES, "Should Fast Files open folders?", "In place of Explorer, and with Win+E."),
    (apps::START, "Should the Windows key open Fast Start?", "In place of Windows’ Start menu."),
    (apps::TASKBAR, "Do you want Fast Taskbar?", "It lies where Windows’ own one is."),
    (apps::SETTINGS, "Should Win+I open Fast Settings?", "In place of Windows’ settings."),
];

/// Its switch, for all but Fast Files.
fn switch_of(app: &apps::App) -> Option<&'static settings::Setting> {
    let all = [
        (apps::START, &settings::START_ON),
        (apps::TASKBAR, &settings::TASKBAR_ON),
        (apps::SETTINGS, &settings::SETTINGS_INSTEAD),
    ];
    all.into_iter().find(|a| a.0.exe == app.exe).map(|a| a.1)
}

fn stands_in(app: &apps::App) -> bool {
    switch_of(app).map_or_else(explorer::replaced, |s| s.on())
}

fn stand_in(app: &apps::App) -> (bool, String) {
    let Some(program) = app.path() else { return (false, format!("{} is not installed.", app.name)) };
    match switch_of(app) {
        Some(switch) => {
            switch.set(1);
            app.start(["--follow"]);
        }
        None => explorer::replace(&program),
    }
    (stands_in(app), format!("{} is in the place of Windows’ own.", app.name))
}

/// What has to be looked up besides the two lists.
pub struct Facts {
    ours: [Place; OURS.len()],
    places: [bool; PLACES.len()],
    winget: bool,
}

pub fn look() -> Facts {
    Facts {
        ours: std::array::from_fn(|i| OURS[i].look()),
        places: std::array::from_fn(|i| PLACES[i].0.path().is_some() && !stands_in(&PLACES[i].0)),
        winget: winget::is_there(),
    }
}

/// What an answer does.
#[derive(Clone)]
enum Does {
    Off(Vec<Subject>),
    /// Apps and programs that go.
    Away(Subject),
    Ours(usize),
    Place(usize),
    Winget,
    Update,
}

const YES_NO: &[&str] = &["Yes", "No"];

struct Question {
    topic: usize,
    title: String,
    words: String,
    choices: &'static [&'static str],
    does: Does,
    /// What goes with it, for the page before it happens.
    names: Vec<String>,
    /// It is in use right now: nobody is asked.
    used: bool,
}

impl Question {
    /// Does this answer change anything?
    fn acts(&self, answer: usize) -> bool {
        match self.does {
            Does::Off(_) | Does::Away(_) | Does::Ours(_) => answer > 0,
            _ => answer == 0,
        }
    }
}

/// What happened, and if that is all that was wanted.
pub type Told = Vec<(bool, String)>;

#[derive(Clone, Copy, PartialEq, Default)]
enum At {
    #[default]
    Begin,
    /// One of the topics that have questions.
    Topic(usize),
    Check,
    Done,
}

#[derive(Default)]
pub struct Wizard {
    facts: Option<Facts>,
    questions: Vec<Question>,
    /// How many were left out, because all they are about is off already or not there.
    left_out: usize,
    ready: bool,
    /// By the question's title: the lists are read again now and then.
    answers: HashMap<String, usize>,
    at: At,
    told: Told,
}

/// The first part of what a line says is how things are here, and the rest is the same everywhere.
fn now(row: &Row) -> Option<&str> {
    let Subject::Tweak(tweak) = row.subject else { return None };
    row.why.strip_suffix(tweak.what).map(str::trim).filter(|n| !n.is_empty())
}

fn of_use(topic: usize, one: &Use, rows: &[Row]) -> Option<Question> {
    let of = |id: &&str| rows.iter().find(|r| matches!(r.subject, Subject::Tweak(t) if t.id == *id));
    let open: Vec<&Row> = one.off.iter().filter_map(of).filter(|r| r.lock != Lock::Done).collect();
    let free: Vec<&Row> = open.iter().copied().filter(|r| r.lock == Lock::Free).collect();
    let first = open.first()?;
    let words = [Some(one.what), now(first)].into_iter().flatten().collect::<Vec<_>>().join(" ");
    Some(Question {
        topic,
        title: one.asks.into(),
        words,
        choices: YES_NO,
        does: Does::Off(free.iter().map(|r| r.subject.clone()).collect()),
        names: free.iter().map(|r| r.name.clone()).collect(),
        used: free.is_empty(),
    })
}

fn of_apps(topic: usize, rows: &[Row]) -> Vec<Question> {
    let ours = |family: &str| OURS.iter().any(|o| o.app.path().is_some() && o.families.iter().any(|f| f.0 == family));
    let asked = |row: &&Row| match &row.subject {
        Subject::App(app) => (app.group == store::MICROSOFT || app.advised) && !ours(&app.family),
        Subject::Whole(found) => found.installed && found.obstacle.is_none(),
        _ => false,
    };
    let question = |row: &Row| Question {
        topic,
        title: format!("Do you use {}?", row.name),
        words: row.why.clone(),
        choices: YES_NO,
        does: Does::Away(row.subject.clone()),
        names: vec![row.name.clone()],
        used: false,
    };
    rows.iter().filter(asked).map(question).collect()
}

fn of_ours(topic: usize, facts: &Facts) -> Vec<Question> {
    let mut all = Vec::new();
    for (at, (ours, place)) in OURS.iter().zip(facts.ours).enumerate() {
        if !place.here || place.ours && !place.theirs {
            continue;
        }
        let (name, theirs) = (ours.app.name, ours.theirs);
        let more = match ours.app.exe == apps::NOTEPAD.exe {
            true => " Programs that start notepad.exe by its full address no longer find it then.",
            false => "",
        };
        let only = match place.theirs {
            true => format!(" “Only ours” also removes Windows’ {theirs}.{more}"),
            false => String::new(),
        };
        all.push(Question {
            topic,
            title: format!("{name}, or Windows’ {theirs}?"),
            words: format!("“Ours” makes {name} the default.{only}"),
            choices: if place.theirs { &["Windows’", "Ours", "Only ours"] } else { &["Windows’", "Ours"] },
            does: Does::Ours(at),
            names: vec![name.into()],
            used: false,
        });
    }
    for (at, (app, asks, what)) in PLACES.iter().enumerate().filter(|p| facts.places[p.0]) {
        all.push(Question {
            topic,
            title: (*asks).into(),
            words: format!("{what} A switch turns it off again."),
            choices: YES_NO,
            does: Does::Place(at),
            names: vec![app.name.into()],
            used: false,
        });
    }
    all
}

fn of_programs(topic: usize, facts: &Facts) -> Vec<Question> {
    let question = |title: &str, words: &str, does, name: &str| Question {
        topic,
        title: title.into(),
        words: words.into(),
        choices: YES_NO,
        does,
        names: vec![name.into()],
        used: false,
    };
    let get = question(
        "Install winget?",
        "Microsoft’s own tool that installs and updates programs. This Windows has none. It comes from Microsoft, and you \
         see it happen in a window.",
        Does::Winget,
        "winget",
    );
    let update = question(
        "Update all your programs now?",
        "winget looks for new versions of what is installed and gets them. That runs in a window of its own, and some \
         programs ask for permission.",
        Does::Update,
        "All programs",
    );
    [(!facts.winget).then_some(get), Some(update)].into_iter().flatten().collect()
}

impl Wizard {
    pub fn learn(&mut self, facts: Facts) {
        self.facts = Some(facts);
        self.ready = false;
    }

    /// Puts the questions together, as soon as everything is known.
    pub fn prepare(&mut self, windows: Option<&[Row]>, apps: Option<&[Row]>) {
        let (Some(facts), Some(windows), Some(apps)) = (&self.facts, windows, apps) else { return };
        if self.at == At::Check && self.ready {
            return; // nothing changes under somebody's eyes there
        }
        self.questions = (TOPICS.iter().enumerate())
            .flat_map(|(at, topic)| match topic.kind {
                Kind::Uses(all) => all.iter().filter_map(|one| of_use(at, one, windows)).collect(),
                Kind::Apps => of_apps(at, apps),
                Kind::Ours => of_ours(at, facts),
                Kind::Programs => of_programs(at, facts),
            })
            .collect();
        let uses = TOPICS.iter().enumerate().filter(|t| matches!(t.1.kind, Kind::Uses(_)));
        self.left_out = uses
            .map(|(at, t)| {
                let Kind::Uses(all) = t.kind else { return 0 };
                all.len() - self.of(at).count()
            })
            .sum();
        self.ready = true;
    }

    fn of(&self, topic: usize) -> impl Iterator<Item = (usize, &Question)> {
        self.questions.iter().enumerate().filter(move |q| q.1.topic == topic)
    }

    /// The topics in which something is asked.
    fn topics(&self) -> Vec<usize> {
        (0..TOPICS.len()).filter(|t| self.of(*t).next().is_some()).collect()
    }

    fn answer(&self, question: &Question) -> Option<usize> {
        self.answers.get(&question.title).copied().filter(|a| *a < question.choices.len() && !question.used)
    }

    /// What is to happen: the question, and its answer.
    fn wanted(&self) -> Vec<(&Question, usize)> {
        let acts = |q| self.answer(q).filter(|a| Question::acts(q, *a)).map(|a| (q, a));
        self.questions.iter().filter_map(acts).collect()
    }

    /// Is there a page to go back to?
    pub fn can_go_back(&self) -> bool {
        self.at != At::Begin
    }

    pub fn back(&mut self) {
        let topics = self.topics();
        self.at = match self.at {
            At::Topic(at) => topics.iter().rev().find(|t| **t < at).map_or(At::Begin, |t| At::Topic(*t)),
            At::Check => topics.last().map_or(At::Begin, |t| At::Topic(*t)),
            At::Begin | At::Done => At::Begin,
        };
    }

    pub fn next(&mut self) {
        let topics = self.topics();
        let after = |at: Option<usize>| topics.iter().find(|t| at.is_none_or(|a| **t > a)).map(|t| At::Topic(*t));
        self.at = match self.at {
            At::Begin => after(None).unwrap_or(At::Begin),
            At::Topic(at) => after(Some(at)).unwrap_or(At::Check),
            At::Check => At::Check,
            At::Done => At::Begin,
        };
    }

    pub fn open(&mut self, topic: usize) {
        self.at = At::Topic(topic);
    }

    /// A second click on the same answer takes it back.
    pub fn say(&mut self, question: usize, answer: usize) {
        let Some(question) = self.questions.get(question).filter(|q| !q.used) else { return };
        if self.answers.get(&question.title) == Some(&answer) {
            self.answers.remove(&question.title);
        } else {
            self.answers.insert(question.title.clone(), answer);
        }
    }

    /// What to do in the background, if something is to be done.
    pub fn work(&self, window: isize) -> Option<impl FnOnce() -> Told + Send + 'static> {
        let all: Vec<(Does, usize)> = self.wanted().into_iter().map(|(q, a)| (q.does.clone(), a)).collect();
        (!all.is_empty()).then_some(move || carry(window, all))
    }

    pub fn finished(&mut self, told: Told) {
        self.told = told;
        self.answers.clear();
        self.at = At::Done;
        self.ready = false;
    }

    // ---- drawing ----

    pub fn paint(&self, c: &Canvas, p: &mut Page<Hit>, busy: bool) -> Result<()> {
        if busy {
            p.title("Step by step")?;
            return p.card(
                "Working…",
                "Windows may ask for permission. Removing parts of Windows takes a few minutes: leave this window open.",
                0.0,
            )
            .map(drop);
        }
        match self.at {
            At::Begin => p.scrolled("steps", |p| self.paint_begin(c, p)),
            At::Topic(at) => self.paint_topic(c, p, at),
            At::Check => self.paint_check(c, p),
            At::Done => p.scrolled("steps done", |p| self.paint_done(p)),
        }
    }

    fn paint_begin(&self, c: &Canvas, p: &mut Page<Hit>) -> Result<()> {
        p.title("Step by step")?;
        let what = "A few simple questions: do you print, do you use Bluetooth? What you don’t use is turned off, and what \
                    runs for it no longer does. What you leave open stays as it is. Before anything happens, you see all of it.";
        if !self.ready {
            return p.card("What do you do with this PC?", &format!("{what} Looking…"), 0.0).map(drop);
        }
        p.card_buttons("What do you do with this PC?", what, &[("Start", true, Hit::Next)])?;
        let (d, t) = (c.dpi, c.theme);
        p.y += 6.0 * d;
        let (gap, high) = (8.0 * d, 60.0 * d);
        let columns = if p.right - p.left > 560.0 * d { 2 } else { 1 };
        let wide = (p.right - p.left - gap * (columns - 1) as f32) / columns as f32;
        let topics = self.topics();
        for (place, at) in topics.iter().enumerate() {
            let topic = &TOPICS[*at];
            let (column, line) = (place % columns, place / columns);
            let (left, top) = (p.left + column as f32 * (wide + gap), p.y + line as f32 * (high + gap));
            let area = rect(left.round(), top.round(), (left + wide).round(), (top + high).round());
            let hit = Hit::Topic(*at);
            c.card(area, CARD);
            c.round_box(area, CARD, t.text, 0.04 * c.fade(("topic", at), area, p.is_hot(&hit)));
            p.ring(area, CARD, &hit);
            let badge = rect(area.left + 14.0 * d, area.top + 14.0 * d, area.left + 46.0 * d, area.top + 46.0 * d);
            c.badge(topic.symbol, badge, topic.tint)?;
            let words = rect(badge.right + 12.0 * d, area.top + 10.0 * d, area.right - 40.0 * d, area.top + 32.0 * d);
            c.line_in(topic.name, words, 14.0, true, Align::Left, t.text)?;
            let below = rect(words.left, area.top + 31.0 * d, words.right, area.top + 50.0 * d);
            c.line_in(topic.what, below, 12.0, false, Align::Left, t.dim)?;
            let end = rect(area.right - 44.0 * d, area.top, area.right - 14.0 * d, area.bottom);
            let (all, answered) = (self.of(*at).count(), self.of(*at).filter(|q| self.answer(q.1).is_some()).count());
            if answered == all {
                c.symbol("\u{E73E}", end, 14.0, t.good)?;
            } else {
                let count = if answered > 0 { format!("{answered}/{all}") } else { all.to_string() };
                c.line_in(&count, end, 12.0, true, Align::Right, t.dim)?;
            }
            p.spots.push((area, hit));
        }
        p.y += topics.len().div_ceil(columns) as f32 * (high + gap);
        if self.left_out > 0 {
            let words = "They are about things that are off already, or that this Windows doesn’t have. The list \
                         under “Windows” shows all of them.";
            p.card(&format!("{} left out", text::plural(self.left_out as u64, "question")), words, 0.0)?;
        }
        Ok(())
    }

    /// The name of a page, how far it is, and the button to go on. They stay while the questions are scrolled.
    fn paint_head(&self, c: &Canvas, p: &mut Page<Hit>, name: &str, step: usize, go: (&str, Hit)) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let y = p.y;
        p.title(name)?;
        let steps = self.topics().len() + 1;
        let wide = p.button_width(go.0)?.max(104.0 * d);
        let left = p.right - wide;
        p.button_of(wide, go.0, left, y - 4.0 * d, true, go.1)?;
        let count = rect(left - 130.0 * d, y - 4.0 * d, left - 14.0 * d, y + 30.0 * d);
        c.line_in(&format!("{step} of {steps}"), count, 12.0, false, Align::Right, t.dim)?;
        let bar = rect(p.left, p.y + 2.0 * d, p.right, p.y + 6.0 * d);
        p.bar(bar, step as f32 / steps as f32, t.accent);
        p.y += 20.0 * d;
        Ok(())
    }

    fn paint_topic(&self, c: &Canvas, p: &mut Page<Hit>, at: usize) -> Result<()> {
        let step = self.topics().iter().position(|t| *t == at).unwrap_or(0) + 1;
        self.paint_head(c, p, TOPICS[at].name, step, ("Next", Hit::Next))?;
        p.scrolled(("topic", at), |p| {
            for (number, question) in self.of(at) {
                if question.used {
                    let words = format!("{} It is in use right now, so it stays on.", question.words);
                    p.card(&question.title, &words, 0.0)?;
                    continue;
                }
                let answer = self.answer(question);
                let choice = |(i, name): (usize, &&'static str)| (*name, answer == Some(i), Hit::Answer(number, i));
                let choices: Vec<_> = question.choices.iter().enumerate().map(choice).collect();
                p.choice(&question.title, &question.words, &choices)?;
            }
            Ok(())
        })
    }

    fn paint_check(&self, c: &Canvas, p: &mut Page<Hit>) -> Result<()> {
        let wanted = self.wanted();
        let go = if wanted.is_empty() { ("Back", Hit::Back) } else { ("Do all of this", Hit::Carry) };
        self.paint_head(c, p, "This will happen", self.topics().len() + 1, go)?;
        p.scrolled("check", |p| {
            if wanted.is_empty() {
                return p
                    .card("Nothing", "You use all of it, or left the questions open. Nothing is changed.", 0.0)
                    .map(drop);
            }
            let names = |which: &dyn Fn(&Question, usize) -> bool| -> Vec<String> {
                let of = wanted.iter().filter(|(q, a)| which(q, *a));
                of.flat_map(|(q, _)| q.names.iter().cloned()).collect()
            };
            let off = names(&|q, _| matches!(q.does, Does::Off(_)));
            let away = names(&|q, _| matches!(q.does, Does::Away(_)));
            let ours = names(&|q, _| matches!(q.does, Does::Ours(_) | Does::Place(_)));
            let theirs: Vec<String> = wanted
                .iter()
                .filter_map(|(q, a)| match q.does {
                    Does::Ours(at) if *a == 2 => Some(format!("Windows’ {}", OURS[at].theirs)),
                    _ => None,
                })
                .collect();
            let gone = [away, theirs].concat();
            let cards = [
                (
                    format!("{} turned off", text::plural(off.len() as u64, "thing")),
                    off,
                    "All of it can be put back, one by one or together.",
                ),
                (
                    format!("{} removed", text::plural(gone.len() as u64, "app")),
                    gone,
                    "What an app kept on this PC goes with it. “Put back” gets the app again.",
                ),
                (
                    "In the place of Windows’ own".into(),
                    ours,
                    "Where Windows lets only you choose, its page opens afterwards.",
                ),
                (
                    "Installed".into(),
                    names(&|q, _| matches!(q.does, Does::Winget)),
                    "From Microsoft, in a window of its own.",
                ),
                (
                    "Updated".into(),
                    names(&|q, _| matches!(q.does, Does::Update)),
                    "With winget, in a window of its own.",
                ),
            ];
            for (title, names, words) in cards.iter().filter(|card| !card.1.is_empty()) {
                p.card(title, &format!("{}.\n{words}", names.join(", ")), 0.0)?;
            }
            Ok(())
        })
    }

    fn paint_done(&self, p: &mut Page<Hit>) -> Result<()> {
        let (d, t) = (p.canvas.dpi, p.canvas.theme);
        let y = p.y;
        p.title("Done")?;
        let wide = p.button_width("To the questions")?;
        p.button("To the questions", p.right - wide, y - 4.0 * d, false, Hit::Back)?;
        for (fine, words) in &self.told {
            let width = p.right - p.left - 64.0 * d;
            let high = p.canvas.measure_height(words, 13.0, width)?.max(20.0 * d) + 22.0 * d;
            let area = rect(p.left, p.y, p.right, (p.y + high).round());
            p.canvas.card(area, CONTROL);
            let (symbol, ink) = if *fine { ("\u{E73E}", t.good) } else { ("\u{E946}", t.dim) };
            p.canvas.symbol(
                symbol,
                rect(area.left + 12.0 * d, area.top, area.left + 40.0 * d, area.bottom),
                15.0,
                ink,
            )?;
            p.canvas.text(words, area.left + 48.0 * d, area.top + 11.0 * d, width, 13.0, false, t.text)?;
            p.y = area.bottom + 8.0 * d;
        }
        p.card("If you miss something", "“Put back” on the left has all of it, as it was before.", 0.0).map(drop)
    }
}

/// Does it, one after the other, and says how each went.
fn carry(window: isize, all: Vec<(Does, usize)>) -> Told {
    let (mut off, mut away, mut told) = (Vec::new(), Vec::new(), Told::new());
    for (does, _) in &all {
        match does {
            Does::Off(subjects) => off.extend(subjects.iter().cloned()),
            Does::Away(subject) => away.push(subject.clone()),
            _ => {}
        }
    }
    for subjects in [off, away].into_iter().filter(|s| !s.is_empty()) {
        let (fine, words) = carry_out(window, subjects);
        told.push((fine, words));
    }
    for (does, answer) in &all {
        match does {
            Does::Ours(at) => told.extend(OURS[*at].take(*answer == 2)),
            Does::Place(at) => told.push(stand_in(&PLACES[*at].0)),
            _ => {}
        }
    }
    // the last: they go on in windows of their own
    let update = all.iter().any(|a| matches!(a.0, Does::Update));
    if all.iter().any(|a| matches!(a.0, Does::Winget)) {
        told.push((true, winget::get(update).into()));
    } else if update {
        told.push((true, winget::update().into()));
    }
    told
}

/// Is this how something is called that only the wizard removes?
pub fn bring_back(id: &str) -> Option<std::result::Result<(), String>> {
    Classic::find(id).map(Classic::bring_back)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tweaks::{self, Tweak};

    fn uses() -> impl Iterator<Item = &'static Use> {
        TOPICS.iter().filter_map(|t| if let Kind::Uses(all) = t.kind { Some(all) } else { None }).flatten()
    }

    fn row(tweak: &'static Tweak, lock: Lock) -> Row {
        Row {
            subject: Subject::Tweak(tweak),
            group: tweak.group,
            name: tweak.title.into(),
            why: format!("It is here. {}", tweak.what),
            advised: false,
            size: None,
            ticked: false,
            lock,
        }
    }

    #[test]
    fn what_is_asked() {
        let mut seen = std::collections::HashSet::new();
        for one in uses() {
            assert!(one.asks.ends_with('?') && !one.off.is_empty(), "{}", one.asks);
            for id in one.off {
                assert!(tweaks::find(id).is_some(), "{id}");
                assert!(seen.insert(*id), "{id} is asked twice");
            }
        }
        // nobody has to look for a device in the long list
        for tweak in tweaks::ALL.iter().filter(|t| t.group == tweaks::DEVICES) {
            assert!(seen.contains(tweak.id), "{}", tweak.id);
        }
    }

    fn wizard(rows: &[Row]) -> Wizard {
        let mut wizard = Wizard::default();
        wizard.learn(Facts { ours: Default::default(), places: Default::default(), winget: true });
        wizard.prepare(Some(rows), Some(&[]));
        wizard
    }

    #[test]
    fn nothing_without_an_answer() {
        let all: Vec<Row> = tweaks::ALL.iter().map(|t| row(t, Lock::Free)).collect();
        let mut wizard = wizard(&all);
        assert!(wizard.ready && wizard.wanted().is_empty() && wizard.work(0).is_none());
        let at = wizard.questions.iter().position(|q| q.title == "Do you print?").unwrap();
        assert!(wizard.questions[at].words.ends_with(" It is here."));
        wizard.say(at, 0);
        assert!(wizard.wanted().is_empty(), "who prints keeps it");
        wizard.say(at, 1);
        assert_eq!((wizard.wanted()[0].0.names[0].as_str(), wizard.left_out), ("Printing", 0));
        wizard.say(at, 1);
        assert!(wizard.wanted().is_empty(), "the same answer again takes it back");
        // all the way through and back
        let steps = wizard.topics().len();
        (0..=steps).for_each(|_| wizard.next());
        assert!(wizard.at == At::Check);
        (0..=steps).for_each(|_| wizard.back());
        assert!(wizard.at == At::Begin);
    }

    #[test]
    fn what_is_in_use_or_off() {
        let find = |id| tweaks::find(id).unwrap();
        let rows = [
            row(find("wifi"), Lock::Used),
            row(find("printing"), Lock::Done),
            row(find("bluetooth"), Lock::Free),
            row(find("xbox-devices"), Lock::Done),
            row(find("xbox-button"), Lock::Free),
        ];
        let mut wizard = wizard(&rows);
        let of = |w: &Wizard, title: &str| w.questions.iter().position(|q| q.title.starts_with(title));
        assert_eq!(of(&wizard, "Do you print?"), None, "it is off already");
        let wifi = of(&wizard, "Do you use Wi-Fi?").unwrap();
        wizard.say(wifi, 1);
        assert!(wizard.questions[wifi].used && wizard.wanted().is_empty());
        let xbox = of(&wizard, "Do you have an Xbox").unwrap();
        assert_eq!(wizard.questions[xbox].names, ["The Xbox button opens the Game Bar"]);
    }

    /// Only looks.
    #[test]
    fn of_this_pc() {
        let facts = look();
        for (ours, place) in OURS.iter().zip(facts.ours) {
            println!("{}: here {}, ours {}, theirs {}", ours.app.name, place.here, place.ours, place.theirs);
            assert!(ours.families.iter().all(|f| f.0.ends_with("_8wekyb3d8bbwe")));
        }
    }
}
