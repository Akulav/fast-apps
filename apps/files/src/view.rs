//! Drawing the window. Everything that can be pressed is collected in `spots`, and every folder that files can be
//! dropped on in `drops`.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use fast_common::canvas::{Align, Canvas, Rect, inset, inside, rect};
use fast_common::glow::Look;
use fast_common::page::{Page, TabItem, side_glow};
use fast_common::theme::Tint;
use fast_common::window::{BUTTONS, TITLE};
use fast_common::{service, text};
use windows::core::Result;

use crate::archive::{self, INSIDE};
use crate::colours;
use crate::dialogs::Kind;
use crate::facts::{Bit, Sum256};
use crate::icons::Key;
use crate::listing::{Column, HIDDEN};
use crate::settings;
use crate::tab::{Place, name_of};
use crate::{Drag, Editing, Files, Hit, KEYS};

const SIDE: f32 = 212.0;
const BAR: f32 = 48.0;
const HEADER: f32 = 34.0;
const ROW: f32 = 32.0;
const STATUS: f32 = 30.0;
/// The preview's width.
const PREVIEW: f32 = 300.0;
/// The strip with the name while a file is chosen for another program.
const PICK: f32 = 58.0;
const CELL: (f32, f32) = (132.0, 150.0);

/// Where things are, for the mouse and the keyboard.
#[derive(Clone, Copy, Default)]
pub struct Layout {
    pub list: Rect,
    /// Cells next to each other; 1 in the list view.
    pub across: usize,
    /// The size of a row or a cell.
    pub cell: (f32, f32),
    /// Height of everything.
    pub all: f32,
    pub address: Rect,
    pub search: Rect,
    pub rename: Rect,
    pub password: Rect,
    /// The name of the file for another program.
    pub pick: Rect,
    /// The name of the only selected item, for renaming it with a click.
    pub name: Option<(usize, Rect)>,
}

impl Layout {
    pub fn most_scroll(&self) -> f32 {
        (self.all - (self.list.bottom - self.list.top)).max(0.0)
    }

    /// Where an item is in the window.
    pub fn item(&self, at: usize, scroll: f32) -> Rect {
        let (column, row) = (at % self.across.max(1), at / self.across.max(1));
        let (x, y) = (self.list.left + column as f32 * self.cell.0, self.list.top + row as f32 * self.cell.1 - scroll);
        rect(x, y, x + self.cell.0, y + self.cell.1)
    }

    /// The items that can be seen.
    pub fn visible(&self, count: usize, scroll: f32) -> std::ops::Range<usize> {
        let first = (scroll / self.cell.1).floor().max(0.0) as usize * self.across;
        let rows = ((self.list.bottom - self.list.top) / self.cell.1).ceil() as usize + 1;
        first.min(count)..(first + rows * self.across).min(count)
    }

    pub fn item_at(&self, x: f32, y: f32, scroll: f32, count: usize) -> Option<usize> {
        if !fast_common::canvas::inside(&self.list, x, y) || self.cell.0 <= 0.0 {
            return None;
        }
        let column = ((x - self.list.left) / self.cell.0) as usize;
        let row = ((y - self.list.top + scroll) / self.cell.1) as usize;
        let at = row * self.across + column;
        (column < self.across && at < count).then_some(at)
    }

    /// The scroll bar's thumb.
    pub fn thumb(&self, scroll: f32, d: f32) -> Option<Rect> {
        let (view, most) = (self.list.bottom - self.list.top, self.most_scroll());
        (most > 0.0).then(|| {
            let height = (view * view / self.all).max(28.0 * d);
            let top = self.list.top + (view - height) * (scroll / most).clamp(0.0, 1.0);
            rect(self.list.right - 9.0 * d, top, self.list.right - 3.0 * d, top + height)
        })
    }
}

/// The symbol of a drive and its colour.
fn drive_look(drive: &fast_common::shell::Drive) -> (&'static str, Tint) {
    if drive.network {
        ("\u{E8CE}", Tint::Green)
    } else if drive.removable {
        ("\u{E88E}", Tint::Orange)
    } else {
        ("\u{EDA2}", Tint::Sky)
    }
}

impl Files {
    pub fn paint(&mut self, c: &Canvas) -> Result<()> {
        self.icons.frame += 1;
        self.spots.clear();
        self.drops.areas.lock().unwrap().clear();
        if let Some(network) = &mut self.network {
            // a folder that is dropped here is shared
            self.drops.areas.lock().unwrap().push((
                rect(0.0, 0.0, c.width, c.height),
                0.0,
                crate::ops::TO_SHARE.into(),
            ));
            return network.draw(c);
        }
        if let Some(tab) = self.settings {
            let state = settings::State {
                tab,
                hot: match self.hot {
                    Some(Hit::Setting(a)) => Some(a),
                    _ => None,
                },
                preferences: &self.preferences,
                replaced: self.replaced,
                service: &self.service,
                busy: self.service_busy,
                icon: self.icon.as_ref(),
            };
            let spots = settings::draw(c, &state)?;
            self.spots = spots.into_iter().map(|(r, a)| (r, Hit::Setting(a))).collect();
            return Ok(());
        }
        let (d, t) = (c.dpi, c.theme);
        self.way = self.preferences.way(self.tab().place.folder());
        let bottom = if self.pick.is_some() { PICK } else { 8.0 };
        let content = rect(SIDE * d, (TITLE + BAR) * d, c.width - 8.0 * d, c.height - bottom * d);
        c.round_box(content, 12.0, t.surface, 1.0);
        self.side(c)?;
        self.tab_strip(c)?;
        self.toolbar(c)?;
        self.pick_bar(c, content)?;
        if let Some(folder) = self.tab().place.folder().filter(|_| !self.tab().searching()) {
            self.drops.areas.lock().unwrap().insert(0, (inset(content, d), 12.0, folder.into()));
        }
        if self.tab().place == Place::Home && !self.tab().searching() {
            self.home(c, content)?;
        } else {
            let mut content = content;
            if self.preferences.preview && content.right - content.left > 600.0 * d {
                let edge = content.right - PREVIEW * d;
                self.preview(c, rect(edge, content.top, content.right, content.bottom))?;
                content.right = edge;
            }
            self.list(c, content)?;
        }
        self.drop_glow(c);
        self.suggestions(c)?;
        if self.keys {
            c.list(KEYS, 190.0)?;
        }
        self.transfers(c, content)?;
        if self.facts.is_some() || self.ask.is_some() {
            // the window behind the card waits
            self.spots.clear();
            self.drops.areas.lock().unwrap().clear();
            let all = rect(0.0, 0.0, c.width, c.height);
            c.fill(all, t.background, 0.6);
            self.spots.push((all, Hit::CloseCard));
            if self.ask.is_some() { self.password_card(c)? } else { self.facts_card(c)? }
        }
        if let Some((text, _)) = &self.notice {
            c.notice(text)?;
        }
        self.icons.forget_unseen();
        Ok(())
    }

    /// Around the folder that files are held over: one light that goes from place to place.
    fn drop_glow(&self, c: &Canvas) {
        c.glow("drop", (0.0, 0.0), Look { rgb: c.theme.accent, alpha: 0.14, line: true, bouncy: true });
        if let Some((x, y, folder)) = &*self.drops.hot.lock().unwrap() {
            let areas = self.drops.areas.lock().unwrap();
            if let Some(a) = areas.iter().rev().find(|a| a.2 == *folder && inside(&a.0, *x, *y)) {
                c.light("drop", (0.0, 0.0), a.0, a.1);
            }
        }
    }

