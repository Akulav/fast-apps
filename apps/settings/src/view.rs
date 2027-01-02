//! Draws the window: the search and the lists on the left, and what is in one of them in cards on the right.

use fast_common::canvas::{Align, CARD, CONTROL, Canvas, PANEL, Rect, inset, rect};
use fast_common::page::{self, Page as Paper, TabItem};
use fast_common::theme::Tint;
use fast_common::window::{self, NAME, TITLE};
use fast_common::{settings, text};
use windows::core::Result;

use crate::catalog::{Entry, Opens};
use crate::facts::Section;
use crate::live;
use crate::look::{self, Badge};
use crate::own::Kind;
use crate::{Hit, Over, Page, Row, Source, System};

const SIDE: f32 = 244.0;
/// How high things are, at 96 dpi.
const ROW: f32 = 46.0;
const HEAD: f32 = 32.0;
const HEADER: f32 = 92.0;
/// Between two cards.
const GAP: f32 = 14.0;
/// How many choices of a long list can be seen at once.
pub const CHOICES: usize = 9;

impl System {
    pub fn paint(&mut self, c: &Canvas) -> Result<()> {
        self.spots.clear();
        self.notice_area = c.notice_box();
        self.paint_side(c)?;
        let d = c.dpi;
        let area = rect(SIDE * d, TITLE * d, c.width, c.height);
        if self.page.about_pc() {
            let more = window::gear(c);
            c.round_box(more, CONTROL, c.theme.text, 0.1 * c.fade("more", more, self.hot == Some(Hit::More)));
            c.symbol("\u{E8C8}", more, 15.0, c.theme.text)?;
            self.spots.push((more, Hit::More));
        }
        let searching = self.searching();
        let what = (searching, if searching { String::new() } else { format!("{:?}", self.page) });
        if !searching && matches!(self.page, Page::Settings | Page::About) {
            self.line.hide();
            return self.paint_settings(c, area);
        }
        c.clipped(area, || c.arriving(&what, || self.paint_list(c, area)))
    }

    fn paint_side(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let back = self.page.back();
        if let Some(page) = back {
            let (area, hit) = (rect(8.0 * d, 3.0 * d, 42.0 * d, 37.0 * d), Hit::Page(page));
            c.round_box(area, CONTROL, t.text, 0.1 * c.fade("back", area, self.hot == Some(hit)));
            c.symbol("\u{E72B}", area, 14.0, t.text)?;
            self.spots.push((area, hit));
        }
        window::name(c, "Fast Settings", if back.is_some() { 52.0 } else { NAME })?;
        let bar = rect(8.0 * d, (TITLE + 4.0) * d, (SIDE - 8.0) * d, c.height - 8.0 * d);
        page::side_bar(c, bar);
        self.paint_search(c, rect(bar.left + 8.0 * d, bar.top + 8.0 * d, bar.right - 8.0 * d, bar.top + 44.0 * d))?;

        let about_pc = self.page.about_pc();
        let mut lists: Vec<(Page, Badge, String)> = Vec::new();
        if about_pc {
            lists.push((Page::Top, ("\u{E734}", Tint::Orange), "At a glance".into()));
            let section = |s: Section| (Page::Section(s), (s.look().1, s.tint()), s.look().0.into());
            lists.extend(Section::ALL.map(section));
        } else {
            let own = look::TOPICS_HERE.iter().enumerate();
            lists.extend(own.map(|(at, topic)| (Page::Own(at), topic.badge, topic.name.to_string())));
            lists.extend([
                (Page::Windows, ("\u{E713}", Tint::Grey), "Windows’ settings".into()),
                (Page::Panel, ("\u{E90F}", Tint::Sky), "Control Panel".into()),
                (Page::Tools, ("\u{EC7A}", Tint::Orange), "Tools".into()),
                (Page::Top, ("\u{E977}", Tint::Violet), "This PC".into()),
            ]);
        }
        let first = if about_pc { usize::MAX } else { look::TOPICS_HERE.len() };
        lists.extend([
            (Page::Settings, ("\u{E115}", Tint::Grey), "This app".into()),
            (Page::About, ("\u{EB52}", Tint::Pink), "About".into()),
        ]);
        // in a low window they move closer together
        let (top, gap) = (bar.top + 54.0 * d, 9.0 * d);
        let high = ((bar.bottom - 8.0 * d - top - 2.0 * gap) / lists.len() as f32).clamp(24.0 * d, 36.0 * d);
        let now = if matches!(self.page, Page::Group(_)) { Page::Windows } else { self.page };
        let searching = self.searching();
        let mut p = Paper { canvas: c, hot: self.hot, spots: Vec::new(), left: 0.0, right: 0.0, y: top };
        let last = lists.len() - 2;
        for (at, (page, badge, name)) in lists.iter().enumerate() {
            if at == first {
                p.y += gap;
            }
            if at == last {
                p.y = bar.bottom - 8.0 * d - 2.0 * high; // always at the bottom
            }
            let area = rect(bar.left + 8.0 * d, p.y.round(), bar.right - 8.0 * d, (p.y + high - 2.0 * d).round());
            let open = !searching && *page == now;
            p.side_badge(area, &TabItem { symbol: badge.0, name, open, action: Hit::Page(*page) }, badge.1)?;
            p.y += high;
        }
        self.spots.extend(p.spots);
        Ok(())
    }

