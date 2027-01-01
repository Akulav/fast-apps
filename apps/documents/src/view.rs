//! Draws the window: the folder and the words at the top, the documents on the left, the places in the chosen one on the
//! right.

use fast_common::canvas::{Align, CARD, CONTROL, Canvas, Rect, rect};
use fast_common::page::{Page, TabItem};
use fast_common::text;
use fast_common::window::{self, NAME, TITLE};
use windows::core::Result;

use crate::read::{Parts, Problem};
use crate::{Documents, Hit, Section, counted};

/// The bar with the words, below the title strip.
const BAR: f32 = 54.0;
const ROW: f32 = 66.0;
const PLACE: f32 = 58.0;

fn why(problem: Problem) -> &'static str {
    match problem {
        Problem::Password => "It has a password",
        Problem::NoText => "Only pictures, no text in it",
        Problem::Broken => "It is damaged, or no document",
        Problem::Trouble => "It couldn’t be read to its end",
        Problem::Cloud => "Only in the cloud: open it once to download it",
        Problem::TooLarge => "Too large for a document",
        Problem::Locked => "It couldn’t be opened. It is tried again",
    }
}

fn symbol(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|e| e.1.to_lowercase()).as_deref() {
        Some("pdf") => "\u{EA90}",
        Some("xlsx" | "xlsm" | "ods") => "\u{E80A}",
        Some("pptx" | "pptm" | "odp") => "\u{E786}",
        Some("epub") => "\u{E82D}",
        Some("html" | "htm" | "xhtml") => "\u{E774}",
        _ => "\u{E8A5}",
    }
}

impl Documents {
    pub fn paint(&mut self, c: &Canvas) -> Result<()> {
        self.spots.clear();
        self.notice_area = c.notice_box();
        if let Some(section) = self.section {
            self.line.hide();
            self.place_line.hide();
            return self.paint_settings(c, section);
        }
        self.paint_bar(c)?;
        let (d, top) = (c.dpi, (TITLE + BAR) * c.dpi);
        let bottom = c.height - 34.0 * d;
        let whole = rect(8.0 * d, top, c.width - 8.0 * d, bottom);
        if self.folder.is_none() {
            self.line.hide();
            self.place_line.hide();
            c.card(whole, CARD);
            c.message(
                whole,
                "Where are your documents?",
                "Choose a folder, or drop one here. PDFs, Word, PowerPoint, Excel, OpenDocument, e-books, web pages and \
                 plain text are read once, and then found as fast as you type.",
            )?;
            let mut p = Page {
                canvas: c,
                hot: self.hot.clone(),
                spots: Vec::new(),
                left: whole.left,
                right: whole.right,
                y: 0.0,
            };
            let wide = p.button_width("Choose a folder")?;
            let y = (whole.top + whole.bottom) / 2.0 + 66.0 * d;
            p.button("Choose a folder", ((whole.left + whole.right - wide) / 2.0).round(), y, true, Hit::Folder)?;
            self.spots.extend(p.spots);
            return Ok(());
        }
        let side = (c.width * 0.42).clamp(300.0 * d, 620.0 * d).round();
        self.list_area = rect(whole.left, top, side, bottom);
        self.paint_list(c, self.list_area)?;
        self.paint_places(c, rect(side + 8.0 * d, top, whole.right, bottom))?;
        self.paint_status(c)
    }