    /// What is being copied, moved or deleted: a card for each in the corner, the newest at the bottom.
    fn transfers(&mut self, c: &Canvas, content: Rect) -> Result<()> {
        const MOST: usize = 3;
        const HEIGHT: f32 = 104.0;
        let (d, t) = (c.dpi, c.theme);
        let shown: Vec<_> = self.transfers.iter().cloned().enumerate().filter(|(_, t)| t.shows()).collect();
        let right = content.right - 14.0 * d;
        let left = right - 372.0 * d;
        // above the line at the bottom that says something for a moment
        let mut bottom = content.bottom - (STATUS + 10.0) * d;
        if self.notice.is_some() {
            bottom = bottom.min(c.notice_box().top - 10.0 * d);
        }
        for (at, transfer) in shown.iter().rev().take(MOST) {
            let card = rect(left, bottom - HEIGHT * d, right, bottom);
            c.round_box(card, 14.0, t.raised, 1.0);
            c.outline(card, 14.0, t.line);
            self.spots.push((card, Hit::Card));
            let room = inset(card, 16.0 * d);
            let words = transfer.words();
            // the buttons
            let mut edge = room.right + 4.0 * d;
            let paused = transfer.paused();
            let pause = (if paused { "\u{E768}" } else { "\u{E769}" }, Hit::Pause(*at));
            for (symbol, hit) in
                [Some(("\u{E711}", Hit::Stop(*at))), transfer.can_pause.then_some(pause)].into_iter().flatten()
            {
                let button = rect(edge - 28.0 * d, card.top + 10.0 * d, edge, card.top + 38.0 * d);
                let hot = self.hot.as_ref() == Some(&hit);
                c.round_box(button, 7.0, t.surface, c.fade("transfer", button, hot));
                c.symbol(symbol, button, 11.0, if hot { t.text } else { t.dim })?;
                self.spots.push((button, hit));
                edge = button.left - 2.0 * d;
            }
            let line =
                |y: f32, height: f32, right: f32| rect(room.left, room.top + y * d, right, room.top + (y + height) * d);
            c.line_in(&transfer.title, line(-2.0, 20.0, edge - 6.0 * d), 13.0, true, Align::Left, t.text)?;
            c.line_in(&words.where_to, line(20.0, 18.0, room.right), 12.0, false, Align::Left, t.dim)?;
            let bar = line(45.0, 6.0, room.right);
            c.round_box(bar, 3.0, t.background, 1.0);
            if let Some(share) = words.share.filter(|s| *s > 0.0) {
                let end = bar.left + ((bar.right - bar.left) * share).max(6.0 * d);
                c.round_box(rect(bar.left, bar.top, end, bar.bottom), 3.0, if paused { t.dim } else { t.accent }, 1.0);
            }
            let foot = line(57.0, 18.0, room.right);
            let width = c.measure(&words.left, 12.0, false)?;
            c.line_in(&words.left, foot, 12.0, false, Align::Right, t.dim)?;
            let done = rect(foot.left, foot.top, foot.right - width - 8.0 * d, foot.bottom);
            c.line_in(&words.done, done, 12.0, false, Align::Left, t.dim)?;
            bottom = card.top - 8.0 * d;
        }
        if shown.len() > MOST {
            let more = format!("and {} more", shown.len() - MOST);
            let line = rect(left, bottom - 18.0 * d, right, bottom);
            c.line_in(&more, line, 12.0, true, Align::Right, t.dim)?;
        }
        Ok(())
    }

    /// A card in the middle. Returns the room inside it.
    fn card_box(&mut self, c: &Canvas, width: f32, height: f32) -> Rect {
        let d = c.dpi;
        let (width, height) = ((width * d).min(c.width - 32.0 * d), (height * d).min(c.height - 32.0 * d));
        let (x, y) = (((c.width - width) / 2.0).round(), ((c.height - height) / 2.0).round());
        let card = rect(x, y, x + width, y + height);
        c.round_box(card, 16.0, c.theme.surface, 1.0);
        c.outline(card, 16.0, c.theme.line);
        self.spots.push((card, Hit::Card));
        inset(card, 24.0 * d)
    }

    /// A button with words, its right edge at `right`. Returns its left edge.
    fn word_button(&mut self, c: &Canvas, right: f32, top: f32, words: &str, main: bool, hit: Hit) -> Result<f32> {
        let (d, t) = (c.dpi, c.theme);
        let width = (c.measure(words, 13.0, true)? + 32.0 * d).round();
        let area = rect(right - width, top, right, top + 34.0 * d);
        let hot = self.hot.as_ref() == Some(&hit);
        let (fill, ink) = if main { (t.accent, t.on_accent) } else { (t.raised, t.text) };
        let shown = c.fade("word", area, hot);
        c.round_box(area, 9.0, fill, 1.0 - 0.15 * shown);
        c.ring(area, 9.0, t.dim, shown);
        c.line_in(words, area, 13.0, true, Align::Centre, ink)?;
        self.spots.push((area, hit));
        Ok(area.left)
    }

    fn password_card(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let Some(ask) = &self.ask else { return Ok(()) };
        let (name, wrong) = (name_of(&ask.archive), ask.wrong);
        let room = self.card_box(c, 440.0, 206.0);
        let line = |y: f32, height: f32| rect(room.left, room.top + y * d, room.right, room.top + (y + height) * d);
        c.line_in("This archive has a password", line(0.0, 24.0), 17.0, true, Align::Left, t.text)?;
        let (words, ink) = if wrong { ("That one did not fit. Try again.", t.bad) } else { (name.as_str(), t.dim) };
        c.line_in(words, line(28.0, 20.0), 13.0, false, Align::Left, ink)?;
        let field = line(60.0, 38.0);
        c.round_box(field, 9.0, t.background, 1.0);
        c.outline(field, 9.0, t.accent);
        self.spots.push((field, Hit::Password));
        self.layout.password = rect(field.left + 12.0 * d, field.top, field.right - 12.0 * d, field.bottom);
        if let Editing::Password(text) = &self.editing {
            text.draw(c, self.layout.password, 14.0, true, "Password")?;
        }
        let top = room.bottom - 34.0 * d;
        let left = self.word_button(c, room.right, top, "Open", true, Hit::Unlock)?;
        self.word_button(c, left - 8.0 * d, top, "Cancel", false, Hit::CloseCard)?;
        Ok(())
    }

