//! Draws the window: the tabs, the text, the line at the bottom, and what lies over them.

use std::ops::Range;

use fast_common::canvas::{Align, CARD, CONTROL, Canvas, PANEL, Rect, inset, mix, moved, rect};
use fast_common::glow::Look;
use fast_common::notepad;
use fast_common::page::{Page, TabItem};
use fast_common::settings::{KEEP, NUMBERS, SPACES, Setting, TAB, WRAP};
use fast_common::text::{Field, count, plural, size};
use fast_common::theme::Tint;
use fast_common::window::{self, TITLE};
use windows::core::Result;

use crate::cells;
use crate::doc::Doc;
use crate::lang::{self, Kind, Spans};
use crate::layout::{self, Row};
use crate::{Finder, Focus, Hit, Notepad, Panel, Section, needs_saving, percent};

pub const SETTINGS: [Setting; 5] = [WRAP, NUMBERS, SPACES, TAB, KEEP];
/// The line at the bottom.
const FOOT: f32 = 32.0;
/// How many letters are drawn as one piece: a long row is drawn only where it is seen.
const PIECE: usize = 256;
/// As far around the caret the other bracket is looked for.
const NEAR: usize = 64 * 1024;

const KEYS: &[(&str, &str)] = &[
    ("Ctrl+N, Ctrl+W", "A new tab, close this one"),
    ("Ctrl+Shift+T", "The tab that was closed last"),
    ("Ctrl+Tab", "The next tab"),
    ("Ctrl+F, Ctrl+H", "Find, replace"),
    ("F3, Shift+F3", "The next place, the one before"),
    ("Ctrl+G", "Go to a line, or to a line and column: 120:8"),
    ("Ctrl+D", "The line, or what is selected, once more"),
    ("Ctrl+L", "Delete the line"),
    ("Ctrl+Shift+↑ ↓", "Move the line up or down"),
    ("Ctrl+J", "Join lines"),
    ("Ctrl+Q", "Make a comment of the lines, and back"),
    ("Ctrl+U, Ctrl+Shift+U", "Small letters, capital letters"),
    ("Ctrl+Shift+D", "Select the next place that says the same too"),
    ("Ctrl+click", "One more caret"),
    ("Alt+Shift+↑ ↓", "One more caret above or below"),
    ("Alt and the mouse", "Select a box"),
    ("Alt+Z", "Long lines go on below, or not"),
    ("Ctrl+wheel, Ctrl+0", "Larger or smaller letters, and back"),
    ("Shift+wheel", "Sideways"),
    ("F5", "Date and time"),
];

/// How a character is drawn: with its neighbours, with those of its script, or alone in its cells, as its font may have
/// another width.
fn script(c: char) -> u8 {
    match c as u32 {
        0x20..0x590 | 0x1e00..0x2000 | 0x2010..0x2028 | 0x20ac | 0x2190..0x2194 | 0x2500..0x25a0 => 0,
        0x590..0x1100 => 1,
        _ => 2,
    }
}

/// A part of a row that is drawn at once.
#[derive(Default)]
struct Piece {
    cell: usize,
    script: u8,
    text: String,
    units: u32,
    colours: Vec<(u32, u32, u32)>,
}

impl Piece {
    fn push(&mut self, c: char, times: usize, rgb: Option<u32>) {
        let from = self.units;
        for _ in 0..times {
            self.text.push(c);
        }
        self.units += (c.len_utf16() * times) as u32;
        let Some(rgb) = rgb else { return };
        match self.colours.last_mut() {
            Some(last) if last.1 == from && last.2 == rgb => last.1 = self.units,
            _ => self.colours.push((from, self.units, rgb)),
        }
    }
}

/// Cuts a row into pieces, and leaves out those beside `seen`. `colour`: that of each place, if it isn't the usual.
fn pieces(row: &str, seen: &Range<usize>, mut colour: impl FnMut(usize) -> Option<u32>) -> Vec<Piece> {
    let (mut all, mut now, mut cell) = (Vec::new(), Piece::default(), 0);
    let mut end = |piece: Piece, to: usize| {
        if !piece.text.is_empty() && piece.cell < seen.end && to > seen.start {
            all.push(piece);
        }
    };
    for (at, c, wide) in cells::steps(row, layout::TAB) {
        let kind = if c == '\t' { 0 } else { script(c) };
        if wide > 0 && (kind != now.script || kind == 2 || cell / PIECE != now.cell / PIECE) {
            end(std::mem::replace(&mut now, Piece { cell, script: kind, ..Piece::default() }), cell);
        }
        match c {
            '\t' => now.push(' ', wide, None),
            // signs that can't be seen have pictures
            '\0'..' ' => now.push(char::from_u32(0x2400 + c as u32).unwrap_or(' '), 1, Some(0xd06060)),
            _ => now.push(c, 1, colour(at)),
        }
        cell += wide;
    }
    end(now, cell);
    all
}

