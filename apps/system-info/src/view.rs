//! Draws the window: the sections on the left, the search at the top, the lines below.

use fast_common::canvas::{Align, Canvas, Rect, rect};
use fast_common::page::{Page as Paper, TabItem};
use fast_common::text;
use fast_common::window::{BUTTONS, TITLE};
use windows::core::Result;

use crate::facts::Section;
use crate::{Hit, Page, Row, System};

const SIDE: f32 = 214.0;
const BAR: f32 = 54.0;
const ROW: f32 = 36.0;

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
        let title = rect(20.0 * d, 0.0, SIDE * d, TITLE * d);
        c.line_in("Fast System Info", title, 13.0, true, Align::Left, t.text)?;
        let mut p = Paper { canvas: c, hot: self.hot, spots: Vec::new(), left: 0.0, right: 0.0, y: (TITLE + 3.0) * d };
        let sections = Section::ALL.map(|s| (Page::Section(s), s.look().1, s.look().0));
        let pages = [(Page::Top, "\u{E734}", "At a glance")].into_iter().chain(sections);
        let searching = self.searching();
        let item = |p: &mut Paper<Hit>, (page, symbol, name): (Page, &str, &str), y: f32| {
            let area = rect(10.0 * d, y, (SIDE - 10.0) * d, y + 38.0 * d);
            let open = !searching && page == self.page;
            p.side_item(area, &TabItem { symbol, name, open, action: Hit::Page(page) })
        };
        for one in pages {
            let y = p.y;
            item(&mut p, one, y)?;
            p.y += 42.0 * d;
        }
        let y = c.height - 92.0 * d;
        item(&mut p, (Page::Settings, "\u{E713}", "Settings"), y)?;
        item(&mut p, (Page::About, "\u{EB52}", "About"), y + 42.0 * d)?;
        self.spots.extend(p.spots);
        Ok(())
    }

    fn paint_bar(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let (y, high) = (TITLE * d + 3.0 * d, 42.0 * d);
        let more = rect(c.width - 52.0 * d, y, c.width - 10.0 * d, y + high);
        c.round_box(more, 10.0, t.raised, 0.75 + 0.25 * c.fade("more", more, self.hot == Some(Hit::More)));
        c.symbol("\u{E8C8}", more, 15.0, t.text)?;
        self.spots.push((more, Hit::More));
        let area = rect(SIDE * d, y, more.left - 8.0 * d, y + high);
        c.round_box(area, 10.0, t.surface, 1.0);
        c.ring(area, 10.0, t.accent, 1.0);
        c.symbol("\u{E721}", rect(area.left + 6.0 * d, y, area.left + 38.0 * d, y + high), 15.0, t.dim)?;
        let end = area.right - 40.0 * d;
        let field = rect(area.left + 42.0 * d, y, end, y + high);
        self.words.draw(c, field, 16.0, true, "BIOS version, network card, serial number…")?;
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
            return if self.facts.is_empty() {
                c.message(area, "Looking at your PC…", "")
            } else {
                c.message(area, "Nothing found", "Try another word, such as board, driver, screen or memory.")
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
            p.title("Settings")?;
            p.theme(Hit::Theme)?;
            p.card(
                "How to search",
                "Type what you want to know: BIOS version, network controller model, screen resolution. A click on the symbol at \
                 the end of a line copies it, and so do Enter and a double click.",
                0.0,
            )?;
            p.card(
                "It only looks",
                "Nothing is written down or sent anywhere. What you copy for others can leave out names, addresses and serial \
                 numbers: the button next to the search does that.",
                0.0,
            )?;
        } else {
            p.about(
                "Fast System Info",
                "Everything about this PC",
                "windows-rs",
                self.icon.as_ref(),
                [Hit::Author, Hit::Project, Hit::Launcher],
            )?;
        }
        self.spots.extend(p.spots);
        Ok(())
    }
}