    fn facts_card(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let Some(facts) = self.facts.clone() else { return Ok(()) };
        let Some(first) = facts.items.first() else { return Ok(()) };
        const LINE: f32 = 28.0;
        let switches = if facts.switches { 50.0 } else { 0.0 };
        let height = 48.0 + 52.0 + 18.0 + facts.rows.len() as f32 * LINE + switches + 18.0 + 34.0;
        let room = self.card_box(c, 480.0, height);
        let icon = rect(room.left, room.top, room.left + 44.0 * d, room.top + 44.0 * d);
        let kind = Key::Kind { extension: first.extension(), folder: first.folder, large: true };
        if first.path().parent().is_none() {
            c.symbol("\u{EDA2}", icon, 30.0, t.accent)?;
        } else if let Some(image) = self.icons.get(kind) {
            c.draw_image(&image, icon, 1.0);
        }
        let title = rect(icon.right + 14.0 * d, icon.top, room.right, icon.bottom);
        c.line_in(&facts.title, title, 17.0, true, Align::Left, t.text)?;
        let mut y = icon.bottom + 12.0 * d;
        c.fill(rect(room.left, y, room.right, y + d.round()), t.line, 1.0);
        y += 12.0 * d;
        for (name, value) in &facts.rows {
            let line = rect(room.left, y, room.right, y + LINE * d);
            c.line_in(name, line, 13.0, false, Align::Left, t.dim)?;
            let value_area = rect(line.left + 108.0 * d, y, line.right, line.bottom);
            c.line_in(value, value_area, 13.0, false, Align::Left, t.text)?;
            y += LINE * d;
        }
        if facts.switches {
            y += 10.0 * d;
            c.fill(rect(room.left, y, room.right, y + d.round()), t.line, 1.0);
            y += 10.0 * d;
            let mut x = room.left;
            for (name, on, bit) in
                [("Read-only", facts.read_only, Bit::ReadOnly), ("Hidden", facts.hidden, Bit::Hidden)]
            {
                let hit = Hit::Switch(bit);
                let tick = rect(x, y + 6.0 * d, x + 18.0 * d, y + 24.0 * d);
                c.round_box(tick, 5.0, if on == Some(false) { t.background } else { t.accent }, 1.0);
                if on == Some(false) {
                    c.outline(tick, 5.0, t.dim);
                }
                match on {
                    Some(true) => c.symbol("\u{E73E}", tick, 11.0, t.on_accent)?,
                    // some of them are, and some are not
                    None => c.fill(inset(tick, 6.0 * d), t.on_accent, 1.0),
                    Some(false) => {}
                }
                let width = c.measure(name, 13.0, false)?;
                let area = rect(x, y, x + 28.0 * d + width + 8.0 * d, y + 30.0 * d);
                if self.hot.as_ref() == Some(&hit) {
                    c.outline(inset(tick, -2.0 * d), 7.0, t.dim);
                }
                c.line_in(name, rect(x + 28.0 * d, y, area.right, area.bottom), 13.0, false, Align::Left, t.text)?;
                self.spots.push((area, hit));
                x = area.right + 24.0 * d;
            }
        }
        let top = room.bottom - 34.0 * d;
        let left = self.word_button(c, room.right, top, "Close", true, Hit::CloseCard)?;
        if first.attributes & INSIDE == 0 && first.deleted.is_none() && facts.items.len() == 1 {
            let left =
                self.word_button(c, left - 8.0 * d, top, "Windows’ properties", false, Hit::WindowsProperties)?;
            if facts.one_file().is_some() {
                let words = match facts.checksum {
                    Sum256::No => "Checksum",
                    Sum256::Counting => "Counting…",
                    Sum256::Is(_) => "Copy it",
                };
                self.word_button(c, left - 8.0 * d, top, words, false, Hit::Checksum)?;
            }
        }
        Ok(())
    }

    /// Above the files of an archive: what it is, and taking everything out. Returns where the list starts.
    fn archive_bar(&mut self, c: &Canvas, area: Rect) -> Result<f32> {
        let (d, t) = (c.dpi, c.theme);
        let Some(path) = self.inside.clone() else { return Ok(area.top) };
        let (top, bottom) = (area.top + 8.0 * d, area.top + 42.0 * d);
        let right = area.right - 14.0 * d;
        let left = self.word_button(c, right, top, "Extract to…", false, Hit::ExtractAll(true))?;
        let left = self.word_button(c, left - 8.0 * d, top, "Extract all", true, Hit::ExtractAll(false))?;
        c.symbol("\u{F012}", rect(area.left + 12.0 * d, top, area.left + 40.0 * d, bottom), 16.0, t.accent)?;
        let only = if archive::can_change(&path) { "" } else { "  ·  can be opened, not changed" };
        let words = format!("{}{only}", name_of(&path));
        let place = rect(area.left + 48.0 * d, top, left - 12.0 * d, bottom);
        c.line_in(&words, place, 13.0, true, Align::Left, t.text)?;
        Ok(bottom + 6.0 * d)
    }

    /// Above deleted files: how much there is, getting them back, and deleting them all.
    fn bin_bar(&mut self, c: &Canvas, area: Rect) -> Result<f32> {
        let (d, t) = (c.dpi, c.theme);
        let (top, bottom) = (area.top + 8.0 * d, area.top + 42.0 * d);
        let tab = self.tab();
        let (some, chosen) = (!tab.items.is_empty(), tab.chosen().next().is_some());
        let size: u64 = tab.items.iter().filter_map(|i| i.size).sum();
        let mut left = area.right - 14.0 * d;
        if some {
            left = self.word_button(c, left, top, "Empty…", false, Hit::EmptyBin)? - 8.0 * d;
        }
        if chosen {
            left = self.word_button(c, left, top, "Restore", true, Hit::Restore)? - 8.0 * d;
        }
        c.symbol("\u{E74D}", rect(area.left + 12.0 * d, top, area.left + 40.0 * d, bottom), 16.0, t.accent)?;
        let words = if some { format!("Deleted files take {}", text::size(size)) } else { "Deleted files".into() };
        let place = rect(area.left + 48.0 * d, top, left - 4.0 * d, bottom);
        c.line_in(&words, place, 13.0, true, Align::Left, t.text)?;
        Ok(bottom + 6.0 * d)
    }

    /// What is selected: its picture or the beginning of its text, and the facts.
    fn preview(&self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        c.fill(rect(area.left, area.top + 12.0 * d, area.left + 1.0, area.bottom - 12.0 * d), t.line, 1.0);
        let inner = inset(area, 18.0 * d);
        let width = inner.right - inner.left;
        let tab = self.tab();
        let chosen = tab.chosen().count();
        let item = tab.focus.filter(|f| tab.selected.get(*f) == Some(&true)).and_then(|f| tab.items.get(f));
        let Some(item) = item.filter(|_| chosen == 1) else {
            let words = if chosen > 1 { format!("{chosen} selected") } else { "Select a file to see it here.".into() };
            return c.line_in(&words, inner, 13.0, false, Align::Centre, t.dim);
        };
        let mut y = inner.top;
        let text = self.text.as_ref().filter(|x| x.0 == item.path()).and_then(|x| x.2.as_deref());
        if let Some(text) = text.filter(|x| !x.is_empty()) {
            let paper = rect(inner.left, y, inner.right, inner.bottom - 130.0 * d);
            c.round_box(paper, 8.0, t.background, 1.0);
            let page = inset(paper, 10.0 * d);
            c.clipped(page, || c.text(text, page.left, page.top, page.right - page.left, 11.0, false, t.text))?;
            y = paper.bottom + 14.0 * d;
        } else {
            let side = width.min(inner.bottom - inner.top - 130.0 * d).max(32.0);
            if let Some(image) = self.icons.get(Key::large(item, 512)) {
                let (w, h) = (image.width, image.height);
                // small icons are not blown up
                let scale = (side / w).min(side / h).min(if w < 257.0 { 1.0f32.max(d) } else { f32::MAX });
                let (w, h) = ((w * scale).round(), (h * scale).round());
                let x = (inner.left + (width - w) / 2.0).round();
                let top = (y + (side - h) / 2.0).round();
                c.draw_image(&image, rect(x, top, x + w, top + h), 1.0);
            }
            y += side + 14.0 * d;
        }
        c.line_in(&item.name, rect(inner.left, y, inner.right, y + 22.0 * d), 14.0, true, Align::Left, t.text)?;
        y += 28.0 * d;
        let size = item.size.map(text::size).unwrap_or_default();
        let when = if item.deleted.is_some() { "Deleted" } else { "Modified" };
        for (name, value) in [("Type", item.kind()), ("Size", size), (when, text::date(item.modified))] {
            if !value.is_empty() {
                let line = rect(inner.left, y, inner.right, y + 20.0 * d);
                c.line_in(name, line, 12.0, false, Align::Left, t.dim)?;
                c.line_in(
                    &value,
                    rect(line.left + 72.0 * d, y, line.right, line.bottom),
                    12.0,
                    false,
                    Align::Left,
                    t.text,
                )?;
                y += 22.0 * d;
            }
        }
        Ok(())
    }

