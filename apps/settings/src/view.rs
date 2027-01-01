//! Draws the window: the sections on the left, the search at the top, the lines below.

use fast_common::canvas::{Align, Canvas, Rect, rect};
use fast_common::page::{self, Page as Paper, TabItem};
use fast_common::text;
use fast_common::window::{BUTTONS, TITLE};
use windows::core::Result;

use crate::catalog::Entry;
use crate::facts::Section;
use crate::own::Kind;
use crate::{Hit, Page, Row, Source, System};

const SIDE: f32 = 214.0;
const BAR: f32 = 54.0;
const ROW: f32 = 40.0;

impl System {
    pub fn paint(&mut self, c: &Canvas) -> Result<()> {
        self.spots.clear();
        self.notice_area = c.notice_box();
        self.paint_side(c)?;
        self.paint_bar(c)?;
        let d = c.dpi;
        let area = rect(SIDE * d, (TITLE + BAR) * d, c.width - 10.0 * d, c.height - 10.0 * d);
        if !self.searching() && matches!(self.page, Page::Settings | Page::About) {
            self.line.hide();
            return self.paint_settings(c, area);
        }
        self.paint_list(c, area)
    }

    fn paint_side(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let back = self.page.back();
        let left = if back.is_some() { 48.0 } else { 20.0 } * d;
        if let Some(page) = back {
            let (area, hit) = (rect(10.0 * d, 4.0 * d, 42.0 * d, TITLE * d - 4.0 * d), Hit::Page(page));
            c.round_box(area, 9.0, t.raised, c.fade("back", area, self.hot == Some(hit)));
            c.symbol("\u{E72B}", area, 13.0, t.text)?;
            self.spots.push((area, hit));
        }
        let about_pc = self.page.about_pc();
        let title = if about_pc { "This PC" } else { "Fast Settings" };
        c.line_in(title, rect(left, 0.0, SIDE * d, TITLE * d), 13.0, true, Align::Left, t.text)?;
        let mut p = Paper { canvas: c, hot: self.hot, spots: Vec::new(), left: 0.0, right: 0.0, y: (TITLE + 3.0) * d };
        page::side_glow(c);
        let sections = Section::ALL.map(|s| (Page::Section(s), s.look().1, s.look().0));
        let pc = [(Page::Top, "\u{E734}", "At a glance")].into_iter().chain(sections);
        let pages: Vec<(Page, &str, &str)> = if about_pc {
            pc.collect()
        } else {
            vec![
                (Page::Own, "\u{E9E9}", "Changed right here"),
                (Page::Windows, "\u{E713}", "Windows’ settings"),
                (Page::Panel, "\u{E90F}", "Control Panel"),
                (Page::Tools, "\u{EC7A}", "Tools"),
                (Page::Top, "\u{E977}", "This PC"),
            ]
        };
        let now = if matches!(self.page, Page::Group(_)) { Page::Windows } else { self.page };
        let searching = self.searching();
        let item = |p: &mut Paper<Hit>, (page, symbol, name): (Page, &str, &str), y: f32| {
            let area = rect(10.0 * d, y, (SIDE - 10.0) * d, y + 38.0 * d);
            let open = !searching && page == now;
            p.side_item(area, &TabItem { symbol, name, open, action: Hit::Page(page) })
        };
        for one in pages {
            let y = p.y;
            item(&mut p, one, y)?;
            p.y += 42.0 * d;
        }
        let y = c.height - 92.0 * d;
        item(&mut p, (Page::Settings, "\u{E115}", "Settings of this app"), y)?;
        item(&mut p, (Page::About, "\u{EB52}", "About"), y + 42.0 * d)?;
        self.spots.extend(p.spots);
        Ok(())
    }

    fn paint_bar(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let (y, high) = (TITLE * d + 3.0 * d, 42.0 * d);
        let pc = self.page.about_pc();
        let more = rect(c.width - 52.0 * d, y, c.width - 10.0 * d, y + high);
        if pc {
            c.round_box(more, 10.0, t.raised, 0.75 + 0.25 * c.fade("more", more, self.hot == Some(Hit::More)));
            c.symbol("\u{E8C8}", more, 15.0, t.text)?;
            self.spots.push((more, Hit::More));
        }
        let area = rect(SIDE * d, y, if pc { more.left - 8.0 * d } else { more.right }, y + high);
        c.round_box(area, 10.0, t.surface, 1.0);
        c.ring(area, 10.0, t.accent, 1.0);
        c.symbol("\u{E721}", rect(area.left + 6.0 * d, y, area.left + 38.0 * d, y + high), 15.0, t.dim)?;
        let end = area.right - 40.0 * d;
        let field = rect(area.left + 42.0 * d, y, end, y + high);
        self.words.draw(c, field, 16.0, true, "Dark mode, mouse speed, proxy, BIOS version…")?;
        self.spots.push((area, Hit::Words));
        if !self.words.is_empty() {
            let clear = rect(end + 4.0 * d, y + 6.0 * d, area.right - 6.0 * d, y + high - 6.0 * d);
            c.round_box(clear, 7.0, t.raised, c.fade("clear", clear, self.hot == Some(Hit::Clear)));
            c.symbol("\u{E711}", clear, 11.0, t.dim)?;
            self.spots.push((clear, Hit::Clear));
        }
        // how much was found, next to the buttons of the window
        if self.searching() && !self.rows.is_empty() {
            let place = rect(SIDE * d, 0.0, c.width - (BUTTONS + 12.0) * d, TITLE * d);
            let words = format!("{} found", text::count(self.rows.len() as u64));
            c.line_in(&words, place, 12.0, false, Align::Left, t.dim)?;
        }
        Ok(())
    }

