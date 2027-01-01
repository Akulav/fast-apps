//! Settings that depend on the PC: its screens, what it plays sound with, its network, the programs that start. Each part
//! makes a list of what there is, and changes one line of it. As with `own.rs`, a change only counts if Windows says so
//! when it is asked again.

mod apps;
mod network;
mod pc;
mod screens;
mod sound;
mod time;

pub use screens::{is_risky, keep as keep_screens, undo as undo_screens};

use fast_common::shell;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Switch(bool),
    /// What there is to choose from, each with its words, and what is chosen now.
    Pick(Vec<(String, String)>, String),
    /// Something that is written.
    Words(String),
    /// A picture, and which one it is now.
    Picture(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Live {
    /// The part, a colon, and what the part knows it by.
    pub id: String,
    pub group: &'static str,
    /// Over the card it is on.
    pub head: String,
    pub name: String,
    /// What people call it otherwise.
    pub words: String,
    pub note: &'static str,
    pub kind: Kind,
    /// Only an administrator changes it.
    pub machine: bool,
    /// Not only what is in the list: the part looks at it itself. What was there before can come back like that.
    free: bool,
}

impl Live {
    fn new(id: impl Into<String>, group: &'static str, name: impl Into<String>, words: &str, kind: Kind) -> Self {
        let (id, name, words) = (id.into(), name.into(), words.into());
        Live { id, group, head: group.into(), name, words, note: "", kind, machine: false, free: false }
    }

    fn head(mut self, head: impl Into<String>) -> Self {
        self.head = head.into();
        self
    }

    fn note(mut self, note: &'static str) -> Self {
        self.note = note;
        self
    }

    fn free(mut self) -> Self {
        self.free = true;
        self
    }

    fn machine(mut self) -> Self {
        (self.machine, self.note) = (true, if self.note.is_empty() { ASKS } else { self.note });
        self
    }

    /// As it is passed to `set`.
    pub fn value(&self) -> String {
        match &self.kind {
            Kind::Switch(on) => if *on { "1" } else { "0" }.into(),
            Kind::Pick(_, now) | Kind::Words(now) | Kind::Picture(now) => now.clone(),
        }
    }

    /// For people.
    pub fn shown(&self) -> String {
        match &self.kind {
            Kind::Switch(on) => if *on { "On" } else { "Off" }.into(),
            Kind::Pick(all, now) => all.iter().find(|a| a.0 == *now).map_or(now, |a| &a.1).clone(),
            Kind::Words(now) if now.is_empty() => "Nothing".into(),
            Kind::Words(now) => now.clone(),
            Kind::Picture(now) => match now.rsplit('\\').next() {
                Some(name) if !name.is_empty() => name.into(),
                _ => "None".into(),
            },
        }
    }

    fn allows(&self, value: &str) -> bool {
        match &self.kind {
            Kind::Switch(_) => matches!(value, "0" | "1"),
            Kind::Pick(..) if self.free => !value.contains('\0') && value.len() < 1000,
            Kind::Pick(all, _) => all.iter().any(|a| a.0 == value),
            Kind::Words(_) | Kind::Picture(_) => !value.contains('\0') && value.len() < 32_000,
        }
    }
}

const ASKS: &str = "Windows asks for permission";
const RESTART: &str = "needs permission and a restart";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Screens,
    Sound,
    Network,
    Time,
    Apps,
    Pc,
}

impl Part {
    pub const ALL: [Part; 6] = [Part::Screens, Part::Sound, Part::Network, Part::Time, Part::Apps, Part::Pc];

    fn name(self) -> &'static str {
        match self {
            Part::Screens => "screens",
            Part::Sound => "sound",
            Part::Network => "network",
            Part::Time => "time",
            Part::Apps => "apps",
            Part::Pc => "pc",
        }
    }

    pub fn of(id: &str) -> Option<Part> {
        let name = id.split(':').next()?;
        Part::ALL.into_iter().find(|p| p.name() == name)
    }

    /// Asks Windows. Needs a thread of its own.
    pub fn list(self) -> Vec<Live> {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let mut all = match self {
            Part::Screens => screens::list(),
            Part::Sound => sound::list(),
            Part::Network => network::list(),
            Part::Time => time::list(),
            Part::Apps => apps::list(),
            Part::Pc => pc::list(),
        };
        for one in &mut all {
            one.id = format!("{}:{}", self.name(), one.id);
        }
        all
    }
}

type Done = Result<(), String>;

fn plain(e: windows::core::Error) -> String {
    e.message().trim().to_string()
}

fn is_ok(done: bool) -> Done {
    if done { Ok(()) } else { Err("Windows did not change it.".into()) }
}

/// Changes one of them. Returns what takes it back: an id and a value.
pub fn set(id: &str, value: &str) -> Result<(String, String), String> {
    let was = change_to(id, value)?;
    Ok(pc::back(id, value, &was).unwrap_or_else(|| (id.into(), was)))
}