    fn paint_search(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let searching = self.searching();
        c.round_box(area, CONTROL, if t.dark { 0x000000 } else { 0x1c1a1f }, if t.dark { 0.24 } else { 0.07 });
        c.ring(area, CONTROL, t.accent, 0.9 * c.fade("searching", area, searching));
        let (y, end) = (area.top, area.bottom);
        c.symbol("\u{E721}", rect(area.left + 4.0 * d, y, area.left + 32.0 * d, end), 13.0, t.dim)?;
        let right = area.right - if searching { 32.0 } else { 8.0 } * d;
        self.words.draw(c, rect(area.left + 34.0 * d, y, right, end), 14.0, true, "Search everything")?;
        self.spots.push((area, Hit::Words));
        if !self.words.is_empty() {
            let clear = rect(area.right - 30.0 * d, y + 5.0 * d, area.right - 4.0 * d, end - 5.0 * d);
            c.round_box(clear, 7.0, t.text, 0.12 * c.fade("clear", clear, self.hot == Some(Hit::Clear)));
            c.symbol("\u{E711}", clear, 10.0, t.dim)?;
            self.spots.push((clear, Hit::Clear));
        }
        Ok(())
    }

    /// What is at the top of a page: its symbol, its name, and a few words.
    fn header(&self) -> Option<(Badge, String, String)> {
        let some = |badge, name: &str, words: &str| Some((badge, name.to_string(), words.to_string()));
        match self.page {
            _ if self.searching() => None,
            Page::Own(at) => {
                let topic = look::TOPICS_HERE.get(at)?;
                some(topic.badge, topic.name, topic.words)
            }
            Page::Windows => {
                some(("\u{E713}", Tint::Grey), "Windows’ settings", "They open right where they are in Windows")
            }
            Page::Group(page) => {
                let page = self.pages.get(page)?;
                let words = if page.count == 1 { "1 setting".into() } else { format!("{} settings", page.count) };
                some(page.badge, look::short(&page.name), &format!("{words}. They open in Windows."))
            }
            Page::Panel => {
                some(("\u{E90F}", Tint::Sky), "Control Panel", "Everything Windows has kept from earlier days")
            }
            Page::Tools => some(("\u{EC7A}", Tint::Orange), "Tools", "The windows that are hard to find otherwise"),
            Page::Top => {
                some(("\u{E977}", Tint::Violet), "This PC", "What is asked for most. A click on the symbol copies it.")
            }
            Page::Section(s) => some((s.look().1, s.tint()), s.look().0, "A click on the symbol copies a line"),
            Page::Settings | Page::About => None,
        }
    }

    /// Where every line goes, in units of 96 dpi from the top of the page.
    pub fn place_rows(&mut self) {
        let mut y = if self.searching() { 4.0 } else { HEADER };
        self.places.clear();
        for (at, row) in self.rows.iter().enumerate() {
            let high = if matches!(row, Row::Head(_)) {
                y += if at > 0 { GAP } else { 0.0 };
                HEAD
            } else {
                ROW
            };
            self.places.push((y, y + high));
            y += high;
        }
        self.long = y + 20.0;
    }