    /// A round button with a symbol.
    fn button(&mut self, c: &Canvas, area: Rect, symbol: &str, enabled: bool, hit: Hit) -> Result<()> {
        let t = c.theme;
        // it grows from the middle
        let shown = c.fade("button", area, enabled && self.hot.as_ref() == Some(&hit));
        c.round_box(inset(area, 4.0 * (1.0 - shown) * c.dpi), 8.0, t.raised, shown);
        c.symbol(symbol, area, 14.0, if enabled { t.text } else { t.raised })?;
        if enabled {
            self.spots.push((area, hit));
        }
        Ok(())
    }

    fn tab_strip(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let room = c.width - (BUTTONS + 60.0) * d;
        let width = (room / self.tabs.len() as f32).min(220.0 * d).max(44.0 * d);
        let mut x = 8.0 * d;
        c.glow("tabs", (0.0, 0.0), Look { rgb: t.raised, alpha: 0.6, line: false, bouncy: false });
        for i in 0..self.tabs.len() {
            let area = rect(x, 6.0 * d, x + width - 4.0 * d, 38.0 * d);
            let open = i == self.at;
            let (hot, on_close) = (self.hot == Some(Hit::Tab(i)), self.hot == Some(Hit::CloseTab(i)));
            if hot || on_close {
                c.light("tabs", (0.0, 0.0), area, 9.0);
            }
            c.round_box(area, 9.0, t.surface, c.fade("tab", area, open));
            let tab = &self.tabs[i];
            let name = if tab.searching() { format!("“{}”", tab.search.text()) } else { tab.place.name() };
            let ink = if open { t.text } else { t.dim };
            let symbol = match &tab.place {
                _ if tab.searching() => "\u{E721}",
                Place::Home => "\u{E80F}",
                Place::Bin => "\u{E74D}",
                Place::Folder(p) if archive::opens(&p.to_string_lossy()) => "\u{F012}",
                _ => "\u{ED25}",
            };
            let own = |p: &Path| self.known.iter().find(|k| k.2 == p).map_or(Tint::Yellow, |k| colours::known(k.0));
            let tint = match &tab.place {
                _ if tab.searching() => Tint::Blue,
                Place::Home => Tint::Orange,
                Place::Bin => Tint::Red,
                Place::Folder(p) if archive::opens(&p.to_string_lossy()) => Tint::Orange,
                Place::Folder(p) => own(p),
            };
            let at = rect(area.left + 6.0 * d, area.top, area.left + 30.0 * d, area.bottom);
            c.symbol(symbol, at, 12.0, t.tint(tint))?;
            let right = area.right - 28.0 * d;
            c.line_in(&name, rect(area.left + 34.0 * d, area.top, right, area.bottom), 13.0, open, Align::Left, ink)?;
            self.spots.push((area, Hit::Tab(i)));
            if let Some(folder) = self.tabs[i].place.folder() {
                self.drops.areas.lock().unwrap().push((area, 9.0, folder.into()));
            }
            if (open || hot || on_close) && width > 80.0 * d {
                let close =
                    rect(area.right - 27.0 * d, area.top + 5.0 * d, area.right - 5.0 * d, area.bottom - 5.0 * d);
                let shown = c.fade("close tab", close, on_close);
                c.round_box(close, 6.0, if open { t.raised } else { t.line }, shown);
                c.symbol("\u{E711}", close, 9.0, t.dim)?;
                self.spots.push((close, Hit::CloseTab(i)));
            }
            x += width;
        }
        self.button(c, rect(x, 8.0 * d, x + 30.0 * d, 36.0 * d), "\u{E710}", true, Hit::NewTab)
    }

    fn toolbar(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let (top, bottom) = ((TITLE + 7.0) * d, (TITLE + BAR - 7.0) * d);
        let mut x = 10.0 * d;
        let tab = self.tab();
        let up = tab.place != Place::Home;
        let buttons = [
            ("\u{E72B}", !tab.back.is_empty(), Hit::Back),
            ("\u{E72A}", !tab.forward.is_empty(), Hit::Forward),
            ("\u{E74A}", up, Hit::Up),
            ("\u{E72C}", true, Hit::Refresh),
        ];
        for (symbol, enabled, hit) in buttons {
            self.button(c, rect(x, top, x + 36.0 * d, bottom), symbol, enabled, hit)?;
            x += 38.0 * d;
        }
        let mut right = c.width - 10.0 * d;
        let view = if self.way.large { "\u{E8FD}" } else { "\u{E80A}" };
        for (symbol, hit) in [("\u{E713}", Hit::Settings), (view, Hit::View), ("\u{E8A1}", Hit::Preview)] {
            self.button(c, rect(right - 36.0 * d, top, right, bottom), symbol, true, hit)?;
            right -= 38.0 * d;
        }
        // the search box
        let width = ((c.width / d - SIDE) * 0.34).clamp(170.0, 340.0) * d;
        let search = rect(right - width - 4.0 * d, top, right - 4.0 * d, bottom);
        let typing = matches!(self.editing, Editing::Search);
        c.round_box(search, 9.0, t.surface, 1.0);
        c.outline(search, 9.0, if typing { t.accent } else { t.line });
        c.symbol("\u{E721}", rect(search.left + 4.0 * d, top, search.left + 32.0 * d, bottom), 13.0, t.dim)?;
        self.spots.push((search, Hit::Search));
        let mut end = search.right - 8.0 * d;
        if self.tab().searching() {
            let clear = rect(search.right - 32.0 * d, top + 4.0 * d, search.right - 4.0 * d, bottom - 4.0 * d);
            self.button(c, clear, "\u{E711}", true, Hit::ClearSearch)?;
            end = clear.left - 4.0 * d;
        }
        self.layout.search = rect(search.left + 36.0 * d, top, end, bottom);
        self.tab().search.draw(c, self.layout.search, 13.0, typing, "Search")?;

        // the address
        let address = rect(SIDE * d, top, search.left - 10.0 * d, bottom);
        let editing = matches!(self.editing, Editing::Address(_));
        c.round_box(address, 9.0, t.surface, 1.0);
        c.outline(address, 9.0, if editing { t.accent } else { t.line });
        self.spots.push((address, Hit::Address));
        self.layout.address = rect(address.left + 12.0 * d, top, address.right - 10.0 * d, bottom);
        if let Editing::Address(field) = &self.editing {
            return field.draw(c, self.layout.address, 13.0, true, "A folder");
        }
        self.crumbs(c, address)
    }

    /// Folders that go on with the address being typed, below it.
    fn suggestions(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        if !matches!(self.editing, Editing::Address(_)) || self.suggested.is_empty() {
            return Ok(());
        }
        let (field, height) = (self.layout.address, 32.0 * d);
        let (left, top) = (field.left - 12.0 * d, field.bottom + 4.0 * d);
        let all = self.suggested.len() as f32 * height + 12.0 * d;
        let area = rect(left, top, field.right + 10.0 * d, top + all);
        c.round_box(area, 10.0, t.raised, 1.0);
        c.outline(area, 10.0, t.line);
        self.spots.push((area, Hit::Card));
        for (i, path) in self.suggested.clone().iter().enumerate() {
            let y = area.top + 6.0 * d + i as f32 * height;
            let line = rect(area.left + 6.0 * d, y, area.right - 6.0 * d, y + height);
            let hit = Hit::Suggested(i);
            if self.suggested_at == Some(i) || self.hot.as_ref() == Some(&hit) {
                c.round_box(line, 7.0, t.accent, if self.suggested_at == Some(i) { 0.35 } else { 0.18 });
            }
            c.symbol("\u{E8B7}", rect(line.left, y, line.left + 30.0 * d, line.bottom), 13.0, t.tint(Tint::Yellow))?;
            let words = rect(line.left + 34.0 * d, y, line.right - 8.0 * d, line.bottom);
            c.line_in(&path.to_string_lossy(), words, 13.0, false, Align::Left, t.text)?;
            self.spots.push((line, hit));
        }
        Ok(())
    }