/// Dots where spaces are, and arrows for tabs.
fn blanks(row: &str, seen: &Range<usize>) -> String {
    let (mut all, mut cell) = (String::new(), 0);
    for (_, c, wide) in cells::steps(row, layout::TAB) {
        for i in cell..cell + wide {
            if seen.contains(&i) {
                all.push(match c {
                    ' ' => '·',
                    '\t' if i == cell => '→',
                    _ => ' ',
                });
            }
        }
        cell += wide;
    }
    all.truncate(all.trim_end().len());
    all
}

impl Notepad {
    pub fn tab_left(&self) -> f32 {
        self.editor.whole.left + 38.0 * self.editor.whole.left / 8.0
    }

    pub fn paint(&mut self, c: &Canvas) -> Result<()> {
        self.spots.clear();
        if let Some(section) = self.section {
            return self.paint_settings(c, section);
        }
        let d = c.dpi;
        self.editor.whole = rect(8.0 * d, (TITLE + 4.0) * d, c.width - 8.0 * d, c.height - FOOT * d);
        self.paint_tabs(c)?;
        self.paint_text(c)?;
        self.paint_foot(c)?;
        self.paint_finder(c)?;
        self.paint_panel(c)
    }

    fn button(&mut self, c: &Canvas, area: Rect, symbol: &str, hit: Hit) -> Result<()> {
        let shown = c.fade("button", area, self.hot == Some(hit));
        c.round_box(inset(area, 4.0 * (1.0 - shown) * c.dpi), 8.0, c.theme.raised, shown);
        c.symbol(symbol, area, 14.0, c.theme.text)?;
        self.spots.push((area, hit));
        Ok(())
    }

    fn paint_tabs(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let gear = window::gear(c);
        self.button(c, rect(8.0 * d, 4.0 * d, 42.0 * d, 36.0 * d), "\u{E700}", Hit::Menu)?;
        let search = rect(gear.left - 36.0 * d, gear.top, gear.left - 2.0 * d, gear.bottom);
        let left = self.tab_left();
        let many = self.docs.len() as f32 * 96.0 * d > search.left - 38.0 * d - left;
        let list = if many { 34.0 * d } else { 0.0 };
        let room = search.left - 38.0 * d - list - left;
        // with very many only as many as can still be read
        let wide = (room / self.docs.len() as f32).clamp((96.0 * d).min(room), 210.0 * d);
        let fit = ((room / wide) as usize).max(1);
        // those that were there stay, as long as the open one is among them
        let last = self.docs.len().saturating_sub(fit);
        let first = self.first_tab.clamp((self.at + 1).saturating_sub(fit), self.at).min(last);
        self.tab_width = wide;
        self.first_tab = first;
        let mut x = left;
        c.glow("tabs", (0.0, 0.0), Look { rgb: t.raised, alpha: 0.6, line: false, bouncy: false });
        for i in first..self.docs.len().min(first + fit) {
            let area = rect(x, 4.0 * d, x + wide - 4.0 * d, 36.0 * d);
            let open = i == self.at;
            let (hot, on_close) = (self.hot == Some(Hit::Tab(i)), self.hot == Some(Hit::CloseTab(i)));
            if hot || on_close {
                c.light("tabs", (0.0, 0.0), area, 9.0);
            }
            c.card_shown(area, CONTROL, 1.6 * c.fade("tab", area, open));
            let (name, unsaved) = (self.docs[i].title(), needs_saving(&self.docs[i]));
            let ink = if open { t.text } else { t.dim };
            let words = rect(area.left + 12.0 * d, area.top, area.right - 28.0 * d, area.bottom);
            c.line_in(&name, words, 13.0, open, Align::Left, ink)?;
            self.spots.push((area, Hit::Tab(i)));
            let close = rect(area.right - 27.0 * d, area.top + 5.0 * d, area.right - 5.0 * d, area.bottom - 5.0 * d);
            let can_close = (open || hot || on_close) && wide > 76.0 * d;
            if can_close && (on_close || !unsaved) {
                c.round_box(close, 6.0, if open { t.raised } else { t.line }, c.fade("close tab", close, on_close));
                c.symbol("\u{E711}", close, 9.0, t.dim)?;
            } else if unsaved {
                c.circle((close.left + close.right) / 2.0, (close.top + close.bottom) / 2.0, 3.5 * d, t.accent);
            }
            if can_close {
                self.spots.push((close, Hit::CloseTab(i)));
            }
            x += wide;
        }
        self.button(c, rect(x, 5.0 * d, x + 30.0 * d, 35.0 * d), "\u{E710}", Hit::New)?;
        if many {
            self.button(c, moved(search, -34.0 * d, 0.0), "\u{E70D}", Hit::Tabs)?;
        }
        self.button(c, search, "\u{E721}", Hit::Search)?;
        self.button(c, gear, "\u{E713}", Hit::Settings)
    }