    fn paint_list(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        self.place_rows();
        self.view = (area.bottom - area.top) / d;
        self.scroll = self.scroll.clamp(0.0, self.most());
        self.shown = if std::mem::take(&mut self.jump) { self.scroll } else { c.glide(self.shown, self.scroll) };
        let (left, right) = page::middle(c, SIDE * d, 760.0);
        let top = area.top - self.shown * d;
        if let Some((badge, name, words)) = self.header() {
            let side = (56.0 * d).round();
            let tile = rect(left, (top + 10.0 * d).round(), left + side, (top + 10.0 * d).round() + side);
            c.badge(badge.0, tile, badge.1)?;
            let x = tile.right + 16.0 * d;
            c.line_in(&name, rect(x, tile.top + 2.0 * d, right, tile.top + 34.0 * d), 24.0, true, Align::Left, t.text)?;
            let below = rect(x, tile.top + 33.0 * d, right, tile.top + 55.0 * d);
            c.line_in(&words, below, 13.0, false, Align::Left, t.dim)?;
        }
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
        let (from, to) = (self.shown, self.shown + self.view);
        let mut at = 0;
        while at < self.rows.len() {
            let (y, end) = self.places[at];
            if let Row::Head(words) = &self.rows[at] {
                if end > from && y < to {
                    let place = rect(left + 14.0 * d, top + y * d, right, top + (end - 4.0) * d);
                    c.line_in(words, place, 13.0, true, Align::Left, t.dim)?;
                }
                at += 1;
                continue;
            }
            // all lines up to the next heading lie on one card
            let next = (at..self.rows.len()).find(|i| matches!(self.rows[*i], Row::Head(_))).unwrap_or(self.rows.len());
            let card_end = self.places[next - 1].1;
            if card_end > from && y < to {
                // a very long one only as far as it can be seen
                let (a, b) = (y.max(from - 40.0), card_end.min(to + 40.0));
                c.card(rect(left, (top + a * d).round(), right, (top + b * d).round()), CARD);
            }
            for row in at..next {
                let (y, end) = self.places[row];
                if end <= from || y >= to {
                    continue;
                }
                let line = rect(left, (top + y * d).round(), right, (top + end * d).round());
                let text = self.paint_row(c, row, line, area.top)?;
                if row + 1 < next {
                    c.fill(rect(text, line.bottom - 1.0, right - 12.0 * d, line.bottom), t.text, 0.075);
                }
            }
            at = next;
        }
        let most = self.most().max(1.0);
        let bar = rect(area.left, area.top + 4.0 * d, area.right, area.bottom - 8.0 * d);
        self.line.draw(c, bar, c.width - 8.0 * d, self.view / self.long, self.shown / most, t.dim);
        Ok(())
    }