    /// The folders on the way here, from the right: the nearest ones matter most.
    fn crumbs(&mut self, c: &Canvas, address: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let mut parts: Vec<(String, Place)> = match self.tab().place.folder() {
            None => vec![],
            Some(folder) => {
                let above = folder.ancestors().filter(|p| !p.as_os_str().is_empty());
                above.map(|p| (name_of(p), Place::Folder(p.into()))).collect()
            }
        };
        if self.tab().place == Place::Bin {
            parts.push((Place::Bin.name(), Place::Bin));
        }
        parts.push(("Home".into(), Place::Home));
        let mut widths = Vec::new();
        let (mut used, room) = (0.0, address.right - address.left - 16.0 * d);
        for (i, part) in parts.iter().enumerate() {
            let width = c.measure(&part.0, 13.0, i == 0)? + 16.0 * d;
            if i > 0 && used + width + 16.0 * d > room {
                break;
            }
            widths.push(width.min(room));
            used += width + 16.0 * d;
        }
        let mut x = address.left + 6.0 * d;
        c.glow("path", (0.0, 0.0), Look { rgb: t.raised, alpha: 1.0, line: false, bouncy: false });
        for (i, width) in widths.iter().enumerate().rev() {
            let (name, place) = parts[i].clone();
            let area = rect(x, address.top + 4.0 * d, x + width, address.bottom - 4.0 * d);
            let hit = Hit::Go(place.clone());
            if self.hot.as_ref() == Some(&hit) || self.marked.as_ref() == Some(&place) {
                c.light("path", (0.0, 0.0), area, 6.0);
            }
            c.line_in(&name, area, 13.0, i == 0, Align::Centre, if i == 0 { t.text } else { t.dim })?;
            if let Some(folder) = place.folder() {
                self.drops.areas.lock().unwrap().push((area, 6.0, folder.into()));
            }
            self.spots.push((area, hit));
            x += width;
            if i > 0 {
                // the other folders in this one
                let arrow = rect(x, address.top + 4.0 * d, x + 16.0 * d, address.bottom - 4.0 * d);
                let hit = Hit::Below(parts[i].1.clone());
                let hot = self.hot.as_ref() == Some(&hit);
                c.round_box(arrow, 5.0, t.raised, c.fade("below", arrow, hot));
                c.symbol("\u{E76C}", arrow, 8.0, if hot { t.text } else { t.dim })?;
                self.spots.push((arrow, hit));
                x += 16.0 * d;
            }
        }
        Ok(())
    }

    fn side(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let mut places = vec![("\u{E80F}", "Home".to_string(), Place::Home, None, Tint::Orange)];
        for (name, symbol, path) in &self.known {
            places.push((symbol, name.to_string(), Place::Folder(path.clone()), None, colours::known(name)));
        }
        for path in &self.preferences.pinned {
            let path = PathBuf::from(path);
            places.push(("\u{E718}", name_of(&path), Place::Folder(path), None, Tint::Yellow));
        }
        for drive in &self.drives {
            let (symbol, tint) = drive_look(drive);
            let name = format!("{} ({})", drive.label, name_of(&drive.path));
            places.push((symbol, name, Place::Folder(drive.path.clone()), Some(drive.clone()), tint));
        }
        let here = self.tab().place.clone();
        let hot = self.hot.clone();
        let mut page = Page { canvas: c, hot, spots: Vec::new(), left: 0.0, right: 0.0, y: (TITLE + BAR) * d };
        let bottom = c.height - 52.0 * d;
        side_glow(c);
        let first_drive = places.iter().position(|p| p.3.is_some());
        for (i, (symbol, name, place, drive, tint)) in places.iter().enumerate() {
            if i > 0 && (i == 1 || Some(i) == first_drive || i == 1 + self.known.len()) {
                page.y += 9.0 * d;
            }
            let height = if drive.is_some() { 44.0 } else { 34.0 } * d;
            let area = rect(8.0 * d, page.y, (SIDE - 8.0) * d, page.y + height);
            if area.bottom > bottom {
                break;
            }
            let row = rect(area.left, area.top, area.right, area.top + 34.0 * d);
            let (open, hit) = (*place == here || self.marked.as_ref() == Some(place), Hit::Go(place.clone()));
            let hot = page.is_hot(&hit);
            if drive.is_some() {
                // the highlight goes around the bar too
                c.round_box(area, 9.0, t.raised, c.fade("drive", area, open));
            }
            page.side_item_in(row, &TabItem { symbol, name, open, action: hit }, t.tint(*tint))?;
            if hot {
                c.light("side", (0.0, 0.0), area, 9.0);
            }
            if let Some(drive) = drive {
                let used = if drive.total == 0 { 0.0 } else { 1.0 - drive.free as f32 / drive.total as f32 };
                let bar = rect(area.left + 42.0 * d, area.top + 33.0 * d, area.right - 12.0 * d, area.top + 37.0 * d);
                c.round_box(bar, 2.0, t.line, 1.0);
                page.bar(bar, used, colours::used(&t, used));
            }
            if let Some(folder) = place.folder() {
                self.drops.areas.lock().unwrap().push((area, 9.0, folder.into()));
            }
            page.y += height + 2.0 * d;
        }
        let foot = rect(8.0 * d, c.height - 44.0 * d, (SIDE - 8.0) * d, c.height - 10.0 * d);
        let open = here == Place::Bin || self.marked == Some(Place::Bin);
        let bin = TabItem { symbol: "\u{E74D}", name: crate::bin::NAME, open, action: Hit::Go(Place::Bin) };
        // nothing in the bin can be opened, so while a file is chosen for another program this has its place
        let own = TabItem { symbol: "\u{E8A7}", name: "Windows’ own", open: false, action: Hit::WindowsDialog };
        if self.pick.is_some() {
            page.side_item(foot, &own)?;
        } else {
            page.side_item_in(foot, &bin, t.tint(Tint::Red))?;
        }
        self.spots.extend(page.spots);
        Ok(())
    }

