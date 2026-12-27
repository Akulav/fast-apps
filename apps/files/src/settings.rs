//! The settings page and what is chosen on it.

use fast_common::canvas::{Canvas, Image};
use fast_common::page::{Page, Spot, TabItem};
use fast_common::theme::Choice;
use fast_common::window::TITLE;
use fast_common::{registry, service};
use windows::core::Result;

use crate::listing::Column;

pub const KEY: &str = "Software\\Akulav\\Fast Files";
/// For the window in which a file is chosen for another program.
pub const PICK_KEY: &str = "Software\\Akulav\\Fast Files\\Pick";

#[derive(Clone, Debug, PartialEq)]
pub struct Preferences {
    /// Show hidden files.
    pub hidden: bool,
    /// Pictures instead of a list.
    pub large: bool,
    /// Fill in the sizes of folders.
    pub folder_sizes: bool,
    /// What is selected is shown on the right.
    pub preview: bool,
    /// Other programs open and save with Fast Files.
    pub dialogs: bool,
    pub sort: Column,
    pub descending: bool,
    /// The user's own places in the side bar.
    pub pinned: Vec<String>,
}

impl Preferences {
    pub fn load() -> Self {
        let sort = registry::read_number(KEY, "Sort").unwrap_or(0) as usize;
        let pinned = registry::read_text(KEY, "Pinned").unwrap_or_default();
        Preferences {
            hidden: registry::read_flag(KEY, "Hidden", false),
            large: registry::read_flag(KEY, "Large", false),
            folder_sizes: registry::read_flag(KEY, "FolderSizes", true),
            preview: registry::read_flag(KEY, "Preview", false),
            dialogs: crate::dialogs::wanted(),
            sort: *Column::ALL.get(sort).unwrap_or(&Column::Name),
            descending: registry::read_flag(KEY, "Descending", false),
            // no path has a | in it
            pinned: pinned.split('|').filter(|p| !p.is_empty()).map(String::from).collect(),
        }
    }

    pub fn save(&self) {
        let numbers = [
            ("Hidden", self.hidden as u32),
            ("Large", self.large as u32),
            ("FolderSizes", self.folder_sizes as u32),
            ("Preview", self.preview as u32),
            ("Sort", self.sort as u32),
            ("Descending", self.descending as u32),
        ];
        numbers.into_iter().for_each(|(name, value)| registry::write_number(KEY, name, value));
        registry::write_text(KEY, "Pinned", &self.pinned.join("|"));
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tab {
    General,
    Search,
    About,
}

pub const TABS: [(Tab, &str, &str); 3] = [
    (Tab::General, "\u{E713}", "General"),
    (Tab::Search, "\u{E721}", "Instant search"),
    (Tab::About, "\u{EB52}", "About"),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Tab(Tab),
    Close,
    Theme(Choice),
    Hidden,
    FolderSizes,
    Preview,
    Dialogs,
    Large(bool),
    ReplaceExplorer,
    Service(service::Job),
    Author,
    Project,
    Launcher,
}

pub struct State<'a> {
    pub tab: Tab,
    pub hot: Option<Action>,
    pub preferences: &'a Preferences,
    pub replaced: bool,
    pub service: &'a service::State,
    pub busy: bool,
    pub icon: Option<&'a Image>,
}

pub fn draw(canvas: &Canvas, s: &State) -> Result<Vec<Spot<Action>>> {
    let tabs = TABS.map(|(tab, symbol, name)| TabItem { symbol, name, open: s.tab == tab, action: Action::Tab(tab) });
    let top = TITLE * canvas.dpi;
    let mut p = Page::new(canvas, "Settings", &tabs, s.hot, top, Action::Author)?;
    p.close(top, Action::Close)?;
    let chosen = s.preferences;
    match s.tab {
        Tab::General => {
            p.title("General")?;
            p.theme(Action::Theme)?;
            p.choice(
                "View",
                "Ctrl+1 and Ctrl+2 switch it too.",
                &[("List", !chosen.large, Action::Large(false)), ("Pictures", chosen.large, Action::Large(true))],
            )?;
            p.switch(
                "Hidden files",
                "Show them, a little paler. Ctrl+H does the same.",
                chosen.hidden,
                Action::Hidden,
            )?;
            p.switch(
                "Sizes of folders",
                "Shows how much is in each folder. Needs the instant search.",
                chosen.folder_sizes,
                Action::FolderSizes,
            )?;
            p.switch(
                "Preview",
                "Shows what is selected on the right: pictures, videos, documents, text. Alt+P does the same.",
                chosen.preview,
                Action::Preview,
            )?;
            p.switch(
                "Replace Explorer",
                "Win+E, the recycle bin and folders opened by other programs open Fast Files. Only for you, and off again just like that. \
                 The desktop and the taskbar stay as they are.",
                s.replaced,
                Action::ReplaceExplorer,
            )?;
            p.switch(
                "Open and Save in other programs",
                "Where a browser or another program asks for a file, Fast Files opens in place of Windows’ own window. \
                 That one is still a click away, at the bottom left.",
                chosen.dialogs,
                Action::Dialogs,
            )?;
        }
        Tab::Search => {
            p.title("Instant search")?;
            p.service(s.service, s.busy, Action::Service)?;
            p.card(
                "What you can type",
                "Words in any order. *.jpg or ext:jpg,png for types, size:>100mb, date:today, date:2026-12, \"exact words\", \
                 !not, folder: or file:, and part of a path such as photos\\ rome.",
                0.0,
            )?;
            p.card(
                "What it knows",
                "Names, sizes and dates, in memory only. It never opens your files, writes nothing to the disk and never \
                 uses the network. You only find what you may see.",
                0.0,
            )?;
        }
        Tab::About => p.about(
            "Fast Files",
            "Your files, without the rest",
            "rayon, memchr, zip and windows-rs. Each keeps its own licence.",
            s.icon,
            [Action::Author, Action::Project, Action::Launcher],
        )?,
    }
    Ok(p.spots)
}