    fn paint_text(&mut self, c: &Canvas) -> Result<()> {
        let (d, t, whole) = (c.dpi, c.theme, self.editor.whole);
        c.card(whole, CARD);
        let doc = &mut self.docs[self.at];
        if doc.loading {
            return c.message(whole, "Reading…", &doc.title());
        }
        let mut top = whole.top + 6.0 * d;
        if doc.outside {
            top += 44.0 * d;
        }
        // ---- where everything is ----
        let e = &mut self.editor;
        let letters = e.size as f32;
        e.mono = c.mono(letters)?;
        let (cell, line) = (e.mono.cell, e.mono.line);
        let digits = doc.text.lines().to_string().len().max(3) as f32;
        let gutter = if e.numbers { (digits * cell + 26.0 * d).round() } else { 14.0 * d };
        e.area = rect(whole.left + gutter, top, whole.right - 16.0 * d, whole.bottom - 6.0 * d);
        let area = e.area;
        e.fit = ((area.bottom - area.top) / line).floor().max(1.0) as usize;
        e.cells = ((area.right - area.left) / cell).floor().max(1.0) as usize;
        e.settle(doc);
        if e.wrap {
            doc.left = 0.0;
        } else {
            let most = (e.widest as f32 + 4.0) * cell - (area.right - area.left);
            doc.left = doc.left.min(most.max(0.0));
        }
        e.shift = c.glide(e.shift / d, 0.0) * d;
        let above = (e.shift.max(0.0) / line).ceil() as isize;
        let (first, moved) = e.layout.step(doc, doc.top, -above);
        let count = e.fit + 2 + (e.shift.abs() / line).ceil() as usize;
        let mut rows: Vec<(Row, f32)> = Vec::with_capacity(count);
        let (mut row, mut y) = (first, area.top + e.shift + moved as f32 * line);
        for _ in 0..count {
            rows.push((row, y));
            let (next, moved) = e.layout.step(doc, row, 1);
            if moved == 0 {
                break;
            }
            (row, y) = (next, y + line);
        }
        // ---- what is marked in it ----
        let seen = (doc.left / cell) as usize..((doc.left + area.right - area.left) / cell) as usize + 2;
        let writing = self.focus == Focus::Text && self.panel.is_none();
        let main = doc.main();
        let carets = c.caret((doc.id, doc.version, main.head, main.anchor, doc.sels.len())) && writing;
        let brackets = brackets(doc);
        let same = same_word(doc);
        let found = doc.found.as_ref().filter(|f| f.version == doc.version && self.finder.is_some());
        let caret_line = e.layout.place(doc, main.head).0.0;
        let clip = rect(whole.left + 1.0, top - 6.0 * d, whole.right - 1.0, whole.bottom - 1.0);
        e.widest = 0;
        c.clipped(clip, || -> Result<()> {
            for &((number, row), y) in &rows {
                let laid = e.layout.line(doc, number);
                let part = laid.row(row);
                let words = &laid.words[part.clone()];
                let (from, last) = (laid.range.start + part.start, row + 1 == laid.starts.len());
                let to = from + part.len();
                let wide = cells::cell_of(words, words.len(), layout::TAB);
                e.widest = e.widest.max(wide);
                let x = |cells: f32| area.left - doc.left + cells * cell;
                let at = |place: usize| cells::cell_of(words, place.clamp(from, to) - from, layout::TAB) as f32;
                let text = rect(area.left - 2.0 * d, clip.top, clip.right, clip.bottom);
                let mark = |range: &Range<usize>, more: f32, rgb: u32, a: f32| {
                    let (a_x, b_x) = (x(at(range.start)), x(at(range.end) + more));
                    c.clipped(text, || c.fill(rect(a_x.round(), y, b_x.round(), y + line), rgb, a));
                };
                if number == caret_line && main.is_empty() {
                    c.fill(rect(clip.left, y, clip.right, y + line), t.text, 0.04);
                }
                for word in same_in(words, &same, from) {
                    mark(&word, 0.0, t.text, 0.13);
                }
                if let Some(found) = found {
                    for place in found.within(&(from..to.max(from + 1))) {
                        mark(place, 0.0, t.tint(Tint::Yellow), 0.34);
                    }
                }
                let begin = doc.sels.partition_point(|s| s.range().end < from);
                for sel in doc.sels[begin..].iter().take_while(|s| s.range().start <= to) {
                    let range = sel.range();
                    // what ends the line is selected too
                    let more = if last && range.end > to { 0.6 } else { 0.0 };
                    if range.start < range.end && (range.start < to || more > 0.0) && range.end > from {
                        mark(&range, more, t.accent, if t.dark { 0.42 } else { 0.28 });
                    }
                }
                for place in brackets.iter().flatten().filter(|b| (from..to).contains(b)) {
                    let (a, b) = (x(at(*place)), x(at(*place) + 1.0));
                    c.edge(rect(a.round(), y + 1.0, b.round(), y + line - 1.0), 3.0, t.text, 0.5);
                }
                if e.numbers && row == 0 {
                    let words = (number + 1).to_string();
                    let ink = if number == caret_line { t.text } else { mix(t.dim, t.background, 0.25) };
                    let left = area.left - 14.0 * d - words.len() as f32 * cell;
                    c.code(&words, &[], left.round(), y, letters, ink)?;
                }
                let spans = e.layout.colours(doc, number);
                c.clipped(text, || -> Result<()> {
                    for piece in pieces(words, &seen, colour_of(&spans, part.start, &t)) {
                        c.code(&piece.text, &piece.colours, x(piece.cell as f32), y, letters, t.text)?;
                    }
                    if e.spaces {
                        let ink = mix(t.dim, t.background, 0.45);
                        c.code(&blanks(words, &seen), &[], x(seen.start as f32), y, letters, ink)?;
                    }
                    Ok(())
                })?;
                if carets {
                    for sel in doc.sels[begin..].iter().take_while(|s| s.range().start <= to) {
                        // at the end of a row that goes on, it is at the beginning of the next
                        if (from..to).contains(&sel.head) || sel.head == to && last {
                            let left = x(at(sel.head)).round();
                            if left >= area.left - 2.0 * d {
                                c.fill(rect(left, y, left + (1.6 * d).round().max(1.0), y + line), t.accent, 1.0);
                            }
                        }
                    }
                }
            }
            Ok(())
        })?;
        // ---- at the edges ----
        let (part, shown) = e.part(doc);
        let strip = rect(whole.left, whole.top + 8.0 * d, whole.right, whole.bottom - 8.0 * d);
        e.line.draw(c, strip, whole.right - 8.0 * d, shown, part, t.dim);
        let (room, all) = (area.right - area.left, (e.widest as f32 + 4.0) * cell);
        if !e.wrap && all > room {
            let (long, from) = (room * room / all, area.left + room * doc.left / all);
            let y = whole.bottom - 6.0 * d;
            c.round_box(rect(from, y, from + long, y + 3.0 * d), 1.5, t.dim, 0.5);
        }
        let outside = doc.outside;
        // the bar for finding lies over a corner of it
        let bar = if self.finder.is_some() { self.finder_area(c) } else { rect(whole.right, top, whole.right, top) };
        c.writable(rect(area.left, top, bar.left, area.bottom));
        c.writable(rect(bar.left, bar.bottom, area.right, area.bottom));
        if outside {
            let strip = rect(whole.left + 6.0 * d, whole.top + 6.0 * d, whole.right - 6.0 * d, whole.top + 44.0 * d);
            c.panel(strip, CONTROL);
            let mut p = self.over(c, strip);
            let buttons = p.button_width("Read it again")? + p.button_width("Keep mine")? + 10.0 * d;
            let (x, y) = (strip.right - buttons - 2.0 * d, strip.top + 2.0 * d);
            let words = rect(strip.left + 12.0 * d, strip.top, x - 10.0 * d, strip.bottom);
            c.line_in("Another program changed this file, and so did you.", words, 13.0, true, Align::Left, t.text)?;
            let x = p.button("Keep mine", x, y, true, Hit::Mine)?;
            p.button("Read it again", x, y, false, Hit::Load)?;
            self.spots = p.spots;
        }
        Ok(())
    }