    fn paint_bar(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        window::name(c, "Fast Documents", NAME)?;
        let settings = window::gear(c);
        c.round_box(settings, CONTROL, t.raised, c.fade("settings", settings, self.hot == Some(Hit::Settings)));
        c.symbol("\u{E713}", settings, 14.0, t.text)?;
        self.spots.push((settings, Hit::Settings));

        let (y, high) = (TITLE * d + 3.0 * d, 42.0 * d);
        let name = match &self.folder {
            Some(folder) => folder.file_name().map_or(folder.to_string_lossy(), |n| n.to_string_lossy()).into_owned(),
            None => "Choose a folder".into(),
        };
        let wide = (c.measure(&name, 13.0, true)? + 74.0 * d).min(c.width * 0.3);
        let folder = rect(8.0 * d, y, 8.0 * d + wide, y + high);
        c.round_box(folder, 10.0, t.raised, 0.75 + 0.25 * c.fade("folder", folder, self.hot == Some(Hit::Folder)));
        c.symbol("\u{E8B7}", rect(folder.left + 8.0 * d, y, folder.left + 36.0 * d, y + high), 15.0, t.accent)?;
        let words = rect(folder.left + 40.0 * d, y, folder.right - 28.0 * d, y + high);
        c.line_in(&name, words, 13.0, true, Align::Left, t.text)?;
        c.symbol("\u{E70D}", rect(folder.right - 28.0 * d, y, folder.right - 6.0 * d, y + high), 9.0, t.dim)?;
        self.spots.push((folder, Hit::Folder));
        if self.folder.is_none() {
            return Ok(());
        }

        let area = rect(folder.right + 8.0 * d, y, c.width - 8.0 * d, y + high);
        c.field(area, true);
        c.symbol("\u{E721}", rect(area.left + 6.0 * d, y, area.left + 38.0 * d, y + high), 15.0, t.dim)?;
        let end = area.right - 40.0 * d;
        let field = rect(area.left + 42.0 * d, y, end, y + high);
        self.words.draw(c, field, 16.0, true, "Words to find")?;
        self.spots.push((area, Hit::Words));
        if !self.words.is_empty() {
            let clear = rect(end + 4.0 * d, y + 6.0 * d, area.right - 6.0 * d, y + high - 6.0 * d);
            c.round_box(clear, 7.0, t.raised, c.fade("clear", clear, self.hot == Some(Hit::Clear)));
            c.symbol("\u{E711}", clear, 11.0, t.dim)?;
            self.spots.push((clear, Hit::Clear));
        }
        Ok(())
    }

    /// Why the list is empty.
    fn nothing(&self) -> (&'static str, String) {
        let folder = self.folder.as_ref().map(|f| f.display().to_string()).unwrap_or_default();
        if self.index.is_none() || self.index.as_ref().is_some_and(|i| i.list.docs.is_empty()) {
            if !self.progress.error.is_empty() {
                return ("This folder can’t be read", self.progress.error.clone());
            }
            if self.worker.is_some() || !self.looked {
                return match self.progress.total {
                    0 => ("Looking…", folder),
                    n => ("Reading for the first time", format!("{}. It is done only once.", counted(n))),
                };
            }
            return ("No documents here", folder);
        }
        if self.problems {
            return ("All could be read", String::new());
        }
        let more = if self.worker.is_some() { " so far" } else { "" };
        ("Nothing found", format!("No document{more} has all these words."))
    }