    fn home(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let area = inset(area, 24.0 * d);
        let room = area.right - area.left;
        let mut y = area.top;
        c.text("Folders", area.left, y, room, 16.0, true, t.text)?;
        y += 34.0 * d;
        let gap = 12.0 * d;
        let across = ((room + gap) / (190.0 * d + gap)).floor().max(1.0);
        let width = (room - gap * (across - 1.0)) / across;
        for (i, (name, symbol, path)) in self.known.clone().into_iter().enumerate() {
            let (column, row) = (i as f32 % across, (i as f32 / across).floor());
            let (x, top) = (area.left + column * (width + gap), y + row * 72.0 * d);
            let card = rect(x, top, x + width, top + 60.0 * d);
            self.card(c, card, Hit::Go(Place::Folder(path.clone())), &path);
            let chip = rect(x + 12.0 * d, top + 12.0 * d, x + 48.0 * d, top + 48.0 * d);
            let colour = t.tint(colours::known(name));
            c.round_box(chip, 10.0, colour, 0.18);
            c.symbol(symbol, chip, 17.0, colour)?;
            let words = rect(x + 60.0 * d, top, card.right - 8.0 * d, card.bottom);
            c.line_in(name, words, 14.0, true, Align::Left, t.text)?;
        }
        y += (self.known.len() as f32 / across).ceil() * 72.0 * d + 12.0 * d;
        c.text("Drives", area.left, y, room, 16.0, true, t.text)?;
        y += 34.0 * d;
        let across = ((room + gap) / (270.0 * d + gap)).floor().max(1.0);
        let width = (room - gap * (across - 1.0)) / across;
        for (i, drive) in self.drives.clone().into_iter().enumerate() {
            let (column, row) = (i as f32 % across, (i as f32 / across).floor());
            let (x, top) = (area.left + column * (width + gap), y + row * 98.0 * d);
            let card = rect(x, top, x + width, top + 86.0 * d);
            self.card(c, card, Hit::Go(Place::Folder(drive.path.clone())), &drive.path);
            let words = |from: f32, to: f32| rect(x + 16.0 * d, top + from * d, card.right - 16.0 * d, top + to * d);
            let name = format!("{} ({})", drive.label, name_of(&drive.path));
            let (symbol, tint) = drive_look(&drive);
            let mut line = words(10.0, 32.0);
            c.symbol(symbol, rect(line.left, line.top, line.left + 20.0 * d, line.bottom), 16.0, t.tint(tint))?;
            line.left += 30.0 * d;
            c.line_in(&name, line, 14.0, true, Align::Left, t.text)?;
            let used = if drive.total == 0 { 0.0 } else { 1.0 - drive.free as f32 / drive.total as f32 };
            c.round_box(words(40.0, 48.0), 4.0, t.raised, 1.0);
            let bar = words(40.0, 48.0);
            let filled = rect(bar.left, bar.top, bar.left + (bar.right - bar.left) * used, bar.bottom);
            c.round_box(filled, 4.0, colours::used(&t, used), 1.0);
            let free = if drive.total > 0 {
                format!("{} free of {}", text::size(drive.free), text::size(drive.total))
            } else {
                "Not connected just now".into()
            };
            c.line_in(&free, words(54.0, 76.0), 13.0, false, Align::Left, t.dim)?;
        }
        y += (self.drives.len() as f32 / across).ceil() * 98.0 * d + 12.0 * d;
        if self.pick.is_some() {
            return Ok(()); // a file is being chosen for another program
        }
        c.text("Network", area.left, y, room, 16.0, true, t.text)?;
        y += 34.0 * d;
        let ways = [
            ("\u{E8CE}", "Connect to a PC or NAS", "Its folders as a drive here", Hit::Network),
            ("\u{E72D}", "Share a folder", "With phones, Macs and other PCs", Hit::Share),
        ];
        for (i, (symbol, name, about, hit)) in ways.into_iter().enumerate() {
            let (column, row) = (i as f32 % across, (i as f32 / across).floor());
            let (x, top) = (area.left + column * (width + gap), y + row * 72.0 * d);
            let card = rect(x, top, x + width, top + 60.0 * d);
            c.round_box(card, 12.0, t.background, 1.0);
            c.round_box(card, 12.0, t.raised, c.fade("network", card, self.hot.as_ref() == Some(&hit)));
            let chip = rect(x + 12.0 * d, top + 12.0 * d, x + 48.0 * d, top + 48.0 * d);
            let colour = t.tint(Tint::Green);
            c.round_box(chip, 10.0, colour, 0.18);
            c.symbol(symbol, chip, 17.0, colour)?;
            let words = |from: f32, to: f32| rect(x + 60.0 * d, top + from * d, card.right - 8.0 * d, top + to * d);
            c.line_in(name, words(10.0, 31.0), 14.0, true, Align::Left, t.text)?;
            c.line_in(about, words(30.0, 50.0), 12.0, false, Align::Left, t.dim)?;
            self.spots.push((card, hit));
        }
        Ok(())
    }

    fn card(&mut self, c: &Canvas, area: Rect, hit: Hit, folder: &Path) {
        let t = c.theme;
        let hot = self.hot.as_ref() == Some(&hit);
        let marked = self.marked.as_ref().and_then(Place::folder) == Some(folder);
        c.round_box(area, 12.0, t.background, 1.0);
        c.round_box(area, 12.0, t.raised, c.fade("card", area, hot || marked));
        c.ring(area, 12.0, t.accent, c.fade("marked", area, marked));
        self.drops.areas.lock().unwrap().push((area, 12.0, folder.into()));
        self.spots.push((area, hit));
    }

    /// The columns' edges. A narrow window leaves out what matters least.
    fn columns(&self, area: Rect, d: f32) -> Vec<(Column, f32, f32)> {
        let room = (area.right - area.left) / d;
        let searching = self.tab().searching();
        let mut right = area.right - 14.0 * d;
        let mut columns = Vec::new();
        for (column, width, least) in [
            (Column::Size, 92.0, 0.0),
            (Column::Kind, 118.0, if searching { 860.0 } else { 620.0 }),
            (Column::Modified, 144.0, 460.0),
        ] {
            if room >= least {
                columns.push((column, right - width * d, right));
                right -= width * d;
            }
        }
        columns.push((Column::Name, area.left + 12.0 * d, right));
        columns
    }

    fn list(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let mut top = area.top;
        if self.tab().searching() {
            top = self.scope(c, area)?;
        } else if self.inside.is_some() {
            top = self.archive_bar(c, area)?;
        } else if self.tab().in_bin() {
            top = self.bin_bar(c, area)?;
        }
        let large = self.way.large && !self.tab().searching();
        let columns = self.columns(area, d);
        if !large {
            let sorted = if self.tab().searching() {
                self.tab().search_sort
            } else {
                Some((self.way.sort, self.way.descending))
            };
            let title = if self.tab().in_bin() { Column::title_in_bin } else { Column::title };
            for (column, left, right) in &columns {
                let cell = rect(*left, top, *right, top + HEADER * d);
                let hit = Hit::Column(*column);
                let shown = c.fade("column", cell, self.hot.as_ref() == Some(&hit));
                c.round_box(inset(cell, 3.0 * d), 6.0, t.raised, 0.7 * shown);
                let align = if *column == Column::Size { Align::Right } else { Align::Left };
                let mut words = rect(cell.left + 10.0 * d, cell.top, cell.right - 10.0 * d, cell.bottom);
                if let Some((_, descending)) = sorted.filter(|s| s.0 == *column) {
                    let arrow = if descending { "\u{E70D}" } else { "\u{E70E}" };
                    let width = c.measure(title(*column), 12.0, true)?;
                    let x = if align == Align::Right { words.right - 12.0 * d } else { words.left + width + 5.0 * d };
                    c.symbol(arrow, rect(x, cell.top, x + 12.0 * d, cell.bottom), 8.0, t.dim)?;
                    if align == Align::Right {
                        words.right -= 17.0 * d;
                    }
                }
                c.line_in(title(*column), words, 12.0, true, align, t.dim)?;
                self.spots.push((cell, hit));
            }
            top += HEADER * d;
            c.fill(rect(area.left, top - d.round(), area.right, top), t.line, 1.0);
        }
        let list = rect(area.left + 6.0 * d, top + 4.0 * d, area.right, area.bottom - STATUS * d);
        let count = self.tab().items.len();
        let room = list.right - list.left - 14.0 * d;
        let (across, cell) = if large {
            let across = (room / (CELL.0 * d)).floor().max(1.0);
            (across as usize, ((room / across).floor(), CELL.1 * d))
        } else {
            (1, (room, (ROW * d).round()))
        };
        let all = count.div_ceil(across) as f32 * cell.1 + 6.0 * d;
        self.layout = Layout { list, across, cell, all, name: None, ..self.layout };
        if let Some(at) = self.reveal.take() {
            let place = self.layout.item(at, 0.0);
            let (above, below) = (place.top - list.top, place.bottom - list.bottom);
            let tab = &mut self.tabs[self.at];
            tab.target = tab.target.min(above).max(below);
        }
        self.glide(c);

        let scroll = self.tab().scroll.round();
        if let Some(error) = &self.tab().error {
            c.message(list, "Can’t show this folder", error)?;
        } else if count == 0 && !self.tab().loading {
            let searching = self.tab().searching();
            let words = if searching {
                ("Nothing found", "Other words may help.")
            } else if self.tab().in_bin() {
                ("The recycle bin is empty", "Files you delete can be restored from here.")
            } else {
                ("This folder is empty", "Drop files here, or press Ctrl+V.")
            };
            c.message(list, words.0, words.1)?;
        }
        let clip = rect(area.left, top, area.right, list.bottom);
        c.clipped(clip, || -> Result<()> {
            let origin = (list.left, list.top - scroll);
            c.glow("list", origin, Look { rgb: t.raised, alpha: 0.6, line: false, bouncy: false });
            for at in self.layout.visible(count, scroll) {
                let place = self.layout.item(at, scroll);
                if large { self.cell(c, at, place)? } else { self.row(c, at, place, &columns)? }
            }
            if let Drag::Select { from, to, .. } = self.drag {
                let (x, y) = (list.left, list.top - scroll);
                let r = rect(from.0.min(to.0) + x, from.1.min(to.1) + y, from.0.max(to.0) + x, from.1.max(to.1) + y);
                c.fill(r, t.accent, 0.15);
                c.outline(r, 2.0, t.accent);
            }
            Ok(())
        })?;
        if let Some(thumb) = self.layout.thumb(scroll, d) {
            let held = matches!(self.drag, Drag::Scroll { .. }) || self.hot == Some(Hit::Scroll);
            c.round_box(thumb, 3.0, t.dim, if held { 0.9 } else { 0.4 });
            let wide = rect(list.right - 14.0 * d, list.top, list.right, list.bottom);
            self.spots.push((wide, Hit::Scroll));
        }
        self.status(c, rect(area.left + 16.0 * d, area.bottom - STATUS * d, area.right - 16.0 * d, area.bottom))
    }