    /// One line. Returns where its text begins.
    fn paint_row(&mut self, c: &Canvas, at: usize, line: Rect, top: f32) -> Result<f32> {
        let (d, t) = (c.dpi, c.theme);
        let (hit, copy) = (Hit::Row(at), Hit::Copy(at));
        let hot = self.hot == Some(hit) || self.hot == Some(copy);
        let inner = inset(line, 3.0 * d);
        if self.marked == Some(at) {
            c.round_box(inner, CONTROL, t.accent, 0.22);
        }
        c.round_box(inner, CONTROL, t.text, 0.06 * c.fade(("row", at), Rect::default(), hot));
        // what is scrolled away can't be pressed
        self.spots.push((rect(line.left, line.top.max(top), line.right, line.bottom), hit));
        let searching = self.searching();
        let begin = line.left + 14.0 * d;
        let badge = |badge: Badge| {
            let side = (28.0 * d).round();
            let y = ((line.top + line.bottom - side) / 2.0).round();
            c.badge(badge.0, rect(begin, y, begin + side, y + side), badge.1)?;
            Ok::<_, windows::core::Error>(begin + side + 12.0 * d)
        };
        match self.rows[at] {
            Row::Head(_) => Ok(begin),
            Row::Page(page) => {
                let Some(page) = self.pages.get(page) else { return Ok(begin) };
                let left = badge(page.badge)?;
                let end = rect(line.right - 30.0 * d, line.top, line.right - 10.0 * d, line.bottom);
                c.symbol("\u{E76C}", end, 11.0, t.dim)?;
                let number = rect(end.left - 60.0 * d, line.top, end.left - 4.0 * d, line.bottom);
                c.line_in(&page.count.to_string(), number, 13.0, false, Align::Right, t.dim)?;
                let name = rect(left, line.top, number.left, line.bottom);
                c.line_in(look::short(&page.name), name, 14.0, false, Align::Left, t.text)?;
                Ok(left)
            }
            Row::Entry(source, i) => {
                let Some(entry) = self.list(source).get(i).cloned() else { return Ok(begin) };
                let left = badge(look::entry(&entry))?;
                self.paint_entry(c, &entry, line, left)?;
                Ok(left)
            }
            Row::Fact(i) => {
                let fact = &self.facts[i];
                let left = if searching || self.page == Page::Top {
                    badge((fact.section.look().1, fact.section.tint()))?
                } else {
                    begin
                };
                let mut right = line.right - 14.0 * d;
                if hot || self.marked == Some(at) {
                    let (y, half) = ((line.top + line.bottom) / 2.0, 15.0 * d);
                    let button = rect(line.right - 8.0 * d - 2.0 * half, y - half, line.right - 8.0 * d, y + half);
                    c.round_box(button, 8.0, t.text, 0.12 * c.fade(("copy", at), button, self.hot == Some(copy)));
                    c.symbol("\u{E8C8}", button, 13.0, t.dim)?;
                    self.spots.push((button, copy));
                    right = button.left - 6.0 * d;
                }
                let top = !searching && self.page == Page::Top;
                let name = fact.top.filter(|_| top).unwrap_or(&fact.name);
                let wide = c.measure(name, 14.0, false)?.min((line.right - left) * 0.45);
                let middle = left + (line.right - left) * 0.45;
                let words = rect(left, line.top, if searching { middle } else { left + wide + d }, line.bottom);
                let place = if fact.group == fact.name { fact.section.look().0 } else { &fact.group };
                self.two_lines(c, words, name, if searching { place } else { "" })?;
                let value = rect(words.right + 16.0 * d, line.top, right, line.bottom);
                c.line_in(&fact.value, value, 14.0, false, Align::Right, if top { t.text } else { t.dim })?;
                Ok(left)
            }
        }
    }