    fn paint_list(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        c.round_box(area, 12.0, t.surface, 1.0);
        self.list_area = rect(area.left, area.top + 8.0 * d, area.right, area.bottom - 8.0 * d);
        let list = self.list_area;
        let row_high = ROW * d;
        self.fit = (((list.bottom - list.top) / row_high) as usize).max(1);
        if self.rows.is_empty() {
            self.line.hide();
            let waiting = match self.page {
                _ if self.searching() => self.facts.is_empty() || self.entries.iter().any(|e| e.is_none()),
                Page::Windows | Page::Group(_) => self.entries[Source::Windows as usize].is_none(),
                Page::Panel => self.entries[Source::Panel as usize].is_none(),
                _ => self.facts.is_empty(),
            };
            return match waiting {
                true => c.message(area, "Looking…", "The first time after an update of Windows takes some seconds."),
                false => c.message(area, "Nothing found", "Try another word, such as sound, screen, update or driver."),
            };
        }
        let count = self.rows.len();
        self.scroll = self.scroll.min(count.saturating_sub(self.fit));
        let searching = self.searching();
        let top = !searching && self.page == Page::Top;
        let wide = area.right - area.left;
        // the names, and while searching what they belong to at the end
        let names = (wide * 0.3).clamp(150.0 * d, 260.0 * d);
        let groups = if searching { (wide * 0.27).min(260.0 * d) } else { 0.0 };
        for at in self.scroll..(self.scroll + self.fit).min(count) {
            let y = list.top + (at - self.scroll) as f32 * row_high;
            let line = rect(area.left + 8.0 * d, y + d, area.right - 14.0 * d, y + row_high - d);
            let i = match &self.rows[at] {
                Row::Head(words) => {
                    let place = rect(line.left + 12.0 * d, y + 8.0 * d, line.right, y + row_high);
                    c.line_in(words, place, 14.0, true, Align::Left, t.accent)?;
                    continue;
                }
                Row::Page(page) => {
                    self.paint_page(c, at, *page, line)?;
                    continue;
                }
                Row::Entry(source, i) => {
                    let Some(entry) = self.list(*source).get(*i).cloned() else { continue };
                    self.paint_entry(c, at, &entry, line, if searching { groups } else { 0.0 })?;
                    continue;
                }
                Row::Fact(i) => *i,
            };
            let fact = &self.facts[i];
            let hit = Hit::Row(at);
            let copy = Hit::Copy(at);
            let hot = self.hot == Some(hit) || self.hot == Some(copy);
            if self.marked == Some(at) {
                c.round_box(line, 8.0, t.accent, 0.2);
            } else {
                c.round_box(line, 8.0, t.raised, 0.8 * c.fade(("row", at), line, hot));
            }
            self.spots.push((line, hit));
            let mut right = line.right - 10.0 * d;
            if hot || self.marked == Some(at) {
                let button =
                    rect(line.right - 36.0 * d, line.top + 3.0 * d, line.right - 4.0 * d, line.bottom - 3.0 * d);
                c.round_box(button, 6.0, t.raised, c.fade(("copy", at), button, self.hot == Some(copy)));
                c.symbol("\u{E8C8}", button, 13.0, t.dim)?;
                self.spots.push((button, copy));
                right = button.left - 6.0 * d;
            }
            if searching {
                let place = rect(line.right - groups, line.top, right, line.bottom);
                let words = if fact.group == fact.name { fact.section.look().0 } else { &fact.group };
                c.line_in(words, place, 12.0, false, Align::Left, t.dim)?;
                right = place.left - 12.0 * d;
            }
            let name = fact.top.filter(|_| top).unwrap_or(&fact.name);
            let left = line.left + 12.0 * d;
            c.line_in(
                name,
                rect(left, line.top, left + names - 12.0 * d, line.bottom),
                13.0,
                false,
                Align::Left,
                t.dim,
            )?;
            let value = rect(left + names, line.top, right, line.bottom);
            c.line_in(&fact.value, value, 14.0, true, Align::Left, t.text)?;
        }
        let most = count.saturating_sub(self.fit).max(1) as f32;
        let part = self.fit as f32 / count as f32;
        self.line.draw(c, list, area.right - 7.0 * d, part, self.scroll as f32 / most, t.dim);
        Ok(())
    }

