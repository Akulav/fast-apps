//! Drawing. Everything that can be pressed goes into `spots` while it is painted.

use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use fast_common::canvas::{Align, CARD, CONTROL, Canvas, PANEL, Rect, rect};
use fast_common::page::{self, Page, TabItem};
use fast_common::text;
use fast_common::window::{self, NAME, TITLE};
use windows::core::Result;

use crate::erase::plain;
use crate::write::Passes;
use crate::{Eraser, HELD, Hit, Screen, Section};

const SIDE: f32 = page::WIDE;
const ROW: f32 = 40.0;

impl Eraser {
    pub fn paint(&mut self, c: &Canvas) -> Result<()> {
        self.spots.clear();
        self.notice_area = c.notice_box();
        if let Some(section) = self.section {
            self.paint_settings(c, section)?;
        } else {
            self.paint_frame(c)?;
            let mut p = self.page(c);
            if self.job.is_some() {
                self.paint_job(&mut p)?;
            } else if self.report.is_some() {
                self.paint_report(&mut p)?;
            } else {
                match self.screen {
                    Screen::Files => self.paint_files(&mut p)?,
                    Screen::Space => self.paint_space(&mut p)?,
                }
            }
            self.spots.extend(p.spots);
            self.paint_card(c)?;
        }
        match &self.notice {
            Some((words, _)) => c.notice(words),
            None => Ok(()),
        }
    }

    /// The strip at the top, and the two things it can do on the left.
    fn paint_frame(&mut self, c: &Canvas) -> Result<()> {
        let d = c.dpi;
        let top = TITLE * d;
        window::name(c, "Fast Disk Eraser", NAME)?;

        let screens = [(Screen::Files, "\u{E8A5}", "Files and folders"), (Screen::Space, "\u{EDA2}", "Free space")];
        let bar = rect(8.0 * d, top + 4.0 * d, (SIDE - 4.0) * d, c.height - 8.0 * d);
        page::side_bar(c, bar);
        let mut p = Page { canvas: c, hot: self.hot, spots: Vec::new(), left: 0.0, right: 0.0, y: 0.0 };
        for (i, (screen, symbol, name)) in screens.into_iter().enumerate() {
            let y = bar.top + (8.0 + 42.0 * i as f32) * d;
            let area = rect(bar.left + 8.0 * d, y, bar.right - 8.0 * d, y + 38.0 * d);
            let open = self.screen == screen;
            p.side_item(area, &TabItem { symbol, name, open, action: Hit::Screen(screen) })?;
        }
        let foot = rect(bar.left + 8.0 * d, bar.bottom - 46.0 * d, bar.right - 8.0 * d, bar.bottom - 8.0 * d);
        p.side_item(foot, &TabItem { symbol: "\u{E713}", name: "Settings", open: false, action: Hit::Settings })?;
        // one thing at a time
        if self.job.is_none() {
            self.spots.extend(p.spots);
        }
        Ok(())
    }