    fn paint_list(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        c.card(area, CARD);
        let list = rect(area.left, area.top + 6.0 * d, area.right, area.bottom - 6.0 * d);
        self.fit = (((list.bottom - list.top) / (ROW * d)) as usize).max(1);
        let Some(found) = self.found.clone().filter(|f| !f.rows.is_empty()) else {
            self.line.hide();
            let (title, body) = self.nothing();
            return c.message(area, title, &body);
        };
        let count = found.rows.len();
        self.scroll = self.scroll.min(count.saturating_sub(self.fit));
        let roll = c.roll("documents", self.scroll, ROW * d);
        let (spots, clip) = (self.spots.len(), c.clip(list));
        for row in roll.first..(roll.first + self.fit + 1).min(count) {
            let Some(doc) = self.doc(row) else { continue };
            let y = list.top + (row - roll.first) as f32 * ROW * d - roll.up;
            let line = rect(area.left + 6.0 * d, y + d, area.right - 14.0 * d, y + (ROW - 1.0) * d);
            let hit = Hit::Doc(row);
            if row == self.marked {
                c.round_box(line, 8.0, t.accent, 0.2);
            } else {
                c.round_box(line, 8.0, t.raised, 0.8 * c.fade(("doc", row), line, self.hot.as_ref() == Some(&hit)));
            }
            let sign = rect(line.left + 6.0 * d, y + 4.0 * d, line.left + 34.0 * d, y + 28.0 * d);
            c.symbol(symbol(doc.name()), sign, 15.0, t.accent)?;
            let left = line.left + 40.0 * d;
            let at = |from: f32, to: f32, right: f32| rect(left, y + from * d, right, y + to * d);
            let end = line.right - 10.0 * d;
            let times = found.results.as_ref().and_then(|r| r.documents.get(row)).map_or(0, |m| m.count);
            let mut right = end;
            if times > 0 {
                let words = text::count(times.into());
                let wide = c.measure(&words, 11.0, true)? + 14.0 * d;
                let bubble = rect(end - wide, y + 7.0 * d, end, y + 25.0 * d);
                c.round_box(bubble, 9.0, t.raised, 1.0);
                c.line_in(&words, bubble, 11.0, true, Align::Centre, t.dim)?;
                right = bubble.left - 8.0 * d;
            }
            c.line_in(doc.name(), at(4.0, 26.0, right), 13.0, true, Align::Left, t.text)?;
            let place = if doc.folder().is_empty() { String::new() } else { format!("{} · ", doc.folder()) };
            let detail = format!("{place}{} · {}", text::date(doc.modified), text::size(doc.size));
            c.line_in(&detail, at(23.0, 41.0, end), 11.0, false, Align::Left, t.dim)?;
            let below = at(41.0, 60.0, end);
            if let Some(line) = self.lines.get(&row).filter(|_| times > 0) {
                c.marked(&line.text, &line.marks, below, 12.0, false, t.text)?;
            } else if let Some(problem) = doc.problem {
                c.line_in(why(problem), below, 12.0, false, Align::Left, t.bad)?;
            }
            self.spots.push((line, hit));
        }
        drop(clip);
        fast_common::page::within(&mut self.spots, spots, list);
        let most = count.saturating_sub(self.fit).max(1) as f32;
        let part = self.fit as f32 / count as f32;
        self.line.draw(c, list, area.right - 7.0 * d, part, roll.at / most, t.dim);
        Ok(())
    }