    /// A name, and below it a few small words if there are any.
    fn two_lines(&self, c: &Canvas, area: Rect, name: &str, words: &str) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        if words.is_empty() {
            return c.line_in(name, area, 14.0, false, Align::Left, t.text);
        }
        let middle = (area.top + area.bottom) / 2.0;
        let upper = rect(area.left, middle - 18.0 * d, area.right, middle + 2.0 * d);
        c.line_in(name, upper, 14.0, false, Align::Left, t.text)?;
        let lower = rect(area.left, middle + 1.0 * d, area.right, middle + 17.0 * d);
        c.line_in(words, lower, 11.5, false, Align::Left, t.dim)
    }

    /// A setting: its name, where it is, and how to change it or that it opens elsewhere.
    fn paint_entry(&self, c: &Canvas, entry: &Entry, line: Rect, left: f32) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let mut right = line.right - 14.0 * d;
        let middle = (line.top + line.bottom) / 2.0;
        let whole = matches!(entry.opens, Opens::Panel(_)) && !entry.whole();
        let mut words = if self.searching() || whole { look::short(&entry.place) } else { "" };
        let wanted = self.changing(entry);
        if let Some(own) = entry.own() {
            // always what Windows says now
            let now = wanted.as_ref().and_then(|w| w.parse().ok()).or_else(|| own.read()).unwrap_or_default();
            match own.kind {
                Kind::Switch(on, _) => {
                    let area = rect(right - 42.0 * d, middle - 12.0 * d, right, middle + 12.0 * d);
                    c.switch(area, c.fade(("switch", own.id), Rect::default(), now == on));
                    right = area.left - 12.0 * d;
                }
                Kind::Pick(_) => {
                    let value = own.words_for(now);
                    let wide = c.measure(&value, 13.0, false)? + 38.0 * d;
                    let area = rect(right - wide, middle - 14.0 * d, right, middle + 14.0 * d);
                    c.round_box(area, 8.0, t.text, 0.09);
                    let text = rect(area.left + 12.0 * d, area.top, area.right - 24.0 * d, area.bottom);
                    c.line_in(&value, text, 13.0, false, Align::Left, t.text)?;
                    let arrow = rect(area.right - 26.0 * d, area.top, area.right - 6.0 * d, area.bottom);
                    c.symbol("\u{E70D}", arrow, 9.0, t.dim)?;
                    right = area.left - 12.0 * d;
                }
            }
            if words.is_empty() {
                words = own.note;
            }
        } else if let Some(live) = entry.live() {
            // what was chosen is shown at once, and that it isn't there yet
            let live = &wanted.as_ref().map_or_else(|| live.clone(), |to| live.with(to));
            match &live.kind {
                live::Kind::Switch(on) => {
                    let area = rect(right - 42.0 * d, middle - 12.0 * d, right, middle + 12.0 * d);
                    c.switch(area, c.fade(("switch", &live.id), Rect::default(), *on));
                    right = area.left - 12.0 * d;
                }
                kind => {
                    let value = live.shown();
                    // what is written can be as long as it likes
                    let most = (right - left) * if matches!(kind, live::Kind::Words(_)) { 0.55 } else { 0.5 };
                    let wide = (c.measure(&value, 13.0, false)? + 38.0 * d).min(most);
                    let area = rect(right - wide, middle - 14.0 * d, right, middle + 14.0 * d);
                    c.round_box(area, 8.0, t.text, 0.09);
                    let text = rect(area.left + 12.0 * d, area.top, area.right - 24.0 * d, area.bottom);
                    c.line_in(&value, text, 13.0, false, Align::Left, t.text)?;
                    let symbol = match kind {
                        live::Kind::Pick(..) => "\u{E70D}",
                        live::Kind::Picture(_) => "\u{E8B9}",
                        _ => "\u{E70F}",
                    };
                    let arrow = rect(area.right - 26.0 * d, area.top, area.right - 6.0 * d, area.bottom);
                    c.symbol(symbol, arrow, if symbol == "\u{E70D}" { 9.0 } else { 11.0 }, t.dim)?;
                    right = area.left - 12.0 * d;
                }
            }
            if words.is_empty() {
                words = entry.live().map_or("", |l| l.note);
            }
        } else {
            let end = rect(right - 20.0 * d, line.top, right, line.bottom);
            c.symbol("\u{E8A7}", end, 12.0, t.dim)?;
            right = end.left - 8.0 * d;
        }
        let words = if wanted.is_some() { "One moment…" } else { words };
        self.two_lines(c, rect(left, line.top, right, line.bottom), &entry.name, words)
    }

    /// What lies over the page: a field or a long list, or the question if a new picture can be seen.
    pub fn paint_over(&mut self, c: &Canvas) -> Result<()> {
        let Some(over) = &mut self.over else { return Ok(()) };
        let (d, t) = (c.dpi, c.theme);
        self.spots.clear(); // nothing behind it answers
        c.fill(rect(0.0, 0.0, c.width, c.height), 0x000000, if t.dark { 0.45 } else { 0.25 });
        let wide = 520.0 * d;
        let left = ((c.width - wide) / 2.0).round();
        let panel = |high: f32| {
            let top = ((c.height - high * d) / 2.0).round();
            let area = rect(left, top, left + wide, top + high * d);
            c.panel(area, PANEL);
            area
        };
        let mut p = Paper { canvas: c, hot: self.hot, spots: Vec::new(), left: 0.0, right: 0.0, y: 0.0 };
        match over {
            Over::Keep { left: seconds, .. } => {
                let area = panel(150.0);
                let line = |y: f32, high: f32| {
                    rect(area.left + 24.0 * d, area.top + y * d, area.right - 24.0 * d, area.top + (y + high) * d)
                };
                c.line_in("Can you see everything?", line(20.0, 28.0), 18.0, true, Align::Left, t.text)?;
                let words = format!("Otherwise it is as before in {seconds} seconds.");
                c.line_in(&words, line(52.0, 22.0), 13.0, false, Align::Left, t.dim)?;
                let y = area.bottom - 50.0 * d;
                let x = area.right - 24.0 * d - p.button_width("Keep it")? - p.button_width("As before")? - 10.0 * d;
                let x = p.button("As before", x, y, false, Hit::No)?;
                p.button("Keep it", x, y, true, Hit::Keep)?;
            }
            Over::Ask { live, field, scroll, marked, why } => {
                let all = Self::fitting(live, field);
                let long = matches!(live.kind, live::Kind::Pick(..));
                let area = panel(if long { 132.0 + CHOICES as f32 * 34.0 } else { 190.0 });
                let line = |y: f32, high: f32| {
                    rect(area.left + 24.0 * d, area.top + y * d, area.right - 24.0 * d, area.top + (y + high) * d)
                };
                c.line_in(&live.name, line(18.0, 28.0), 18.0, true, Align::Left, t.text)?;
                let bar = line(56.0, 36.0);
                c.field(bar, true);
                p.spots.push((bar, Hit::Typing));
                let inner = rect(bar.left + 12.0 * d, bar.top, bar.right - 12.0 * d, bar.bottom);
                field.draw(c, inner, 14.0, true, if long { "Find" } else { "Nothing" })?;
                if long {
                    *scroll = (*scroll).min(all.len().saturating_sub(CHOICES));
                    for (at, (value, words)) in all.iter().enumerate().skip(*scroll).take(CHOICES) {
                        let row = line(104.0 + (at - *scroll) as f32 * 34.0, 32.0);
                        let hot = self.hot == Some(Hit::Choose(at));
                        c.round_box(row, CONTROL, t.accent, if at == *marked { 0.22 } else { 0.0 });
                        c.round_box(row, CONTROL, t.text, if hot { 0.08 } else { 0.0 });
                        let text = rect(row.left + 12.0 * d, row.top, row.right - 34.0 * d, row.bottom);
                        c.line_in(words, text, 13.0, false, Align::Left, t.text)?;
                        if live.value() == *value {
                            c.symbol(
                                "\u{E73E}",
                                rect(row.right - 32.0 * d, row.top, row.right - 8.0 * d, row.bottom),
                                12.0,
                                t.accent,
                            )?;
                        }
                        p.spots.push((row, Hit::Choose(at)));
                    }
                    if all.is_empty() {
                        c.line_in(
                            "Nothing has these words in it.",
                            line(104.0, 32.0),
                            13.0,
                            false,
                            Align::Left,
                            t.dim,
                        )?;
                    }
                } else {
                    let (words, ink) = match &**why {
                        "" if live.group == "Environment variables" && live.name == "Add one" => {
                            ("Such as NAME=value", t.dim)
                        }
                        "" if live.group == "Environment variables" => {
                            ("Empty: it is deleted. Ctrl+Z brings it back.", t.dim)
                        }
                        "" if live.id.starts_with("network:dns-hand") => {
                            ("Such as 1.1.1.1, 8.8.8.8. Empty: automatic, from the router", t.dim)
                        }
                        "" => (live.note, t.dim),
                        why => (why, t.bad),
                    };
                    c.line_in(words, line(98.0, 22.0), 12.0, false, Align::Left, ink)?;
                    let y = area.bottom - 50.0 * d;
                    let x = area.right - 24.0 * d - p.button_width("Cancel")? - p.button_width("Save")? - 10.0 * d;
                    let x = p.button("Cancel", x, y, false, Hit::No)?;
                    p.button("Save", x, y, true, Hit::Save)?;
                }
            }
        }
        self.spots = p.spots;
        Ok(())
    }

    fn paint_settings(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let d = c.dpi;
        let (left, right) = page::middle(c, SIDE * d, 720.0);
        let mut p = Paper { canvas: c, hot: self.hot, spots: Vec::new(), left, right, y: area.top + 12.0 * d };
        let (page, icon) = (self.page, self.icon.as_ref());
        c.arriving((false, format!("{page:?}")), || {
            if page == Page::About {
                return p.about(
                    "Fast Settings",
                    "Every setting of Windows, and everything about this PC",
                    "windows-rs",
                    icon,
                    [Hit::Author, Hit::Project, Hit::Launcher],
                );
            }
            p.title("Settings of this app")?;
            p.setting(&settings::SETTINGS_INSTEAD, crate::instead::is_on() as u32, |_| Hit::Instead)?;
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
                 names, addresses and serial numbers: the button at the top right does that.",
                0.0,
            )
            .map(|_| ())
        })?;
        self.spots.extend(p.spots);
        Ok(())
    }
}

/// How many were found, as the heading over them.
pub fn found(count: usize) -> String {
    if count == 1 { "1 found".into() } else { format!("{} found", text::count(count as u64)) }
}
