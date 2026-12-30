//! The settings page and what is chosen on it.

use std::path::{Path, PathBuf};

use fast_common::canvas::{Canvas, Image};
use fast_common::page::{Page, Spot, TabItem};
use fast_common::theme::Choice;
use fast_common::window::TITLE;
use fast_common::{registry, service, settings};
use windows::core::Result;

use crate::listing::Column;

pub const KEY: &str = "Software\\Akulav\\Fast Files";
/// For the window in which a file is chosen for another program.
pub const PICK_KEY: &str = "Software\\Akulav\\Fast Files\\Pick";

/// How a folder is shown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Way {
    pub sort: Column,
    pub descending: bool,
    pub large: bool,
}

/// So many folders can have a way of their own. The oldest is forgotten first.
const MOST_OWN: usize = 200;

fn read_own(text: &str) -> Vec<(PathBuf, Way)> {
    let line = |l: &str| {
        let (way, path) = l.split_once('|')?;
        let mut numbers = way.split(' ').map(|n| n.parse::<usize>().ok());
        let mut next = || numbers.next().flatten();
        let sort = *Column::ALL.get(next()?)?;
        Some((PathBuf::from(path), Way { sort, descending: next()? == 1, large: next()? == 1 }))
    };
    text.lines().filter_map(line).collect()
}

fn write_own(own: &[(PathBuf, Way)]) -> String {
    let line = |(path, way): &(PathBuf, Way)| {
        let Way { sort, descending, large } = way;
        format!("{} {} {}|{}", *sort as u32, *descending as u32, *large as u32, path.display())
    };
    own.iter().map(line).collect::<Vec<_>>().join("\n")
}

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
    /// Folders that are shown in their own way.
    pub own: Vec<(PathBuf, Way)>,
    /// Start with the folders that were open last.
    pub reopen: bool,
}

impl Preferences {
    pub fn load() -> Self {
        let sort = registry::read_number(KEY, "Sort").unwrap_or(0) as usize;
        let pinned = registry::read_text(KEY, "Pinned").unwrap_or_default();
        Preferences {
            hidden: settings::HIDDEN.on(),
            large: settings::VIEW.on(),
            folder_sizes: settings::FOLDER_SIZES.on(),
            preview: settings::PREVIEW.on(),
            dialogs: crate::dialogs::wanted(),
            sort: *Column::ALL.get(sort).unwrap_or(&Column::Name),
            descending: registry::read_flag(KEY, "Descending", false),
            // no path has a | in it
            pinned: pinned.split('|').filter(|p| !p.is_empty()).map(String::from).collect(),
            own: read_own(&registry::read_text(KEY, "Folders").unwrap_or_default()),
            reopen: settings::REOPEN.on(),
        }
    }

    pub fn has_own(&self, folder: Option<&Path>) -> bool {
        folder.is_some_and(|f| self.own.iter().any(|o| o.0 == f))
    }

    /// How this folder is shown.
    pub fn way(&self, folder: Option<&Path>) -> Way {
        let own = folder.and_then(|f| self.own.iter().find(|o| o.0 == f));
        own.map_or(Way { sort: self.sort, descending: self.descending, large: self.large }, |o| o.1)
    }

    /// A folder with its own way keeps it to itself, others share theirs.
    pub fn set_way(&mut self, folder: Option<&Path>, way: Way) {
        match folder.and_then(|f| self.own.iter_mut().find(|o| o.0 == f)) {
            Some(own) => own.1 = way,
            None => (self.sort, self.descending, self.large) = (way.sort, way.descending, way.large),
        }
    }

    pub fn set_own(&mut self, folder: &Path, own: bool) {
        let way = self.way(Some(folder));
        self.own.retain(|o| o.0 != folder);
        if own {
            self.own.push((folder.into(), way));
            let extra = self.own.len().saturating_sub(MOST_OWN);
            self.own.drain(..extra);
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
            ("Reopen", self.reopen as u32),
        ];
        numbers.into_iter().for_each(|(name, value)| registry::write_number(KEY, name, value));
        registry::write_text(KEY, "Pinned", &self.pinned.join("|"));
        registry::write_text(KEY, "Folders", &write_own(&self.own));
    }
}

/// The folders that were open last, and which of them was in front. An empty one is Home.
pub fn last_tabs() -> (Vec<String>, usize) {
    let text = registry::read_text(KEY, "Tabs").unwrap_or_default();
    let at = registry::read_number(KEY, "Tab").unwrap_or(0) as usize;
    (text.split('|').map(String::from).take(30).collect(), at)
}

pub fn keep_tabs(tabs: &[String], at: usize) {
    registry::write_text(KEY, "Tabs", &tabs.join("|"));
    registry::write_number(KEY, "Tab", at as u32);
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
    Reopen,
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
            p.setting(&settings::VIEW, chosen.large as u32, |v| Action::Large(v != 0))?;
            p.setting(&settings::HIDDEN, chosen.hidden as u32, |_| Action::Hidden)?;
            p.setting(&settings::FOLDER_SIZES, chosen.folder_sizes as u32, |_| Action::FolderSizes)?;
            p.setting(&settings::PREVIEW, chosen.preview as u32, |_| Action::Preview)?;
            p.setting(&settings::REOPEN, chosen.reopen as u32, |_| Action::Reopen)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_ways() {
        let mut p =
            Preferences { own: Vec::new(), sort: Column::Name, descending: false, large: false, ..Preferences::load() };
        let (one, two) = (Path::new("C:\\one"), Path::new("C:\\two"));
        p.set_own(one, true);
        p.set_way(Some(one), Way { sort: Column::Modified, descending: true, large: false });
        assert_eq!((p.way(Some(one)).sort, p.way(Some(two)).sort), (Column::Modified, Column::Name));
        p.set_way(Some(two), Way { sort: Column::Size, descending: true, large: true });
        assert_eq!((p.way(None).sort, p.way(Some(one)).large), (Column::Size, false));
        assert_eq!(read_own(&write_own(&p.own)), p.own);
        assert!(read_own("9 0 0|C:\\x\nnonsense\n1|C:\\y").is_empty());
        p.set_own(one, false);
        assert_eq!(p.way(Some(one)).sort, Column::Size);
    }
}