    /// What is behind a line, and that it can be pressed.
    fn paint_line(&mut self, c: &Canvas, at: usize, line: Rect) {
        let (t, hit) = (c.theme, Hit::Row(at));
        if self.marked == Some(at) {
            c.round_box(line, 8.0, t.accent, 0.2);
        }
        c.round_box(line, 8.0, t.raised, 0.8 * c.fade(("row", at), line, self.hot == Some(hit)));
        self.spots.push((line, hit));
    }

    fn paint_page(&mut self, c: &Canvas, at: usize, page: usize, line: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        self.paint_line(c, at, line);
        let Some((name, count)) = self.pages.get(page) else { return Ok(()) };
        let end = rect(line.right - 30.0 * d, line.top, line.right - 8.0 * d, line.bottom);
        c.symbol("\u{E76C}", end, 11.0, t.dim)?;
        let number = rect(end.left - 60.0 * d, line.top, end.left - 4.0 * d, line.bottom);
        c.line_in(&count.to_string(), number, 12.0, false, Align::Right, t.dim)?;
        let name_area = rect(line.left + 12.0 * d, line.top, number.left, line.bottom);
        c.line_in(name, name_area, 14.0, true, Align::Left, t.text)
    }

    /// A setting: its name, where it is, and how to change it or that it opens elsewhere.
    fn paint_entry(&mut self, c: &Canvas, at: usize, entry: &Entry, line: Rect, place: f32) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        self.paint_line(c, at, line);
        let mut right = line.right - 10.0 * d;
        let middle = (line.top + line.bottom) / 2.0;
        let mut words = if place > 0.0 { entry.place.as_str() } else { "" };
        if let Some(own) = entry.own() {
            // always what Windows says now
            let now = own.read().unwrap_or_default();
            match own.kind {
                Kind::Switch(on, _) => {
                    let area = rect(right - 40.0 * d, middle - 11.0 * d, right, middle + 11.0 * d);
                    let way = c.fade("switch", area, now == on);
                    c.round_box(area, 11.0, t.raised, 1.0);
                    c.ring(area, 11.0, t.dim, 0.5 * (1.0 - way));
                    c.round_box(area, 11.0, t.accent, way);
                    let x = area.left + 11.0 * d + (area.right - area.left - 22.0 * d) * way;
                    c.circle(x, middle, 7.0 * d, if now == on { t.on_accent } else { t.dim });
                    right = area.left - 12.0 * d;
                }
                Kind::Pick(_) => {
                    let value = own.words_for(now);
                    let wide = c.measure(&value, 13.0, true)? + 38.0 * d;
                    let area = rect(right - wide, middle - 14.0 * d, right, middle + 14.0 * d);
                    c.round_box(area, 8.0, t.raised, 1.0);
                    let text = rect(area.left + 12.0 * d, area.top, area.right - 24.0 * d, area.bottom);
                    c.line_in(&value, text, 13.0, true, Align::Left, t.text)?;
                    let arrow = rect(area.right - 26.0 * d, area.top, area.right - 6.0 * d, area.bottom);
                    c.symbol("\u{E70D}", arrow, 9.0, t.dim)?;
                    right = area.left - 12.0 * d;
                }
            }
            if words.is_empty() {
                words = own.note;
            }
        } else {
            let end = rect(right - 22.0 * d, line.top, right, line.bottom);
            c.symbol("\u{E8A7}", end, 12.0, t.dim)?;
            right = end.left - 8.0 * d;
        }
        if !words.is_empty() {
            let wide = c.measure(words, 12.0, false)?.min((right - line.left) * 0.42);
            let area = rect(right - wide - d, line.top, right, line.bottom);
            c.line_in(words, area, 12.0, false, Align::Right, t.dim)?;
            right = area.left - 12.0 * d;
        }
        let name = rect(line.left + 12.0 * d, line.top, right, line.bottom);
        c.line_in(&entry.name, name, 14.0, true, Align::Left, t.text)
    }

    fn paint_settings(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let d = c.dpi;
        let mut p = Paper {
            canvas: c,
            hot: self.hot,
            spots: Vec::new(),
            left: area.left + 8.0 * d,
            right: (area.right - 8.0 * d).min(area.left + 640.0 * d),
            y: area.top + 12.0 * d,
        };
        if self.page == Page::Settings {
            p.title("Settings of this app")?;
            p.theme(Hit::Theme)?;
            p.card(
                "How to search",
                "Type what you want to change or know, from anywhere in this window: dark mode, mouse speed, BIOS version. \
                 Enter takes the first line. A letter wrong is fine.",
                0.0,
            )?;
            p.card(
                "With a switch, or with an arrow",
                "What has a switch or a choice is changed right here. The others open exactly where they are in Windows, \
                 because Windows lets no other program change them safely.",
                0.0,
            )?;
            p.card(
                "This PC",
                "It only looks. A click on the symbol at the end of a line copies it. What you copy for others can leave out \
                 names, addresses and serial numbers: the button next to the search does that.",
                0.0,
            )?;
        } else {
            p.about(
                "Fast Settings",
                "Every setting of Windows, and everything about this PC",
                "windows-rs",
                self.icon.as_ref(),
                [Hit::Author, Hit::Project, Hit::Launcher],
            )?;
        }
        self.spots.extend(p.spots);
        Ok(())
    }
}
