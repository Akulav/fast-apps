//! Draws the window: the bar at the top, the tree, the values or what a search found, and the panel over them.

use std::sync::atomic::Ordering::Relaxed;

use fast_common::canvas::{Align, CARD, CONTROL, Canvas, PANEL, Rect, inset, rect};
use fast_common::page::{Page, TabItem};
use fast_common::text;
use fast_common::window::{self, NAME, TITLE};
use windows::core::Result;

use crate::data::{self, KINDS, Way};
use crate::{Explorer, Focus, Hit, Panel, Section, counted, find};

const ROW: f32 = 26.0;
/// The bar with the address, below the title strip.
const BAR: f32 = 46.0;
/// How many texts of one value the panel shows at a time.
const LINES: usize = 9;

impl Explorer {
    pub fn paint(&mut self, c: &Canvas) -> Result<()> {
        self.spots.clear();
        if let Some(section) = self.section {
            return self.paint_settings(c, section);
        }
        self.paint_bar(c)?;
        let (d, top) = (c.dpi, (TITLE + BAR) * c.dpi);
        let bottom = c.height - 32.0 * d;
        let side = (c.width * 0.34).clamp(240.0 * d, 460.0 * d).round();
        self.tree_area = rect(8.0 * d, top, side, bottom);
        self.paint_tree(c, self.tree_area)?;
        let list = rect(side + 8.0 * d, top, c.width - 8.0 * d, bottom);
        if self.search.is_some() {
            self.paint_found(c, list)?
        } else {
            self.paint_values(c, list)?
        }
        self.paint_status(c)?;
        self.paint_panel(c)
    }

