//! One tab: where it is, what it shows, and what is selected.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use fast_common::query::fold;
use fast_common::text::Field;

use crate::listing::{Column, Item, Watch, sort};

#[derive(Clone, Debug, PartialEq)]
pub enum Place {
    /// Drives and the user's folders.
    Home,
    Folder(PathBuf),
    /// The recycle bin.
    Bin,
}

impl Place {
    pub fn name(&self) -> String {
        match self {
            Place::Home => "Home".into(),
            Place::Folder(p) => name_of(p),
            Place::Bin => crate::bin::NAME.into(),
        }
    }

    pub fn folder(&self) -> Option<&Path> {
        match self {
            Place::Home | Place::Bin => None,
            Place::Folder(p) => Some(p),
        }
    }
}

/// A folder's name, or "C:" for a whole drive.
pub fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().trim_end_matches('\\').into()
}

pub struct Tab {
    pub id: u64,
    pub place: Place,
    pub back: Vec<Place>,
    pub forward: Vec<Place>,
    pub items: Vec<Item>,
    pub selected: Vec<bool>,
    /// The item the keyboard is at, and the other end of a selection made with Shift.
    pub focus: Option<usize>,
    pub anchor: usize,
    /// Where the list is and where it is going, in pixels.
    pub scroll: f32,
    pub target: f32,
    pub loading: bool,
    pub error: Option<String>,
    /// To select once they are listed: a new folder, pasted files, the folder we came from.
    pub wanted: Vec<String>,
    pub search: Field,
    pub everywhere: bool,
    /// The order of matches; None: the best first.
    pub search_sort: Option<(Column, bool)>,
    /// The newest question about this tab.
    pub number: u64,
    pub total: u64,
    /// Answered by the service rather than by looking through the folder.
    pub instant: bool,
    /// The recycle bin has a folder on each drive.
    pub watch: Vec<Watch>,
}

impl Tab {
    pub fn new(id: u64, place: Place) -> Self {
        Tab {
            id,
            place,
            back: Vec::new(),
            forward: Vec::new(),
            items: Vec::new(),
            selected: Vec::new(),
            focus: None,
            anchor: 0,
            scroll: 0.0,
            target: 0.0,
            loading: false,
            error: None,
            wanted: Vec::new(),
            search: Field::default(),
            everywhere: true,
            search_sort: None,
            number: 0,
            total: 0,
            instant: true,
            watch: Vec::new(),
        }
    }

    pub fn searching(&self) -> bool {
        !self.search.is_empty()
    }

    /// The files shown are deleted ones.
    pub fn in_bin(&self) -> bool {
        self.place == Place::Bin && !self.searching()
    }

    pub fn chosen(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().zip(&self.selected).filter(|(_, s)| **s).map(|(i, _)| i)
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        self.chosen().map(Item::path).collect()
    }

    pub fn select_none(&mut self) {
        self.selected.fill(false);
    }

    /// Selects one item and nothing else.
    pub fn select_only(&mut self, at: usize) {
        self.select_none();
        if let Some(s) = self.selected.get_mut(at) {
            *s = true;
            (self.focus, self.anchor) = (Some(at), at);
        }
    }

    /// From the anchor to here, as Shift does.
    pub fn select_to(&mut self, at: usize) {
        self.select_none();
        let (from, to) = (self.anchor.min(at), self.anchor.max(at));
        self.selected.iter_mut().take(to + 1).skip(from).for_each(|s| *s = true);
        self.focus = Some(at);
    }

    pub fn toggle(&mut self, at: usize) {
        self.selected[at] = !self.selected[at];
        (self.focus, self.anchor) = (Some(at), at);
    }

    /// New contents. What was selected stays selected, if it is still there.
    pub fn set(&mut self, items: Vec<Item>) {
        let keep: HashSet<PathBuf> = self.paths().into_iter().collect();
        let focus = self.focus.and_then(|f| self.items.get(f)).map(Item::path);
        self.items = items;
        self.selected = if keep.is_empty() {
            vec![false; self.items.len()]
        } else {
            self.items.iter().map(|i| keep.contains(&i.path())).collect()
        };
        self.focus = focus.and_then(|f| self.items.iter().position(|i| i.path() == f));
        self.anchor = self.focus.unwrap_or(0);
    }

    /// Selects what was waited for. True if something was there.
    pub fn select_wanted(&mut self) -> bool {
        let wanted: HashSet<String> = std::mem::take(&mut self.wanted).iter().map(|n| fold(n)).collect();
        let found: Vec<bool> =
            self.items.iter().map(|i| !wanted.is_empty() && wanted.contains(&fold(&i.name))).collect();
        let Some(first) = found.iter().position(|f| *f) else { return false };
        self.selected = found;
        (self.focus, self.anchor) = (Some(first), first);
        true
    }

    pub fn sort(&mut self, by: Column, descending: bool) {
        let mut items = self.items.clone();
        sort(&mut items, by, descending);
        self.set(items);
    }

    /// The next item whose name starts with this text, from `from` on and then from the top.
    pub fn starting_with(&self, text: &str, from: usize) -> Option<usize> {
        let (text, count) = (fold(text), self.items.len());
        (0..count).map(|i| (from + i) % count).find(|i| fold(&self.items[*i].name).starts_with(&text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(names: &[&str]) -> Tab {
        let mut tab = Tab::new(1, Place::Folder("C:\\x".into()));
        tab.set(items(names));
        tab
    }
    fn items(names: &[&str]) -> Vec<Item> {
        let item = |n: &&str| Item { name: n.to_string(), folder_path: "C:\\x".into(), ..Default::default() };
        names.iter().map(item).collect()
    }
    fn chosen(tab: &Tab) -> String {
        tab.chosen().map(|i| i.name.as_str()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn selecting() {
        let mut t = tab(&["a", "b", "c", "d"]);
        t.select_only(1);
        t.select_to(3);
        assert_eq!(chosen(&t), "b c d");
        t.select_to(0);
        assert_eq!(chosen(&t), "a b");
        t.toggle(3);
        assert_eq!(chosen(&t), "a b d");
        // a file comes and one goes: the others stay selected
        t.set(items(&["0", "a", "c", "d"]));
        assert_eq!((chosen(&t).as_str(), t.focus), ("a d", Some(3)));
        t.wanted = vec!["C".into()];
        assert!(t.select_wanted() && chosen(&t) == "c" && !t.select_wanted());
    }

    #[test]
    fn typing_ahead() {
        let t = tab(&["alpha", "Beta", "beach"]);
        assert_eq!(
            (t.starting_with("be", 0), t.starting_with("be", 2), t.starting_with("x", 0)),
            (Some(1), Some(2), None)
        );
        assert_eq!(tab(&[]).starting_with("a", 0), None);
    }

    #[test]
    fn names() {
        assert_eq!((name_of(Path::new("C:\\")), name_of(Path::new("C:\\a\\b"))), ("C:".into(), "b".into()));
    }
}