    /// For the buttons of something that lies over the window.
    fn over<'a>(&mut self, c: &'a Canvas, area: Rect) -> Page<'a, Hit> {
        let mut spots = std::mem::take(&mut self.spots);
        spots.push((area, Hit::Nothing));
        let d = c.dpi;
        let (left, right) = (area.left + 24.0 * d, area.right - 24.0 * d);
        Page { canvas: c, hot: self.hot, spots, left, right, y: area.top + 22.0 * d }
    }

    fn paint_foot(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let (top, bottom) = (c.height - (FOOT - 3.0) * d, c.height - 4.0 * d);
        let doc = &self.docs[self.at];
        if doc.loading {
            return Ok(());
        }
        let wrap = if self.editor.wrap { "Wrapped" } else { "Not wrapped" };
        let items = [
            (wrap.to_string(), Hit::Wrap),
            (percent(self.editor.size), Hit::Zoom),
            (doc.ends.name().to_string(), Hit::Ends),
            (doc.encoding.name(), Hit::Encoding),
            (doc.lang.name.to_string(), Hit::Lang),
        ];
        let place = where_it_is(doc);
        let mut right = c.width - 10.0 * d;
        let mut item = |words: &str, hit: Hit, x: Option<f32>, right: f32| -> Result<f32> {
            let wide = (c.measure(words, 12.0, false)? + 20.0 * d).round();
            let left = x.unwrap_or(right - wide);
            let area = rect(left, top, left + wide, bottom);
            c.round_box(area, 7.0, t.raised, c.fade("foot", area, self.hot == Some(hit)));
            c.line_in(words, area, 12.0, false, Align::Centre, t.dim)?;
            self.spots.push((area, hit));
            Ok(left)
        };
        let after = 10.0 * d + c.measure(&place, 12.0, false)? + 24.0 * d;
        for (words, hit) in items {
            // a narrow window has no room for all of them
            if right - c.measure(&words, 12.0, false)? - 20.0 * d > after {
                right = item(&words, hit, None, right)? - 2.0 * d;
            }
        }
        item(&place, Hit::Place, Some(10.0 * d), 0.0)?;
        Ok(())
    }

    fn finder_area(&self, c: &Canvas) -> Rect {
        let (d, whole) = (c.dpi, self.editor.whole);
        let Some(finder) = &self.finder else { return Rect::default() };
        let wide = (600.0 * d).min(whole.right - whole.left - 32.0 * d);
        let more = if finder.replacing { 38.0 } else { 0.0 } + if finder.wrong.is_empty() { 0.0 } else { 22.0 };
        let (right, top) = (whole.right - 18.0 * d, whole.top + 8.0 * d);
        rect(right - wide, top, right, top + (46.0 + more) * d)
    }

    fn paint_finder(&mut self, c: &Canvas) -> Result<()> {
        if self.finder.is_none() {
            return Ok(());
        }
        let (d, t, area) = (c.dpi, c.theme, self.finder_area(c));
        c.panel(area, CARD);
        self.spots.push((area, Hit::Nothing));
        let counted = self.counted();
        let (top, bottom) = (area.top + 7.0 * d, area.top + 39.0 * d);
        let mut x = area.right - 7.0 * d;
        for (symbol, hit) in
            [("\u{E711}", Hit::EndFind), ("\u{E8AB}", Hit::More), ("\u{E70D}", Hit::Next), ("\u{E70E}", Hit::Previous)]
        {
            self.button(c, rect(x - 30.0 * d, top, x, bottom), symbol, hit)?;
            x -= 32.0 * d;
        }
        let Some(finder) = &self.finder else { return Ok(()) };
        let chips = [
            ("All tabs", Hit::Everywhere, finder.everywhere),
            ("Regex", Hit::Regex, finder.query.regex),
            ("Word", Hit::Whole, finder.query.whole),
            ("Aa", Hit::Case, finder.query.case),
        ];
        x -= 2.0 * d;
        for (words, hit, on) in chips {
            let wide = (c.measure(words, 12.0, true)? + 16.0 * d).round();
            let chip = rect(x - wide, top + 3.0 * d, x, bottom - 3.0 * d);
            c.round_box(chip, 8.0, t.raised, 0.8 * c.fade("chip", chip, self.hot == Some(hit)));
            let way = c.fade("chosen chip", chip, on);
            c.round_box(chip, 8.0, t.accent, way);
            c.line_in(words, chip, 12.0, true, Align::Centre, if on { t.on_accent } else { t.dim })?;
            self.spots.push((chip, hit));
            x -= wide + 2.0 * d;
        }
        let here = self.panel.is_none();
        let field = rect(area.left + 8.0 * d, top, x - 6.0 * d, bottom);
        let mut line = |field: &Field, place: Rect, room: f32, focus: Focus, hit: Hit, hint: &str| -> Result<()> {
            let typing = self.focus == focus && here;
            c.field(place, typing);
            let inner = rect(place.left + 10.0 * d, place.top, place.right - 10.0 * d - room, place.bottom);
            self.spots.push((place, hit));
            field.draw(c, inner, 13.0, typing, hint)
        };
        let wide = c.measure(&counted, 12.0, false)?;
        line(&finder.words, field, wide + 6.0 * d, Focus::Find, Hit::Find, "Find")?;
        c.line_in(&counted, inset_x(field, 9.0 * d), 12.0, false, Align::Right, t.dim)?;
        let mut y = bottom + 6.0 * d;
        if finder.replacing {
            let mut p = Page { canvas: c, hot: self.hot, spots: Vec::new(), left: 0.0, right: 0.0, y };
            let (one, all) = ("Replace", if finder.everywhere { "All, in all tabs" } else { "Replace all" });
            let left = area.right - p.button_width(one)? - p.button_width(all)? - 16.0 * d;
            let place = rect(field.left, y, left - 8.0 * d, y + 32.0 * d);
            line(&finder.with, place, 0.0, Focus::With, Hit::With, "Replace with")?;
            let next = p.button(one, left, y, false, Hit::Replace)? - 2.0 * d;
            p.button(all, next, y, false, Hit::ReplaceAll)?;
            self.spots.append(&mut p.spots);
            y += 38.0 * d;
        }
        if !finder.wrong.is_empty() {
            let words = rect(field.left + 4.0 * d, y - 4.0 * d, area.right - 12.0 * d, y + 18.0 * d);
            c.line_in(&finder.wrong, words, 12.0, false, Align::Left, t.bad)?;
        }
        Ok(())
    }

    /// "3 of 120", or how many there are.
    fn counted(&self) -> String {
        let Some(Finder { query, running, everywhere, wrong, .. }) = &self.finder else { return String::new() };
        if query.words.is_empty() || !wrong.is_empty() {
            return String::new();
        }
        let (mut all, mut before, mut here) = (0, 0, None);
        for (i, doc) in self.docs.iter().enumerate().filter(|(i, _)| *everywhere || *i == self.at) {
            let Some(found) = doc.found.as_ref().filter(|f| f.query == *query && f.version == doc.version) else {
                continue;
            };
            if i == self.at {
                let sel = doc.main().range();
                let at = found.from(sel.start);
                here = found.places.get(at).filter(|p| **p == sel).map(|_| before + at + 1);
            }
            before += found.places.len();
            all += found.places.len();
        }
        match here {
            _ if all == 0 && !running.is_empty() => "…".into(),
            _ if all == 0 => "Nothing".into(),
            Some(here) => format!("{} of {}", count(here as u64), count(all as u64)),
            None => count(all as u64),
        }
    }

    fn paint_panel(&mut self, c: &Canvas) -> Result<()> {
        if self.panel.is_none() {
            return Ok(());
        }
        let (d, t) = (c.dpi, c.theme);
        c.covered();
        c.fill(rect(0.0, 0.0, c.width, c.height), 0x000000, if t.dark { 0.55 } else { 0.3 });
        // nothing behind it can be pressed
        self.spots.clear();
        let wide = (480.0 * d).min(c.width - 24.0 * d);
        let inner = wide - 48.0 * d;
        let high = match &self.panel {
            Some(Panel::Ask { words, .. }) => 128.0 * d + c.measure_height(words, 13.0, inner)?,
            _ => 178.0 * d,
        };
        let (left, top) = (((c.width - wide) / 2.0).round(), ((c.height - high) / 2.0).round());
        let area = rect(left, top, left + wide, (top + high).round());
        c.panel(area, PANEL);
        let mut p = self.over(c, area);
        let y = area.bottom - 54.0 * d;
        match &self.panel {
            Some(Panel::Ask { title, words, answers }) => {
                c.line_in(title, rect(p.left, p.y, p.right, p.y + 26.0 * d), 18.0, true, Align::Left, t.text)?;
                c.text(words, p.left, p.y + 36.0 * d, inner, 13.0, false, t.dim)?;
                let mut x = p.right + 10.0 * d;
                for (words, _) in answers {
                    x -= p.button_width(words)? + 10.0 * d;
                }
                for (i, (words, _)) in answers.iter().enumerate() {
                    x = p.button(words, x, y, i == 0, Hit::Answer(i))?;
                }
            }
            Some(Panel::GoTo(field)) => {
                let lines = self.docs[self.at].text.lines() as u64;
                c.text("Go to a line", p.left, p.y, inner, 18.0, true, t.text)?;
                let place = rect(p.left, p.y + 40.0 * d, p.right, p.y + 74.0 * d);
                c.field(place, true);
                let hint = format!("1 to {}, or a line and a column: 120:8", count(lines));
                field.draw(c, inset_x(place, 10.0 * d), 13.0, true, &hint)?;
                p.spots.push((place, Hit::Line));
                let x = p.right - p.button_width("Go")? - p.button_width("Cancel")? - 10.0 * d;
                let x = p.button("Go", x, y, true, Hit::Go)?;
                p.button("Cancel", x, y, false, Hit::Cancel)?;
            }
            None => {}
        }
        self.spots = p.spots;
        Ok(())
    }

    fn paint_settings(&mut self, c: &Canvas, section: Section) -> Result<()> {
        let tabs = [
            (Section::General, "\u{E713}", "General"),
            (Section::Keys, "\u{E765}", "Keys"),
            (Section::About, "\u{EB52}", "About"),
        ];
        let tabs = tabs.map(|(s, symbol, name)| TabItem { symbol, name, open: s == section, action: Hit::Section(s) });
        let top = TITLE * c.dpi;
        let mut p = Page::new(c, "Settings", &tabs, self.hot, top, Some(Hit::Close), Hit::Author)?;
        let (d, t) = (c.dpi, c.theme);
        p.scrolled(section, |p| {
            match section {
                Section::General => {
                    p.title("General")?;
                    p.theme(Hit::Theme)?;
                    for (i, setting) in SETTINGS.iter().enumerate() {
                        p.setting(setting, setting.value(), |value| Hit::Set(i, value))?;
                    }
                    p.switch(
                        "In the place of Windows’ Notepad",
                        "What opens or is edited with Notepad, and the word “notepad” in the Start menu and in Win+R, comes \
                         here. Only for you, without changing anything in Windows itself, and turned off it is as before.",
                        notepad::replaced(),
                        Hit::Notepad,
                    )?;
                    p.card_buttons(
                        "Open text files with this app",
                        "Windows lets only you decide that: it shows its own page, where you choose Fast Notepad.",
                        &[("Choose…", false, Hit::Defaults)],
                    )?;
                }
                Section::Keys => {
                    p.title("Keys")?;
                    let column = 190.0 * d;
                    for (keys, what) in KEYS {
                        c.text(keys, p.left, p.y, column, 13.0, true, t.text)?;
                        let width = p.right - p.left - column;
                        c.text(what, p.left + column, p.y, width, 13.0, false, t.dim)?;
                        p.y += c.measure_height(what, 13.0, width)? + 10.0 * d;
                    }
                }
                Section::About => p.about(
                    "Fast Notepad",
                    "Any text, at once, and nothing is lost",
                    "windows-rs, regex, memchr, rayon",
                    self.icon.as_ref(),
                    [Hit::Author, Hit::Project, Hit::Launcher],
                )?,
            }
            Ok(())
        })?;
        self.spots = p.spots;
        Ok(())
    }
}