    /// Everywhere or only here, above the matches. Returns where the list starts.
    fn scope(&mut self, c: &Canvas, area: Rect) -> Result<f32> {
        let (d, t) = (c.dpi, c.theme);
        let mut x = area.left + 14.0 * d;
        let (top, bottom) = (area.top + 10.0 * d, area.top + 38.0 * d);
        let place = self.tab().place.clone();
        let mut choices = vec![("Everywhere".to_string(), true)];
        choices.extend(place.folder().map(|f| (format!("In {}", name_of(f)), false)));
        for (name, everywhere) in choices {
            let chosen = self.tab().everywhere == everywhere;
            let width = (c.measure(&name, 13.0, true)? + 28.0 * d).min(260.0 * d);
            let chip = rect(x, top, x + width, bottom);
            let hit = Hit::Scope(everywhere);
            let hot = self.hot.as_ref() == Some(&hit);
            c.round_box(chip, 14.0, t.raised, 0.6 + 0.4 * c.fade("chip", chip, hot));
            c.round_box(chip, 14.0, t.accent, c.fade("chosen chip", chip, chosen));
            let ink = if chosen { t.on_accent } else { t.text };
            c.line_in(&name, inset(chip, 6.0 * d), 13.0, true, Align::Centre, ink)?;
            self.spots.push((chip, hit));
            x += width + 8.0 * d;
        }
        if self.inside.is_none() && !self.tab().instant && !matches!(self.service, service::State::Running(_)) {
            let name = "Turn on instant search";
            let width = c.measure(name, 13.0, true)? + 28.0 * d;
            let link = rect(area.right - width - 14.0 * d, top, area.right - 14.0 * d, bottom);
            if link.left > x {
                c.outline(link, 14.0, t.accent);
                c.line_in(name, link, 13.0, true, Align::Centre, t.accent)?;
                self.spots.push((link, Hit::InstantSearch));
            }
        }
        Ok(bottom + 6.0 * d)
    }

    /// Behind an item: selected, under the mouse or at the keyboard's place.
    fn behind(&self, c: &Canvas, at: usize, area: Rect) {
        let (t, tab) = (c.theme, self.tab());
        let (item, list) = (&tab.items[at], self.layout.list);
        let mut id = DefaultHasher::new();
        ("selected", &item.folder_path, &item.name).hash(&mut id);
        let selected = c.fade_of(id.finish(), tab.selected[at]);
        c.round_box(area, 7.0, t.accent, if t.dark { 0.30 } else { 0.16 } * selected);
        if self.hot_item == Some(at) && !tab.selected[at] {
            c.light("list", (list.left, list.top - tab.scroll.round()), area, 7.0);
        }
        // files can also be dropped on a ZIP archive
        let zip = || item.attributes & INSIDE == 0 && archive::opens(&item.name) && archive::can_change(&item.path());
        if item.deleted.is_none() && (item.folder || zip()) {
            // only the part that can be seen
            let seen = rect(area.left, area.top.max(list.top - 4.0 * c.dpi), area.right, area.bottom.min(list.bottom));
            if seen.bottom > seen.top {
                self.drops.areas.lock().unwrap().push((seen, 7.0, item.path()));
            }
        }
        if tab.focus == Some(at) && !tab.selected[at] {
            c.outline(inset(area, 1.0), 7.0, t.dim);
        }
    }

    /// Hidden files and those that were cut are paler.
    fn strength(&self, at: usize) -> f32 {
        let item = &self.tab().items[at];
        let cut = !self.cut.is_empty() && self.cut.contains(&item.path());
        if cut || item.attributes & HIDDEN != 0 { 0.5 } else { 1.0 }
    }