    fn tool(&mut self, c: &Canvas, symbol: &str, x: f32, y: f32, hit: Hit, on: bool) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let area = rect(x, y, x + 34.0 * d, y + 34.0 * d);
        if !on {
            return c.resting(symbol, area, 14.0);
        }
        c.round_box(area, CONTROL, t.raised, c.fade("tool", area, self.hot.as_ref() == Some(&hit)));
        self.spots.push((area, hit));
        c.symbol(symbol, area, 14.0, t.text)
    }

    fn paint_bar(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let name = if self.elevated { "Fast Registry, as administrator" } else { "Fast Registry" };
        window::name(c, name, NAME)?;
        let right = window::gear(c).left;
        self.tool(c, "\u{E713}", right, 3.0 * d, Hit::Settings, true)?;
        if !self.elevated {
            self.tool(c, "\u{EA18}", right - 38.0 * d, 3.0 * d, Hit::Administrator, true)?;
        }

        let y = TITLE * d + 2.0 * d;
        let mut x = 8.0 * d;
        for (symbol, hit, on) in [
            ("\u{E72B}", Hit::Back, !self.back.is_empty()),
            ("\u{E72A}", Hit::Forward, !self.forward.is_empty()),
            ("\u{E74A}", Hit::Up, !self.place.path.is_empty()),
        ] {
            self.tool(c, symbol, x, y, hit, on)?;
            x += 38.0 * d;
        }
        let star = if self.favourites.contains(&self.place) { "\u{E735}" } else { "\u{E734}" };
        self.tool(c, star, x, y, Hit::Star, true)?;
        x += 42.0 * d;
        let search = (c.width * 0.28).clamp(220.0 * d, 340.0 * d);
        let address = rect(x, y, c.width - search - 16.0 * d, y + 34.0 * d);
        let words = rect(address.right + 8.0 * d, y, c.width - 8.0 * d, y + 34.0 * d);
        for (area, focus, hit) in [(address, Focus::Address, Hit::Address), (words, Focus::Search, Hit::Search)] {
            c.field(area, self.focus == focus && self.panel.is_none());
            self.spots.push((area, hit));
        }
        let writing = |focus| self.focus == focus && self.panel.is_none();
        self.address.draw(c, side_in(address, 12.0 * d), 13.0, writing(Focus::Address), "HKCU\\Software")?;
        // only below the open key, or everywhere
        let label = if self.here { "In this key" } else { "Everywhere" };
        let wide = c.measure(label, 11.0, true)? + 16.0 * d;
        let here = rect(words.right - wide - 5.0 * d, y + 5.0 * d, words.right - 5.0 * d, y + 29.0 * d);
        c.symbol("\u{E721}", rect(words.left + 4.0 * d, y, words.left + 34.0 * d, y + 34.0 * d), 13.0, t.dim)?;
        let field = rect(words.left + 36.0 * d, words.top, here.left - 6.0 * d, words.bottom);
        self.words.draw(c, field, 13.0, writing(Focus::Search), "Search keys, names and texts")?;
        c.round_box(here, 6.0, t.raised, 0.7 + 0.3 * c.fade("here", here, self.hot == Some(Hit::Here)));
        c.line_in(label, here, 11.0, true, Align::Centre, t.text)?;
        self.spots.push((here, Hit::Here));
        Ok(())
    }

    fn paint_tree(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        c.card(area, CARD);
        let list = rect(area.left, area.top + 6.0 * d, area.right, area.bottom - 6.0 * d);
        self.tree_fit = (((list.bottom - list.top) / (ROW * d)) as usize).max(1);
        self.tree_scroll = self.tree_scroll.min(self.nodes.len().saturating_sub(self.tree_fit));
        let mut spots = Vec::new();
        let (roll, clip) = (c.roll("tree", self.tree_scroll, ROW * d), c.clip(list));
        for (row, node) in self.nodes.iter().enumerate().skip(roll.first).take(self.tree_fit + 1) {
            let y = list.top + (row - roll.first) as f32 * ROW * d - roll.up;
            let line = rect(area.left + 6.0 * d, y, area.right - 12.0 * d, y + ROW * d);
            let chosen = node.place == self.place;
            let hot = matches!(self.hot, Some(Hit::Node(h) | Hit::Arrow(h)) if h == row);
            mark(c, line, chosen, self.focus == Focus::Tree && self.search.is_none(), hot);
            // deep keys stay in sight
            let x = line.left + (node.depth.min(14) as f32 * 14.0 + 2.0) * d;
            let arrow = rect(x, y, x + 20.0 * d, line.bottom);
            spots.push((line, Hit::Node(row)));
            let open = self.open.contains(&node.place);
            if node.more {
                c.symbol(if open { "\u{E70D}" } else { "\u{E76C}" }, arrow, 8.0, t.dim)?;
                spots.push((arrow, Hit::Arrow(row)));
            }
            let symbol = rect(arrow.right, y, arrow.right + 20.0 * d, line.bottom);
            c.symbol(if open { "\u{E838}" } else { "\u{E8B7}" }, symbol, 13.0, t.accent)?;
            let name = rect(symbol.right + 6.0 * d, y, line.right - 4.0 * d, line.bottom);
            c.line_in(node.place.name(), name, 13.0, node.depth == 0, Align::Left, t.text)?;
        }
        drop(clip);
        fast_common::page::within(&mut spots, 0, list);
        self.spots.extend(spots);
        let (most, shown) = (self.nodes.len().saturating_sub(self.tree_fit).max(1), self.nodes.len().max(1));
        let (part, at) = (self.tree_fit as f32 / shown as f32, roll.at / most as f32);
        self.tree_line.draw(c, list, area.right - 7.0 * d, part, at, t.dim);
        Ok(())
    }

    /// Where the columns of the values begin: the name, the kind, what it says.
    fn columns(area: Rect, d: f32) -> [f32; 4] {
        let wide = area.right - area.left;
        let name = area.left + 40.0 * d;
        let kind = area.left + (wide * 0.34).max(170.0 * d);
        [name, kind, kind + 118.0 * d, area.right - 18.0 * d]
    }

    fn paint_values(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        c.card(area, CARD);
        if let Some(error) = &self.error {
            let words = if self.elevated { "Not even an administrator may read this key." } else { &error.to_string() };
            self.line.hide();
            return c.message(area, "This key is closed", words);
        }
        let [name, kind, says, end] = Self::columns(area, d);
        let head = |left: f32, right: f32| rect(left, area.top + 4.0 * d, right, area.top + 30.0 * d);
        for (words, left, right) in [("Name", name, kind), ("Kind", kind, says), ("What it says", says, end)] {
            c.line_in(words, head(left, right), 11.0, true, Align::Left, t.dim)?;
        }
        c.fill(rect(area.left, area.top + 32.0 * d, area.right, area.top + 32.0 * d + 1.0), t.line, 1.0);
        let list = rect(area.left, area.top + 36.0 * d, area.right, area.bottom - 6.0 * d);
        self.fit = (((list.bottom - list.top) / (ROW * d)) as usize).max(1);
        self.scroll = self.scroll.min(self.values.len().saturating_sub(self.fit));
        if self.values.is_empty() {
            self.line.hide();
            return c.message(list, "No values", "Right-click to make one.");
        }
        let mut spots = Vec::new();
        let (roll, clip) = (c.roll(("values", self.place.to_string()), self.scroll, ROW * d), c.clip(list));
        for (row, value) in self.values.iter().enumerate().skip(roll.first).take(self.fit + 1) {
            let y = list.top + (row - roll.first) as f32 * ROW * d - roll.up;
            let line = rect(area.left + 6.0 * d, y, area.right - 12.0 * d, y + ROW * d);
            mark(c, line, self.marked == Some(row), self.focus == Focus::Values, self.hot == Some(Hit::Value(row)));
            let number = matches!(value.kind, data::DWORD | data::QWORD | data::BINARY);
            let symbol = if number { "\u{E8EF}" } else { "\u{E8D2}" };
            c.symbol(symbol, rect(line.left + 6.0 * d, y, name - 6.0 * d, line.bottom), 12.0, t.dim)?;
            let cell = |left: f32, right: f32| rect(left, y, right - 10.0 * d, line.bottom);
            let own = value.name.is_empty();
            let (words, ink) = if own { ("(the key’s own)", t.dim) } else { (&value.name[..], t.text) };
            c.line_in(words, cell(name, kind), 13.0, false, Align::Left, ink)?;
            c.line_in(&data::kind_name(value.kind), cell(kind, says), 11.0, false, Align::Left, t.dim)?;
            c.line_in(&data::shown(value), cell(says, end), 13.0, false, Align::Left, t.text)?;
            spots.push((line, Hit::Value(row)));
        }
        drop(clip);
        fast_common::page::within(&mut spots, 0, list);
        self.spots.extend(spots);
        self.draw_line(c, list, self.values.len(), roll.at);
        Ok(())
    }

    fn draw_line(&mut self, c: &Canvas, list: Rect, count: usize, at: f32) {
        let most = count.saturating_sub(self.fit).max(1) as f32;
        let part = self.fit as f32 / count.max(1) as f32;
        self.line.draw(c, list, list.right - 7.0 * c.dpi, part, at / most, c.theme.dim);
    }

    /// What a search found, two lines each: the value or the key, and where it is.
    fn paint_found(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        c.card(area, CARD);
        let head = rect(area.left + 16.0 * d, area.top + 8.0 * d, area.right - 12.0 * d, area.top + 38.0 * d);
        let Some(search) = &self.search else { return Ok(()) };
        let (keys, count) = (search.progress.keys.load(Relaxed) as u64, search.found.len());
        let found = if count >= find::MOST {
            format!("The first {}", text::count(count as u64))
        } else {
            text::count(count as u64)
        };
        let state = if search.done { "looked at" } else { "so far," };
        let words = if search.done {
            format!("{found} found, {} {state}", text::plural(keys, "key"))
        } else {
            format!("Searching… {found} found {state} {}", text::plural(keys, "key"))
        };
        c.line_in(&words, head, 13.0, true, Align::Left, t.text)?;
        let end = rect(head.right - 104.0 * d, head.top, head.right, head.bottom);
        c.round_box(end, 8.0, t.raised, 0.7 + 0.3 * c.fade("end", end, self.hot == Some(Hit::EndSearch)));
        c.line_in("End search", end, 12.0, true, Align::Centre, t.text)?;
        let mut spots = vec![(end, Hit::EndSearch)];
        let list = rect(area.left, area.top + 46.0 * d, area.right, area.bottom - 6.0 * d);
        let high = 44.0 * d;
        self.fit = (((list.bottom - list.top) / high) as usize).max(1);
        if count == 0 {
            self.spots.extend(spots);
            self.line.hide();
            let words = if search.done { "No key, name or text has this in it." } else { "One moment…" };
            return c.message(list, if search.done { "Nothing found" } else { "Searching" }, words);
        }
        let scroll = search.scroll.min(count.saturating_sub(self.fit));
        let (roll, clip) = (c.roll(("found", search.number), scroll, high), c.clip(list));
        for (row, one) in search.found.iter().enumerate().skip(roll.first).take(self.fit + 1) {
            let y = list.top + (row - roll.first) as f32 * high - roll.up;
            let line = rect(area.left + 6.0 * d, y, area.right - 12.0 * d, y + high);
            mark(c, line, search.marked == row, self.focus == Focus::Values, self.hot == Some(Hit::Found(row)));
            let (symbol, first) = match &one.value {
                None => ("\u{E8B7}", one.place.name().to_string()),
                Some((name, says)) => {
                    let name = if name.is_empty() { "(the key’s own)" } else { name };
                    ("\u{E8D2}", format!("{name}  =  {says}"))
                }
            };
            c.symbol(symbol, rect(line.left + 6.0 * d, y, line.left + 32.0 * d, y + 24.0 * d), 13.0, t.accent)?;
            let words =
                |top: f32, bottom: f32| rect(line.left + 38.0 * d, y + top * d, line.right - 8.0 * d, y + bottom * d);
            c.line_in(&first, words(3.0, 23.0), 13.0, false, Align::Left, t.text)?;
            c.line_in(&one.place.to_string(), words(21.0, 40.0), 11.0, false, Align::Left, t.dim)?;
            spots.push((line, Hit::Found(row)));
        }
        drop(clip);
        fast_common::page::within(&mut spots, 1, list);
        self.spots.extend(spots);
        if let Some(search) = &mut self.search {
            search.scroll = scroll;
        }
        self.draw_line(c, list, count, roll.at);
        Ok(())
    }

    fn paint_status(&self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let line = rect(20.0 * d, c.height - 30.0 * d, c.width - 20.0 * d, c.height - 4.0 * d);
        let hint = match self.hot {
            Some(Hit::Administrator) => "Open again as administrator, to change what belongs to the whole PC",
            Some(Hit::Star) => "Favourites",
            Some(Hit::Here) => "Click to search in the open key, or everywhere",
            _ if self.search.is_some() => "Double-click to go there · Esc ends the search",
            _ if self.undo.is_empty() => "Double-click changes a value · right-click for more · Ctrl+Z undoes",
            _ => "Ctrl+Z undoes the last change",
        };
        c.line_in(hint, line, 12.0, false, Align::Left, t.dim)?;
        if self.search.is_none() && self.error.is_none() {
            let keys = self.children.get(&self.place).map_or(0, Vec::len) as u64;
            let words = format!("{} · {}", text::plural(keys, "key"), text::plural(self.values.len() as u64, "value"));
            c.line_in(&words, line, 12.0, false, Align::Right, t.dim)?;
        }
        Ok(())
    }

    // ---- the panel ----

    fn paint_panel(&mut self, c: &Canvas) -> Result<()> {
        let Some(panel) = &self.panel else { return Ok(()) };
        let (d, t) = (c.dpi, c.theme);
        c.fill(rect(0.0, 0.0, c.width, c.height), 0x000000, if t.dark { 0.55 } else { 0.3 });
        // nothing behind it can be pressed
        self.spots.clear();
        let wide = 560.0 * d;
        let shown = |data: usize| data.min(LINES) as f32;
        let high = match panel {
            Panel::Value { before, data, .. } => {
                let kinds = if before.is_none() { 118.0 } else { 0.0 };
                (206.0 + kinds + shown(data.len()) * 38.0) * d
            }
            Panel::Name { .. } | Panel::NewKey { .. } => 178.0 * d,
            _ => 190.0 * d,
        };
        let (left, top) = (((c.width - wide) / 2.0).round(), ((c.height - high) / 2.0).round());
        let area = rect(left, top, left + wide, top + high);
        c.panel(area, PANEL);
        let mut p = Page {
            canvas: c,
            hot: self.hot.clone(),
            spots: Vec::new(),
            left: left + 24.0 * d,
            right: area.right - 24.0 * d,
            y: top + 22.0 * d,
        };
        let head = |words: &str, y: f32| c.text(words, left + 24.0 * d, y, wide - 48.0 * d, 18.0, true, t.text);
        let small = |words: &str, y: f32| c.text(words, left + 24.0 * d, y, wide - 48.0 * d, 12.0, false, t.dim);
        let (mut ok, mut wrong) = ("Save", "");
        match panel {
            Panel::Value { before, kind, way, name, data, at, wrong: why } => {
                wrong = why;
                head(if before.is_some() { "Change the value" } else { "New value" }, p.y)?;
                p.y += 34.0 * d;
                if before.is_none() {
                    small("Kind", p.y)?;
                    p.y += 20.0 * d;
                    let each = (p.right - p.left - 16.0 * d) / 3.0;
                    for (i, (number, called, words)) in KINDS.iter().enumerate() {
                        let x = p.left + (i % 3) as f32 * (each + 8.0 * d);
                        let y = p.y + (i / 3) as f32 * 46.0 * d;
                        let (area, hit) = (rect(x, y, x + each, y + 40.0 * d), Hit::Kind(*number));
                        let (on, hot) = (number == kind, p.is_hot(&hit));
                        c.round_box(area, 9.0, if on { t.accent } else { t.raised }, if hot || on { 1.0 } else { 0.7 });
                        let ink = if on { t.on_accent } else { t.text };
                        let line = |a: f32, b: f32| rect(x + 8.0 * d, y + a * d, x + each - 8.0 * d, y + b * d);
                        c.line_in(words, line(3.0, 22.0), 12.0, true, Align::Left, ink)?;
                        c.line_in(called, line(20.0, 37.0), 10.0, false, Align::Left, if on { ink } else { t.dim })?;
                        p.spots.push((area, hit));
                    }
                    p.y += 98.0 * d;
                }
                if before.is_some() {
                    let title = if name.is_empty() { "(the key’s own)".to_string() } else { name.text() };
                    let words = rect(p.left, p.y, p.right, p.y + 24.0 * d);
                    c.line_in(&title, words, 14.0, true, Align::Left, t.text)?;
                    c.line_in(&data::kind_name(*kind), words, 11.0, false, Align::Right, t.dim)?;
                    p.y += 32.0 * d;
                } else {
                    self.paint_field(&mut p, name, *at == 0, Hit::Name, "Name")?;
                }
                let first = at.saturating_sub(1).saturating_sub(LINES - 1);
                let hint = match way {
                    Way::Text => "What it says",
                    Way::Number => "42, or 0x2a",
                    Way::Lines => "One text in each line",
                    Way::Hex => "Bytes, such as 0a ff 01",
                };
                for (row, field) in data.iter().enumerate().skip(first).take(LINES) {
                    self.paint_field(&mut p, field, *at == row + 1, Hit::Data(row), hint)?;
                }
                if let (Way::Number, Ok(bytes)) = (way, data::from_edit(*kind, *way, &[data[0].text()])) {
                    let value = fast_common::hive::Value { name: String::new(), kind: *kind, data: bytes };
                    small(&data::shown(&value), p.y)?;
                } else if *way == Way::Lines {
                    small("Enter begins another line, Ctrl+Enter saves.", p.y)?;
                }
            }
            Panel::Name { name, wrong: why, value } => {
                wrong = why;
                head(if value.is_some() { "Rename the value" } else { "Rename the key" }, p.y)?;
                p.y += 38.0 * d;
                self.paint_field(&mut p, name, true, Hit::Name, "Name")?;
                ok = "Rename";
            }
            Panel::NewKey { name, wrong: why } => {
                wrong = why;
                head("New key", p.y)?;
                p.y += 38.0 * d;
                self.paint_field(&mut p, name, true, Hit::Name, "Name")?;
                ok = "Make it";
            }
            Panel::Delete { place, tree } => {
                head(&format!("Delete {}?", short(place.name())), p.y)?;
                p.y += 36.0 * d;
                let words = match tree {
                    Some(tree) => format!(
                        "{} are in it. A copy is saved first, and Ctrl+Z brings it back. Programs that need this key may \
                         stop working.",
                        counted(tree)
                    ),
                    None => "Looking what is in it…".into(),
                };
                c.text(&words, p.left, p.y, p.right - p.left, 13.0, false, t.dim)?;
                ok = "Delete";
            }
            Panel::DeleteValue(name) => {
                let name = if name.is_empty() { "the key’s own value" } else { &short(name) };
                head(&format!("Delete {name}?"), p.y)?;
                p.y += 36.0 * d;
                c.text("Ctrl+Z brings it back.", p.left, p.y, p.right - p.left, 13.0, false, t.dim)?;
                ok = "Delete";
            }
            Panel::Import(file) => {
                let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
                head(&format!("Read {}?", short(&name)), p.y)?;
                p.y += 36.0 * d;
                let words = "What is in it replaces what the registry says there now. This can’t be undone here: only do it \
                             with a file you trust.";
                c.text(words, p.left, p.y, p.right - p.left, 13.0, false, t.dim)?;
                ok = "Read it";
            }
        }
        let y = area.bottom - 54.0 * d;
        let x = p.right - p.button_width(ok)? - p.button_width("Cancel")? - 10.0 * d;
        c.line_in(wrong, rect(p.left, y, x - 10.0 * d, y + 34.0 * d), 12.0, true, Align::Left, t.bad)?;
        let x = p.button(ok, x, y, true, Hit::Ok)?;
        p.button("Cancel", x, y, false, Hit::Cancel)?;
        let spots = p.spots;
        self.spots = spots;
        Ok(())
    }

    fn paint_field(
        &self,
        p: &mut Page<Hit>,
        field: &fast_common::text::Field,
        focused: bool,
        hit: Hit,
        hint: &str,
    ) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let area = rect(p.left, p.y, p.right, p.y + 32.0 * d);
        c.round_box(area, 8.0, t.background, 1.0);
        c.ring(area, 8.0, if focused { t.accent } else { t.line }, 1.0);
        field.draw(c, side_in(area, 10.0 * d), 13.0, focused, hint)?;
        p.spots.push((area, hit));
        p.y += 38.0 * d;
        Ok(())
    }

    fn paint_settings(&mut self, c: &Canvas, section: Section) -> Result<()> {
        let tabs = [(Section::General, "\u{E713}", "General"), (Section::About, "\u{EB52}", "About")];
        let tabs = tabs.map(|(s, symbol, name)| TabItem { symbol, name, open: s == section, action: Hit::Section(s) });
        let top = TITLE * c.dpi;
        let mut p = Page::new(c, "Settings", &tabs, self.hot.clone(), top, Some(Hit::Close), Hit::Author)?;
        p.scrolled(section as u32, |p| {
        match section {
            Section::General => {
                p.title("General")?;
                p.theme(Hit::Theme)?;
                p.card_buttons(
                    "Copies of deleted keys",
                    "Each key is saved as a file before it is deleted. The last 40 are kept: a double click on one puts it back.",
                    &[("Open the folder", false, Hit::Copies)],
                )?;
                p.card(
                    "Undo",
                    "Ctrl+Z takes back every change made in this window, one after the other. If something else changed the \
                     same place meanwhile, it leaves that alone.",
                    0.0,
                )?;
                p.card(
                    "Keys that are closed",
                    "What belongs to the whole PC can only be changed as administrator: the shield at the top opens this window \
                     again that way.",
                    0.0,
                )?;
            }
            Section::About => p.about(
                "Fast Registry",
                "Every key, and a way back",
                "windows-rs",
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

/// The box behind a line of a list.
fn mark(c: &Canvas, line: Rect, chosen: bool, focused: bool, hot: bool) {
    let t = c.theme;
    let line = inset(line, 1.0 * c.dpi);
    if chosen {
        c.round_box(line, 6.0, if focused { t.accent } else { t.raised }, if focused { 0.28 } else { 1.0 });
    } else if hot {
        c.round_box(line, 6.0, t.raised, 0.7);
    }
}

fn side_in(area: Rect, by: f32) -> Rect {
    rect(area.left + by, area.top, area.right - by, area.bottom)
}

/// For a title.
fn short(name: &str) -> String {
    if name.chars().count() > 34 { name.chars().take(33).collect::<String>() + "…" } else { name.into() }
}