/// The colour of each place in a row that begins at `start` in its line. Asked from the front to the back.
fn colour_of(spans: &Spans, start: usize, t: &fast_common::theme::Theme) -> impl FnMut(usize) -> Option<u32> {
    let t = *t;
    let mut next = spans.partition_point(|s| s.1 <= start);
    move |at| {
        let at = at + start;
        while spans.get(next).is_some_and(|s| s.1 <= at) {
            next += 1;
        }
        spans.get(next).filter(|s| s.0 <= at && s.2 != Kind::Plain).map(|s| s.2.colour(&t))
    }
}

/// The bracket beside the caret, and the one that belongs to it.
fn brackets(doc: &Doc) -> Option<[usize; 2]> {
    let sel = doc.main();
    if !sel.is_empty() || doc.sels.len() > 1 {
        return None;
    }
    let is = |at: usize| doc.text.byte(at).is_some_and(|b| b"()[]{}".contains(&b));
    let at = [Some(sel.head), sel.head.checked_sub(1)].into_iter().flatten().find(|at| is(*at))?;
    let from = at.saturating_sub(NEAR);
    let part = doc.text.bytes(from..(at + NEAR).min(doc.text.len()));
    Some([at, from + lang::partner(&part, at - from)?])
}

/// The word that is selected, to show where else it is.
fn same_word(doc: &Doc) -> String {
    let sel = doc.main().range();
    if doc.sels.len() > 1 || sel.is_empty() || sel.len() > 100 || doc.word_at(sel.start) != sel {
        return String::new();
    }
    doc.text.string(sel)
}