    fn paint_places(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        c.card(area, CARD);
        let searched = self.found.as_ref().is_some_and(|f| f.results.is_some());
        let Some(doc) = self.chosen().cloned() else {
            self.place_line.hide();
            return Ok(());
        };
        if !searched {
            self.place_line.hide();
            let (title, body) = match doc.problem.filter(|_| self.problems) {
                Some(problem) => (doc.name(), why(problem)),
                None => (
                    "Type what you are looking for",
                    "All words must be in a document. “Words in quotes” stand together, and -word leaves out what has it.",
                ),
            };
            return c.message(area, title, body);
        }
        let head = rect(area.left + 18.0 * d, area.top + 10.0 * d, area.right - 18.0 * d, area.top + 34.0 * d);
        let count = self.places.as_ref().map_or(0, |p| p.count);
        let words = match count {
            0 => String::new(),
            n => text::plural(n as u64, "place"),
        };
        let wide = c.measure(&words, 12.0, false)?;
        c.line_in(&words, head, 12.0, false, Align::Right, t.dim)?;
        let name = rect(head.left, head.top, head.right - wide - 14.0 * d, head.bottom);
        c.line_in(doc.name(), name, 15.0, true, Align::Left, t.text)?;
        let list = rect(area.left, area.top + 42.0 * d, area.right, area.bottom - 6.0 * d);
        self.place_fit = (((list.bottom - list.top) / (PLACE * d)) as usize).max(1);
        self.place_scroll = self.place_scroll.min(count.saturating_sub(self.place_fit));
        let Some(places) = &self.places else {
            self.place_line.hide();
            return Ok(());
        };
        // as wide as the longest number
        let last = places.lines.iter().map(|l| l.part).max().unwrap_or(0);
        let unit = if doc.parts == Parts::Slides { "Slide" } else { "Page" };
        let name = places.lines.first().is_some_and(|l| l.in_name);
        let column = match (last, name) {
            (0, false) => 0.0,
            (0, true) => c.measure("Name", 11.0, true)? + 16.0 * d,
            (n, _) => c.measure(&format!("{unit} {n}"), 11.0, true)?.max(c.measure("Name", 11.0, true)?) + 16.0 * d,
        };
        let roll = c.roll(("places", self.marked), self.place_scroll, PLACE * d);
        let (spots, clip) = (self.spots.len(), c.clip(list));
        for (at, one) in places.lines.iter().enumerate().skip(roll.first).take(self.place_fit + 1) {
            let y = list.top + (at - roll.first) as f32 * PLACE * d - roll.up;
            let line = rect(area.left + 8.0 * d, y + d, area.right - 14.0 * d, y + (PLACE - 1.0) * d);
            let hit = Hit::Place(at);
            c.round_box(line, 8.0, t.raised, 0.8 * c.fade(("place", at), line, self.hot.as_ref() == Some(&hit)));
            let part = match one.part {
                _ if one.in_name => "Name".into(),
                0 => String::new(),
                n => format!("{unit} {n}"),
            };
            let left = line.left + 10.0 * d;
            let label = rect(left, y + 8.0 * d, left + column, y + 26.0 * d);
            c.line_in(&part, label, 11.0, true, Align::Left, t.accent)?;
            let words = rect(left + column, y + 9.0 * d, line.right - 10.0 * d, y + 49.0 * d);
            c.marked(&one.text, &one.marks, words, 13.0, true, t.text)?;
            self.spots.push((line, hit));
        }
        drop(clip);
        fast_common::page::within(&mut self.spots, spots, list);
        let most = count.saturating_sub(self.place_fit).max(1) as f32;
        let part = self.place_fit as f32 / count.max(1) as f32;
        self.place_line.draw(c, list, area.right - 7.0 * d, part, roll.at / most, t.dim);
        Ok(())
    }