    fn page<'a>(&self, c: &'a Canvas) -> Page<'a, Hit> {
        let d = c.dpi;
        let (left, right) = page::middle(c, SIDE * d, 960.0);
        Page { canvas: c, hot: self.hot, spots: Vec::new(), left, right, y: (TITLE + 10.0) * d }
    }

    fn head(p: &mut Page<Hit>, title: &str, words: &str) -> Result<()> {
        let (c, width) = (p.canvas, p.right - p.left);
        p.y += c.text(title, p.left, p.y, width, 24.0, true, c.theme.text)? + 4.0 * c.dpi;
        p.y += c.text(words, p.left, p.y, width, 14.0, false, c.theme.dim)? + 16.0 * c.dpi;
        p.y = p.y.round();
        Ok(())
    }

    fn paint_files(&mut self, p: &mut Page<Hit>) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        Self::head(
            p,
            "Erase files for good",
            "They are overwritten before they are deleted, so that recovery programs find nothing.",
        )?;
        let empty = self.entries.is_empty();
        // the options and the button below always stay in sight
        let room = c.height - p.y - 268.0 * d;
        self.rows = ((room - 12.0 * d) / (ROW * d)).max(2.0) as usize;
        self.first = self.first.min(self.entries.len().saturating_sub(self.rows));
        let area = rect(p.left, p.y, p.right, p.y + (self.rows as f32 * ROW + 12.0) * d);
        c.card(area, CARD);
        if empty {
            let words = if self.adding > 0 { "Looking at the files…" } else { "Drop files and folders here" };
            let middle = (area.top + area.bottom) / 2.0;
            let tall = area.bottom - area.top > 120.0 * d;
            let line = if tall { rect(area.left, middle + 8.0 * d, area.right, middle + 32.0 * d) } else { area };
            if tall {
                c.symbol("\u{E838}", rect(area.left, middle - 40.0 * d, area.right, middle), 30.0, t.dim)?;
            }
            c.line_in(words, line, 14.0, false, Align::Centre, t.dim)?;
        }
        let inner = rect(area.left, area.top + 6.0 * d, area.right, area.bottom - 6.0 * d);
        let roll = c.roll("entries", self.first, ROW * d);
        let (spots, clip) = (p.spots.len(), c.clip(inner));
        for (i, entry) in self.entries.iter().enumerate().skip(roll.first).take(self.rows + 1) {
            let y = inner.top + (i - roll.first) as f32 * ROW * d - roll.up;
            let line = rect(area.left + 14.0 * d, y, area.right - 8.0 * d, y + ROW * d);
            let symbol = match (entry.link, entry.folder) {
                (true, _) => "\u{E71B}",
                (_, true) => "\u{E8B7}",
                _ => "\u{E8A5}",
            };
            c.symbol(symbol, rect(line.left, line.top, line.left + 24.0 * d, line.bottom), 15.0, t.accent)?;
            let cross = rect(line.right - 32.0 * d, line.top + 4.0 * d, line.right, line.bottom - 4.0 * d);
            let hit = Hit::Remove(i);
            if p.is_hot(&hit) {
                c.round_box(cross, 8.0, t.raised, 1.0);
            }
            c.symbol("\u{E711}", cross, 11.0, t.dim)?;
            p.spots.push((cross, hit));
            let mut detail = match (entry.link, entry.folder) {
                (true, _) => "only the link".to_string(),
                (_, true) => format!("{}, {}", text::plural(entry.files, "file"), text::size(entry.bytes)),
                _ => text::size(entry.bytes),
            };
            if entry.closed > 0 {
                detail = format!("{} can’t be opened  ·  {detail}", text::count(entry.closed));
            }
            let edge = cross.left - 10.0 * d;
            c.line_in(&detail, rect(line.left, line.top, edge, line.bottom), 13.0, false, Align::Right, t.dim)?;
            let end = edge - c.measure(&detail, 13.0, false)? - 14.0 * d;
            let left = line.left + 34.0 * d;
            let whole = plain(&entry.path);
            let (folder, name) = whole.rsplit_once('\\').unwrap_or(("", &whole));
            c.line_in(name, rect(left, line.top, end, line.bottom), 14.0, true, Align::Left, t.text)?;
            let after = left + c.measure(name, 14.0, true)? + 12.0 * d;
            if after + 40.0 * d < end {
                c.line_in(folder, rect(after, line.top, end, line.bottom), 12.0, false, Align::Left, t.dim)?;
            }
        }
        drop(clip);
        page::within(&mut p.spots, spots, inner);
        let y = area.bottom + 8.0 * d;
        let next = p.button("Add a file…", p.left, y, false, Hit::AddFile)?;
        let next = p.button("Add a folder…", next, y, false, Hit::AddFolder)?;
        let mut after = next;
        if !empty {
            after = p.button("Clear the list", next, y, false, Hit::Clear)?;
        }
        let hidden = self.entries.len().saturating_sub(self.rows);
        let words = match (self.adding > 0 && !empty, hidden) {
            (true, _) => "Looking at the files…".to_string(),
            (_, 0) => String::new(),
            (_, n) => format!("{} more, scroll to see them", text::count(n as u64)),
        };
        c.line_in(&words, rect(after, y, p.right, y + 34.0 * d), 12.0, false, Align::Right, t.dim)?;
        p.y = y + 44.0 * d;
        self.paint_passes(p)?;
        p.switch(
            "Check afterwards",
            "Reads everything back from the disk to see that it was overwritten.",
            self.check,
            Hit::Check,
        )?;
        self.paint_erase(p)
    }

    fn paint_passes(&self, p: &mut Page<Hit>) -> Result<()> {
        let words = match self.passes {
            Passes::Once => "Random data, once. That is enough for every disk of today.",
            Passes::Three => "Zeros, ones, then random data. Takes three times as long.",
            Passes::Seven => "Seven times. It wears out an SSD, and is no safer than once.",
        };
        let choice = |name, passes| (name, self.passes == passes, Hit::Passes(passes));
        let choices =
            [choice("Once", Passes::Once), choice("3 times", Passes::Three), choice("7 times", Passes::Seven)];
        p.choice("Overwrite", words, &choices)
    }

    /// The button that has to be held.
    fn paint_erase(&self, p: &mut Page<Hit>) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let target = self.target();
        let words = match (&target, self.hold) {
            (Some(target), true) => format!("Hold to erase {target}"),
            (Some(target), false) => format!("Erase {target}…"),
            _ => "Erase".into(),
        };
        let y = p.y + 4.0 * d;
        let width = p.button_width(&words)?.max(160.0 * d).min(p.right - p.left);
        let area = rect(p.left, y, p.left + width, y + 38.0 * d);
        if target.is_none() {
            c.card(area, CONTROL);
            return c.line_in(&words, area, 13.0, true, Align::Centre, t.dim);
        }
        p.ring(area, 10.0, &Hit::Erase);
        c.round_box(area, 10.0, t.accent, 1.0);
        c.round_box(area, 10.0, t.on_accent, 0.09 * c.fade("erase", area, p.is_hot(&Hit::Erase)));
        if let Some(held) = self.held {
            let part = (held.elapsed().as_secs_f32() / HELD.as_secs_f32()).min(1.0);
            let filled = rect(area.left, area.top, area.left + width * part, area.bottom);
            c.clipped(filled, || c.round_box(area, 10.0, 0xc42b2b, 1.0));
        }
        c.line_in(&words, area, 13.0, true, Align::Centre, t.on_accent)?;
        p.spots.push((area, Hit::Erase));
        Ok(())
    }

    fn paint_space(&mut self, p: &mut Page<Hit>) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let words = "Overwrites what you deleted earlier. Your files stay, but the drive is completely full while this runs, and other programs can’t save to it.";
        Self::head(p, "Clean the free space", words)?;
        let drives = self.drives.as_deref().unwrap_or_default();
        const LINE: f32 = 44.0;
        let windows = self.chosen().is_some_and(|d| d.windows);
        let below = if windows { 280.0 } else { 200.0 };
        let fit = ((c.height - p.y - below * d) / (LINE * d)).max(2.0) as usize;
        let chosen = drives.iter().position(|x| Some(&x.about.path) == self.drive.as_ref()).unwrap_or(0);
        let first = if drives.len() > fit { chosen.saturating_sub(fit / 2).min(drives.len() - fit) } else { 0 };
        let shown = drives.len().clamp(1, fit);
        let area = rect(p.left, p.y, p.right, p.y + (shown as f32 * LINE + 12.0) * d);
        c.card(area, CARD);
        if drives.is_empty() {
            let words = if self.drives.is_none() { "Looking for drives…" } else { "There is no drive to write to" };
            c.line_in(words, area, 14.0, false, Align::Centre, t.dim)?;
        }
        for (i, drive) in drives.iter().enumerate().skip(first).take(shown) {
            let y = area.top + (6.0 + (i - first) as f32 * LINE) * d;
            let line = rect(area.left + 6.0 * d, y, area.right - 6.0 * d, y + LINE * d);
            let (hit, on) = (Hit::Drive(i), Some(&drive.about.path) == self.drive.as_ref());
            if on || p.is_hot(&hit) {
                c.round_box(line, 8.0, t.raised, if on { 1.0 } else { 0.5 });
            }
            let (x, middle) = (line.left + 19.0 * d, (line.top + line.bottom) / 2.0);
            c.circle(x, middle, 7.0 * d, if on { t.accent } else { t.line });
            c.circle(x, middle, if on { 3.0 } else { 5.5 } * d, if on { t.on_accent } else { t.surface });
            let words = rect(line.left + 38.0 * d, line.top, line.right - 12.0 * d, line.bottom);
            let mut about = vec![drive.system.as_str()];
            if drive.windows {
                about.push("Windows runs from here");
            }
            let free = format!("{} of {} free", text::size(drive.about.free), text::size(drive.about.total));
            about.push(&free);
            let about = about.join("  ·  ");
            c.line_in(&about, words, 13.0, false, Align::Right, t.dim)?;
            let end = words.right - c.measure(&about, 13.0, false)? - 12.0 * d;
            c.line_in(&drive.name(), rect(words.left, words.top, end, words.bottom), 14.0, on, Align::Left, t.text)?;
            p.spots.push((line, hit));
        }
        p.y = area.bottom + 8.0 * d;
        self.paint_passes(p)?;
        if windows {
            p.switch(
                "I understand: this is the drive Windows runs from",
                "It is completely full for a while. Save your work and close other programs first.",
                self.understood,
                Hit::Understood,
            )?;
        }
        self.paint_erase(p)?;
        let y = p.y + 52.0 * d;
        if self.chosen().is_some_and(|d| !d.turns) && y + 40.0 * d < c.height {
            let words = "An SSD or a stick keeps some spare room that no program can reach, so a trace may stay there.";
            c.text(words, p.left, y, p.right - p.left, 13.0, false, t.dim)?;
        }
        Ok(())
    }

    /// While it runs.
    fn paint_job(&self, p: &mut Page<Hit>) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let Some(job) = &self.job else { return Ok(()) };
        let stopping = job.progress.stopped();
        let title = if stopping { "Stopping…" } else { &job.title };
        let words = if job.files {
            "Closing the window stops it, too. What is erased by then is gone."
        } else {
            "The drive is completely full for a while. If you stop or close the window, the space is free again."
        };
        Self::head(p, title, words)?;
        let area = rect(p.left, p.y, p.right, p.y + 104.0 * d);
        c.card(area, CARD);
        let line = |top: f32| {
            rect(area.left + 18.0 * d, area.top + top * d, area.right - 18.0 * d, area.top + (top + 20.0) * d)
        };
        let part = job.part();
        let percent = part.map_or("…".into(), |p| format!("{} %", (p * 100.0) as u32));
        c.line_in(&percent, line(14.0), 14.0, true, Align::Right, t.text)?;
        let (what, which) = job.progress.what.lock().unwrap().clone();
        let mut first = line(14.0);
        first.right -= 60.0 * d;
        c.line_in(what, first, 14.0, true, Align::Left, t.text)?;
        first.left += c.measure(what, 14.0, true)? + 12.0 * d;
        let name = which.rsplit_once('\\').map_or(which.as_str(), |w| w.1);
        c.line_in(name, first, 13.0, false, Align::Left, t.dim)?;
        let bar = line(46.0);
        p.bar(rect(bar.left, bar.top, bar.right, bar.top + 8.0 * d), part.unwrap_or(0.0), t.accent);

        let (done, all) = (job.progress.done.load(Relaxed), job.progress.all.load(Relaxed));
        let spent = job.start.elapsed();
        let mut words = vec![format!("{} of {}", text::size(done), text::size(all))];
        if spent > Duration::from_secs(2) && done > 0 && !stopping {
            let speed = done as f64 / spent.as_secs_f64();
            words.push(format!("{}/s", text::size(speed as u64)));
            let left = Duration::from_secs_f64(all.saturating_sub(done) as f64 / speed);
            words.push(format!("{} left", text::spell(left)));
        }
        c.line_in(&words.join("  ·  "), line(68.0), 13.0, false, Align::Left, t.dim)?;
        if !stopping {
            p.button("Stop", p.left, area.bottom + 12.0 * d, false, Hit::Stop)?;
        }
        Ok(())
    }

    fn paint_report(&mut self, p: &mut Page<Hit>) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let Some(report) = &self.report else { return Ok(()) };
        let mark = rect(p.left, p.y, p.left + 44.0 * d, p.y + 44.0 * d);
        let (symbol, ink) = if report.good { ("\u{E73E}", t.good) } else { ("\u{E7BA}", t.bad) };
        c.symbol(symbol, mark, 28.0, ink)?;
        p.y = mark.bottom + 8.0 * d;
        Self::head(p, &report.title, &report.words)?;
        if !report.failures.is_empty() {
            self.rows = ((c.height - p.y - 90.0 * d) / (ROW * d)).max(1.0) as usize;
            self.first = self.first.min(report.failures.len().saturating_sub(self.rows));
            let shown = report.failures.len().min(self.rows);
            let area = rect(p.left, p.y, p.right, p.y + (shown as f32 * ROW + 12.0) * d);
            c.card(area, CARD);
            let roll = c.roll("failures", self.first, ROW * d);
            let _clip = c.clip(rect(area.left, area.top + 6.0 * d, area.right, area.bottom - 6.0 * d));
            for (i, failure) in report.failures.iter().skip(roll.first).take(shown + 1).enumerate() {
                let y = area.top + (6.0 + i as f32 * ROW) * d - roll.up;
                let line = |top: f32| {
                    let left = area.left + 16.0 * d;
                    rect(left, y + top * d, area.right - 16.0 * d, y + (top + 18.0) * d)
                };
                c.line_in(&plain(&failure.path), line(2.0), 13.0, true, Align::Left, t.text)?;
                c.line_in(&failure.why, line(20.0), 12.0, false, Align::Left, t.dim)?;
            }
            p.y = area.bottom + 12.0 * d;
        }
        let next = p.button("Done", p.left, p.y, true, Hit::Done)?;
        if !report.failures.is_empty() {
            p.button("Try these again", next, p.y, false, Hit::Again)?;
        }
        Ok(())
    }

    fn paint_card(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let Some(card) = &self.card else { return Ok(()) };
        let whole = rect(0.0, TITLE * d, c.width, c.height);
        c.fill(whole, t.background, 0.7);
        self.spots.clear(); // only the answers can be pressed
        self.spots.push((whole, Hit::Card));
        let width = (460.0 * d).min(c.width - 40.0 * d);
        let text_width = width - 48.0 * d;
        let title = c.measure_height(&card.title, 18.0, text_width)?;
        let words = c.measure_height(&card.words, 14.0, text_width)?;
        let height = (title + words + (24.0 + 10.0 + 20.0 + 34.0 + 22.0) * d).round();
        let (x, y) = (((c.width - width) / 2.0).round(), ((c.height - height) / 2.0).round());
        let area: Rect = rect(x, y, x + width, y + height);
        c.panel(area, PANEL);
        c.text(&card.title, x + 24.0 * d, y + 22.0 * d, text_width, 18.0, true, t.text)?;
        c.text(&card.words, x + 24.0 * d, y + 32.0 * d + title, text_width, 14.0, false, t.dim)?;
        let mut p = Page { canvas: c, hot: self.hot, spots: Vec::new(), left: x, right: area.right, y };
        // the main one is rightmost
        let mut right = area.right - 22.0 * d;
        for (name, main, hit) in &card.buttons {
            let left = right - p.button_width(name)?;
            p.button(name, left, area.bottom - 56.0 * d, *main, *hit)?;
            right = left - 10.0 * d;
        }
        self.spots.extend(p.spots);
        Ok(())
    }

    fn paint_settings(&mut self, c: &Canvas, section: Section) -> Result<()> {
        let tabs = [(Section::General, "\u{E713}", "General"), (Section::About, "\u{EB52}", "About")];
        let tabs = tabs.map(|(s, symbol, name)| TabItem { symbol, name, open: s == section, action: Hit::Section(s) });
        let top = TITLE * c.dpi;
        let mut p = Page::new(c, "Settings", &tabs, self.hot, top, Some(Hit::CloseSettings), Hit::Author)?;
        p.scrolled(section as u32, |p| {
        match section {
            Section::General => {
                p.title("General")?;
                p.theme(Hit::Theme)?;
                p.switch(
                    "Hold the button to erase",
                    "So that a slip of the mouse erases nothing. Otherwise it asks you once more.",
                    self.hold,
                    Hit::Hold,
                )?;
                p.card(
                    "SSDs and USB sticks",
                    "They decide themselves where they write, so an old copy of a file can stay in a place no program can \
                     reach. To be sure with a whole SSD, encrypt it from the start.",
                    0.0,
                )?;
                p.card(
                    "What it doesn’t reach",
                    "Copies elsewhere: backups, the cloud, earlier versions Windows kept, and what other programs remember \
                     about a file.",
                    0.0,
                )?;
            }
            Section::About => p.about(
                "Fast Disk Eraser",
                "Gone means gone",
                "windows-rs.",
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