fn same_in<'a>(words: &'a str, same: &'a str, from: usize) -> impl Iterator<Item = Range<usize>> + 'a {
    let letter = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let all = (!same.trim().is_empty() && words.len() < 100_000).then(|| words.match_indices(same));
    all.into_iter().flatten().filter_map(move |(at, _)| {
        let end = at + same.len();
        let whole = !letter(words[..at].chars().next_back()) && !letter(words[end..].chars().next());
        whole.then_some(from + at..from + end)
    })
}

/// "Line 12, column 5", and what is selected.
fn where_it_is(doc: &Doc) -> String {
    let main = doc.main();
    let number = doc.text.line_of(main.head);
    let start = doc.text.line_start(number);
    // counting a very long line in every picture would take too long
    let column = match main.head - start {
        far @ 1_000_000.. => far,
        _ => doc.text.string(start..main.head).chars().count(),
    };
    let mut words = format!("Line {}, column {}", count(number as u64 + 1), count(column as u64 + 1));
    let long: usize = doc.sels.iter().map(|s| s.range().len()).sum();
    if doc.sels.len() > 1 {
        words += &format!("  ·  {}", plural(doc.sels.len() as u64, "caret"));
    } else if long > 1_000_000 {
        words += &format!("  ·  {} selected", size(long as u64));
    } else if long > 0 {
        let letters = doc.text.string(main.range()).chars().filter(|c| *c != '\r').count();
        words += &format!("  ·  {} selected", count(letters as u64));
    } else {
        words += &format!("  ·  {}", plural(doc.text.lines() as u64, "line"));
    }
    words
}