    fn paint_status(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let line = rect(20.0 * d, c.height - 32.0 * d, c.width - 20.0 * d, c.height - 4.0 * d);
        let mut words = String::new();
        if let Some(found) = &self.found {
            let all = found.index.list.docs.len();
            words = match &found.results {
                Some(results) if results.documents.is_empty() => String::new(),
                Some(results) => {
                    let took = found.took.as_secs_f64() * 1000.0;
                    let took = if took < 0.1 { "less than 0.1".into() } else { format!("{took:.1}") };
                    let count = results.documents.len();
                    let places = text::plural(results.places, "place");
                    format!("{places} in {} of {}, in {took} ms", text::count(count as u64), counted(all))
                }
                None if self.problems => format!("{} couldn’t be read", counted(found.rows.len())),
                None => counted(all),
            };
            if let Some(results) = &found.results {
                for (typed, instead) in &results.instead {
                    words = format!("“{typed}” is nowhere, so this is “{instead}”. {words}");
                }
            }
        }
        // what is going on, on the right
        let mut right = line.right;
        let (total, read) = (self.progress.total, self.progress.read);
        if self.worker.is_some() && total > 0 {
            let bar = rect(right - 120.0 * d, line.top + 11.0 * d, right, line.bottom - 11.0 * d);
            c.round_box(bar, 3.0, t.raised, 1.0);
            let end = bar.left + (bar.right - bar.left) * (read as f32 / total as f32).clamp(0.03, 1.0);
            c.round_box(rect(bar.left, bar.top, end, bar.bottom), 3.0, t.accent, 1.0);
            let state = format!("Reading {} of {}", text::count(read as u64), text::count(total as u64));
            let wide = c.measure(&state, 12.0, false)?;
            let place = rect(bar.left - wide - 12.0 * d, line.top, bar.left - 10.0 * d, line.bottom);
            c.line_in(&state, place, 12.0, false, Align::Left, t.dim)?;
            right = place.left - 12.0 * d;
        } else if !self.progress.error.is_empty() && self.index.is_some() {
            let state = format!("This is from last time: {}", self.progress.error);
            let wide = c.measure(&state, 12.0, false)?.min(line.right * 0.5);
            c.line_in(&state, rect(right - wide, line.top, right, line.bottom), 12.0, false, Align::Left, t.bad)?;
            right -= wide + 12.0 * d;
        } else {
            let bad = self.index.as_ref().map_or(0, |i| i.list.docs.iter().filter(|d| d.problem.is_some()).count());
            if bad > 0 {
                let label =
                    if self.problems { "Show all documents".into() } else { format!("{bad} couldn’t be read") };
                let wide = c.measure(&label, 12.0, true)? + 20.0 * d;
                let button = rect(right - wide, line.top + 2.0 * d, right, line.bottom - 2.0 * d);
                let hot = c.fade("problems", button, self.hot == Some(Hit::Problems));
                c.round_box(button, 7.0, t.raised, 0.6 + 0.4 * hot);
                c.line_in(&label, button, 12.0, true, Align::Centre, t.dim)?;
                self.spots.push((button, Hit::Problems));
                right = button.left - 12.0 * d;
            }
        }
        c.line_in(&words, rect(line.left, line.top, right, line.bottom), 12.0, false, Align::Left, t.dim)
    }

    fn paint_settings(&mut self, c: &Canvas, section: Section) -> Result<()> {
        let tabs = [
            (Section::General, "\u{E713}", "General"),
            (Section::Folders, "\u{E8B7}", "Folders"),
            (Section::About, "\u{EB52}", "About"),
        ];
        let tabs = tabs.map(|(s, symbol, name)| TabItem { symbol, name, open: s == section, action: Hit::Section(s) });
        let top = TITLE * c.dpi;
        let mut p = Page::new(c, "Settings", &tabs, self.hot.clone(), top, Some(Hit::Close), Hit::Author)?;
        p.scrolled(section as u32, |p| {
        match section {
            Section::General => {
                p.title("General")?;
                p.theme(Hit::Theme)?;
                p.card(
                    "How to search",
                    "red car finds documents with both words. “red car” finds them one after the other. -blue leaves out what \
                     has that word. The beginning of a word is enough, and é is found with e.",
                    0.0,
                )?;
                p.card(
                    "Keys",
                    "Up and Down choose a document, Enter opens it, Ctrl+Enter shows it in its folder, Esc clears the words, \
                     Ctrl+O chooses a folder, F5 looks for new documents.",
                    0.0,
                )?;
            }
            Section::Folders => {
                p.title("Folders")?;
                p.card(
                    "What is kept",
                    "The words and the text of your documents, on this PC and only for you. That is why a search doesn’t open a \
                     single document. New and changed ones are read when you come back to this window.",
                    0.0,
                )?;
                for (folder, size) in &self.known {
                    let name = folder.to_string_lossy();
                    let buttons =
                        [("Open", true, Hit::Use(folder.clone())), ("Forget", false, Hit::Forget(folder.clone()))];
                    let detail = format!("{} on the disk. The documents stay when you forget it.", text::size(*size));
                    p.card_buttons(&name, &detail, &buttons)?;
                }
            }
            Section::About => p.about(
                "Fast Documents",
                "Every word, in every document",
                "hayro, cfb, zip, lz4_flex and windows-rs",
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