    fn row(&mut self, c: &Canvas, at: usize, area: Rect, columns: &[(Column, f32, f32)]) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        self.behind(c, at, inset(area, d));
        let strength = self.strength(at);
        let item = self.tab().items[at].clone();
        let with_folder = self.tab().searching() || self.tab().in_bin();
        for (column, left, right) in columns {
            let cell = rect(left + 10.0 * d, area.top, right - 10.0 * d, area.bottom);
            match column {
                Column::Name => {
                    let (side, y) = (20.0 * d, (area.top + area.bottom) / 2.0);
                    let icon = rect(cell.left, y - side / 2.0, cell.left + side, y + side / 2.0);
                    if let Some(image) = self.icons.get(Key::small(&item)) {
                        c.draw_image(&image, icon, strength);
                    }
                    let mut name = rect(icon.right + 10.0 * d, area.top, cell.right, area.bottom);
                    if let Some(field) = self.renaming(at) {
                        c.round_box(
                            rect(name.left - 5.0 * d, area.top + 3.0 * d, name.right, area.bottom - 3.0 * d),
                            5.0,
                            t.background,
                            1.0,
                        );
                        c.outline(
                            rect(name.left - 5.0 * d, area.top + 3.0 * d, name.right, area.bottom - 3.0 * d),
                            5.0,
                            t.accent,
                        );
                        name.right -= 6.0 * d;
                        field.draw(c, name, 13.0, true, "")?;
                        self.layout.rename = name;
                        continue;
                    }
                    if with_folder {
                        // the folder next to the name, as far as there is room
                        let width = c.measure(&item.name, 13.0, false)?.min((name.right - name.left) * 0.7);
                        let folder = rect(name.left + width + 14.0 * d, area.top, name.right, area.bottom);
                        c.line_in(&item.folder_path.to_string_lossy(), folder, 12.0, false, Align::Left, t.dim)?;
                        name.right = name.left + width + 1.0;
                    }
                    if self.tab().selected[at] {
                        let width = c.measure(&item.name, 13.0, false)? + 4.0 * d;
                        let end = (name.left + width).min(name.right);
                        self.layout.name = Some((at, rect(name.left - 4.0 * d, name.top, end, name.bottom)));
                    }
                    let ink = if strength < 1.0 { t.dim } else { t.text };
                    c.line_in(&item.name, name, 13.0, false, Align::Left, ink)?;
                }
                Column::Modified => c.line_in(&text::date(item.modified), cell, 12.5, false, Align::Left, t.dim)?,
                Column::Kind => {
                    let (x, y, r) = (cell.left + 3.5 * d, (cell.top + cell.bottom) / 2.0, 3.5 * d);
                    if let Some(tint) = colours::kind(&item) {
                        c.round_box(rect(x - r, y - r, x + r, y + r), 3.5, t.tint(tint), strength);
                    }
                    let words = rect(cell.left + 15.0 * d, cell.top, cell.right, cell.bottom);
                    c.line_in(&item.kind(), words, 12.5, false, Align::Left, t.dim)?;
                }
                Column::Size => {
                    let size = item.size.map(text::size).unwrap_or_default();
                    c.line_in(&size, cell, 12.5, false, Align::Right, t.dim)?;
                }
            }
        }
        Ok(())
    }

    fn cell(&mut self, c: &Canvas, at: usize, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        self.behind(c, at, inset(area, 3.0 * d));
        let strength = self.strength(at);
        let item = self.tab().items[at].clone();
        let side = 92.0 * d;
        let middle = (area.left + area.right) / 2.0;
        let frame = rect(middle - side / 2.0, area.top + 10.0 * d, middle + side / 2.0, area.top + 10.0 * d + side);
        // the plain icon until the preview is there
        let own = self.icons.get(Key::large(&item, side as u32));
        let plain = || self.icons.get(Key::Kind { extension: item.extension(), folder: item.folder, large: true });
        if let Some(image) = own.or_else(plain) {
            let scale = (side / image.width).min(side / image.height).min(1.0);
            let (w, h) = ((image.width * scale).round(), (image.height * scale).round());
            let (x, y) = ((middle - w / 2.0).round(), (frame.top + (side - h) / 2.0).round());
            c.draw_image(&image, rect(x, y, x + w, y + h), strength);
        }
        let name = rect(area.left + 8.0 * d, frame.bottom + d, area.right - 8.0 * d, frame.bottom + 23.0 * d);
        if let Some(field) = self.renaming(at) {
            let around = rect(name.left, name.top - d, name.right, name.bottom + 3.0 * d);
            c.round_box(around, 5.0, t.background, 1.0);
            c.outline(around, 5.0, t.accent);
            let text = rect(name.left + 4.0 * d, around.top + d, name.right - 4.0 * d, around.bottom - d);
            field.draw(c, text, 13.0, true, "")?;
            self.layout.rename = text;
            return Ok(());
        }
        if self.tab().selected[at] {
            let width = (c.measure(&item.name, 13.0, false)? + 8.0 * d).min(name.right - name.left);
            self.layout.name = Some((at, rect(middle - width / 2.0, name.top, middle + width / 2.0, name.bottom)));
        }
        let ink = if strength < 1.0 { t.dim } else { t.text };
        c.line_in(&item.name, name, 13.0, false, Align::Centre, ink)?;
        let size = item.size.map(text::size).unwrap_or_default();
        c.line_in(
            &size,
            rect(name.left, name.bottom - 3.0 * d, name.right, name.bottom + 14.0 * d),
            11.5,
            false,
            Align::Centre,
            t.dim,
        )
    }

    fn pick_bar(&mut self, c: &Canvas, content: Rect) -> Result<()> {
        let Some(pick) = &self.pick else { return Ok(()) };
        let (d, t) = (c.dpi, c.theme);
        let (folder, button) = (pick.asked.kind == Kind::Folder, pick.asked.button.clone());
        let filter = pick.asked.filters.get(pick.filter).map(|f| f.name.clone());
        let top = content.bottom + 12.0 * d;
        let left = self.word_button(c, content.right, top, "Cancel", false, Hit::Cancel)?;
        let mut left = self.word_button(c, left - 8.0 * d, top, &button, true, Hit::Choose)? - 8.0 * d;
        if let Some(name) = filter {
            let width = ((left - content.left) * 0.38).min(c.measure(&name, 12.0, false)? + 48.0 * d);
            let area = rect(left - width, top, left, top + 34.0 * d);
            let hot = c.fade("filter", area, self.hot == Some(Hit::Filter));
            c.round_box(area, 9.0, t.surface, 1.0);
            c.round_box(area, 9.0, t.raised, hot);
            let words = rect(area.left + 12.0 * d, area.top, area.right - 28.0 * d, area.bottom);
            c.line_in(&name, words, 12.0, false, Align::Left, t.text)?;
            c.symbol("\u{E70D}", rect(area.right - 28.0 * d, area.top, area.right - 4.0 * d, area.bottom), 9.0, t.dim)?;
            self.spots.push((area, Hit::Filter));
            left = area.left - 8.0 * d;
        }
        let area = rect(content.left, top, left, top + 34.0 * d);
        let writing = matches!(self.editing, Editing::Name);
        let inner = rect(area.left + 14.0 * d, area.top, area.right - 14.0 * d, area.bottom);
        self.layout.pick = inner;
        if folder {
            // the folder one is in, or the selected one
            let chosen = self.tab().chosen().find(|i| i.folder).map(|i| i.path());
            let path = chosen.or(self.tab().place.folder().map(Into::into)).unwrap_or_default();
            return c.line_in(&path.to_string_lossy(), inner, 13.0, false, Align::Left, t.text);
        }
        c.round_box(area, 9.0, t.surface, 1.0);
        c.outline(area, 9.0, if writing { t.accent } else { t.line });
        self.spots.push((area, Hit::Name));
        self.pick.as_ref().map_or(Ok(()), |p| p.name.draw(c, inner, 13.0, writing, "Name"))
    }

    fn status(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (t, tab) = (c.theme, self.tab());
        let count = tab.items.len() as u64;
        let mut words = if tab.searching() {
            let shown =
                if tab.total > count { format!(", the first {} shown", text::count(count)) } else { String::new() };
            let more = if tab.loading { ", still looking…" } else { "" };
            format!("{} found{shown}{more}", text::count(tab.total))
        } else {
            format!("{} {}", text::count(count), if count == 1 { "item" } else { "items" })
        };
        let chosen = tab.chosen().count();
        if chosen > 0 {
            words += &format!("  ·  {} selected", text::count(chosen as u64));
            let size: u64 = tab.chosen().filter_map(|i| i.size).sum();
            if size > 0 {
                words += &format!(", {}", text::size(size));
            }
        }
        c.line_in(&words, area, 12.0, false, Align::Left, t.dim)?;
        let here = tab.place.folder();
        let drive = self.drives.iter().find(|d| here.is_some_and(|h| h.starts_with(&d.path)));
        if let Some(drive) = drive {
            c.line_in(&format!("{} free", text::size(drive.free)), area, 12.0, false, Align::Right, t.dim)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_of_items() {
        let list = rect(10.0, 100.0, 330.0, 300.0);
        let l = Layout { list, across: 3, cell: (100.0, 50.0), all: 500.0, ..Default::default() };
        for at in l.visible(29, 75.0) {
            let r = l.item(at, 75.0);
            let (x, y) = (r.left + 50.0, (r.top + 25.0).clamp(list.top, list.bottom - 1.0));
            if y > r.top && y < r.bottom {
                assert_eq!(l.item_at(x, y, 75.0, 29), Some(at));
            }
        }
        assert_eq!(l.item_at(320.0, 150.0, 0.0, 29), None); // right of the last column
        assert_eq!((l.visible(29, 75.0), l.most_scroll()), (3..18, 300.0));
        let (first, last) = (l.thumb(0.0, 1.0).unwrap(), l.thumb(300.0, 1.0).unwrap());
        assert_eq!((first.top, last.bottom), (100.0, 300.0));
    }
}