fn inset_x(r: Rect, by: f32) -> Rect {
    rect(r.left + by, r.top, r.right - by, r.bottom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cut_into_pieces() {
        let cut = |row: &str, seen: Range<usize>| -> Vec<(usize, String)> {
            pieces(row, &seen, |_| None).into_iter().map(|p| (p.cell, p.text)).collect()
        };
        assert_eq!(cut("a\tb", 0..99), [(0, "a   b".into())]);
        // what may have another width stands alone, where the grid has it
        assert_eq!(cut("a世x", 0..99), [(0, "a".into()), (1, "世".into()), (3, "x".into())]);
        assert_eq!(cut("e\u{301}👨\u{200d}👩!", 0..99).len(), 3);
        assert_eq!(cut("\0", 0..9), [(0, "\u{2400}".into())]);
        let long = "x".repeat(1000);
        assert_eq!(cut(&long, 300..310), [(256, "x".repeat(256))]);
        assert!(cut("", 0..9).is_empty());
        let colours = pieces("ab cd", &(0..9), |at| (at > 2).then_some(7));
        assert_eq!(colours[0].colours, [(3, 5, 7)]);
    }

    #[test]
    fn marks() {
        assert_eq!(blanks("a b\tc", &(0..99)), " · →");
        assert_eq!(same_in("cat concat cat", "cat", 10).collect::<Vec<_>>(), [10..13, 21..24]);
        assert_eq!(same_in("a b", " ", 0).count(), 0);
    }
}