/// Returns what it was before. Only what is in the list, and only to what it can be.
fn change_to(id: &str, value: &str) -> Result<String, String> {
    let part = Part::of(id).ok_or("There is no such setting.")?;
    let find = || part.list().into_iter().find(|l| l.id == id);
    let before = find().ok_or("It is no longer there.")?;
    if !before.allows(value) {
        return Err("It can’t be set to this.".into());
    }
    let was = before.value();
    if was == value {
        return Ok(was);
    }
    if before.machine && !shell::elevated() {
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        // as numbers: nothing in it can be taken for something else on the way
        let told = format!("--live {} {}", to_hex(id), to_hex(value));
        return match shell::run_elevated(&program, &told) {
            Some(0) if is_now(part, id, value) => Ok(was),
            Some(_) => is_ok(false).map(|()| was),
            None => Err("Windows got no permission.".into()),
        };
    }
    change(part, id.split_once(':').map_or("", |i| i.1), value)?;
    is_ok(is_now(part, id, value)).map(|()| was)
}

/// Asked again. Some need a moment until they say so.
fn is_now(part: Part, id: &str, value: &str) -> bool {
    (0..8).any(|time| {
        std::thread::sleep(std::time::Duration::from_millis(if time == 0 { 0 } else { 200 }));
        match part.list().into_iter().find(|l| l.id == id) {
            // what somebody writes, Windows may write in another way
            Some(Live { kind: Kind::Words(_), .. }) => true,
            Some(now) => now.value() == value,
            None => value.is_empty(),
        }
    })
}

fn change(part: Part, id: &str, value: &str) -> Done {
    match part {
        Part::Screens => screens::set(id, value),
        Part::Sound => sound::set(id, value),
        Part::Network => network::set(id, value),
        Part::Time => time::set(id, value),
        Part::Apps => apps::set(id, value),
        Part::Pc => pc::set(id, value),
    }
}

/// The process with an administrator's rights.
pub fn obey(id: &str, value: &str) -> i32 {
    let (Some(id), Some(value)) = (from_hex(id), from_hex(value)) else { return 1 };
    if shell::elevated() && set(&id, &value).is_ok() { 0 } else { 1 }
}

/// Nothing at all is a dash: an empty word would be lost in a command line.
fn to_hex(text: &str) -> String {
    if text.is_empty() { "-".into() } else { text.bytes().map(|b| format!("{b:02x}")).collect() }
}

fn from_hex(text: &str) -> Option<String> {
    if text == "-" {
        return Some(String::new());
    }
    let bytes: Option<Vec<u8>> = text
        .as_bytes()
        .chunks(2)
        .map(|two| {
            let two = std::str::from_utf8(two).ok().filter(|t| t.len() == 2)?;
            u8::from_str_radix(two, 16).ok()
        })
        .collect();
    String::from_utf8(bytes?).ok()
}

/// Up to the first zero.
fn wide(text: &[u16]) -> String {
    String::from_utf16_lossy(&text[..text.iter().position(|c| *c == 0).unwrap_or(text.len())])
}

fn choices<const N: usize>(all: [(&str, &str); N]) -> Vec<(String, String)> {
    all.map(|(value, words)| (value.into(), words.into())).into()
}

/// What is set now can be chosen too, even if nobody thought of it.
fn with_now(mut all: Vec<(String, String)>, now: &str, words: impl FnOnce() -> String) -> Kind {
    if !all.iter().any(|a| a.0 == now) {
        all.push((now.into(), words()));
    }
    Kind::Pick(all, now.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_the_way_to_an_administrator() {
        for text in ["", "pc:var PATH", "C:\\a b\\\"c\" & %x% ü"] {
            let hex = to_hex(text);
            assert!(hex.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') && !hex.is_empty());
            assert_eq!(from_hex(&hex).as_deref(), Some(text));
        }
        assert!(from_hex("zz").is_none() && from_hex("123").is_none() && from_hex("ff").is_none());
    }

    #[test]
    fn what_is_refused() {
        assert!(set("nothing:x", "1").is_err() && set("time:nothing", "1").is_err() && set("", "").is_err());
        let pick = Live::new("x", "G", "N", "", with_now(choices([("a", "A")]), "b", || "B".into()));
        assert!(pick.allows("a") && pick.allows("b") && !pick.allows("c") && pick.shown() == "B");
        assert!(!Live::new("x", "G", "N", "", Kind::Switch(true)).allows("2"));
        assert!(!Live::new("x", "G", "N", "", Kind::Words("".into())).allows("a\0b"));
    }

    /// Only looks.
    #[test]
    fn of_this_pc() {
        for part in Part::ALL {
            let begin = std::time::Instant::now();
            let all = part.list();
            println!("{part:?}: {} in {:?}", all.len(), begin.elapsed());
            for (at, one) in all.iter().enumerate() {
                let words: String = one.shown().chars().take(60).collect();
                println!("  {} | {} | {} = {words}", one.group, one.head, one.name);
                assert!(!one.name.is_empty() && !one.head.is_empty() && Part::of(&one.id) == Some(part));
                assert!(!all[..at].iter().any(|o| o.id == one.id), "{} is there twice", one.id);
                assert!(one.allows(&one.value()), "{}", one.id);
                assert_eq!(one.machine, one.note == ASKS || one.note == RESTART, "{}", one.id);
                assert!(crate::look::TOPICS_HERE.iter().any(|t| t.groups.contains(&one.group)), "{}", one.group);
            }
        }
    }
}
