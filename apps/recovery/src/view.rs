//! Drawing. Everything that can be pressed goes into `spots` while it is painted.

use fast_common::canvas::{Align, CARD, CONTROL, Canvas, PANEL, Rect, inset, rect};
use fast_common::page::{Page, TabItem};
use fast_common::text;
use fast_common::theme::Tint;
use fast_common::window::{self, TITLE};
use fast_recovery::device::{DeviceInfo, PartitionInfo};
use fast_recovery::kinds::Category;
use fast_recovery::recover::Layout;
use fast_recovery::scan::{Phase, Session};
use windows::core::Result;

use crate::preview::Look;
use crate::results::{Column, Condition};
use crate::{Hit, Recovery, Screen, Section, work};

const SIDE: f32 = 208.0;
const LOOK: f32 = 300.0;
const ROW: f32 = 34.0;
const HEADER: f32 = 34.0;
const FOOT: f32 = 56.0;

const KINDS: [(Category, &str, &str); 6] = [
    (Category::Images, "\u{EB9F}", "Pictures"),
    (Category::Video, "\u{E714}", "Videos"),
    (Category::Audio, "\u{E8D6}", "Music"),
    (Category::Documents, "\u{E8A5}", "Documents"),
    (Category::Archives, "\u{E7B8}", "Archives"),
    (Category::Other, "\u{E7C3}", "Other files"),
];

fn symbol_of(kind: Category) -> &'static str {
    KINDS.iter().find(|k| k.0 == kind).map_or("\u{E7C3}", |k| k.1)
}

/// "Photos (D:)", or what else there is to say about a partition.
fn name_of(part: &PartitionInfo) -> String {
    let letters: Vec<_> = part.mount_points.iter().map(|m| m.trim_end_matches('\\')).collect();
    match (part.label.as_deref().filter(|l| !l.is_empty()), letters.is_empty()) {
        (Some(label), false) => format!("{label} ({})", letters.join(", ")),
        (None, false) => format!("Drive ({})", letters.join(", ")),
        (Some(label), true) => label.to_string(),
        (None, true) => format!("Partition {}", part.index),
    }
}

/// "USB · D:, E:"
fn about(disk: &DeviceInfo) -> String {
    let names: Vec<_> = disk.partitions.iter().filter(|p| !p.mount_points.is_empty()).map(name_of).collect();
    let mut words = vec![disk.bus.label().to_string()];
    words.push(if names.is_empty() { "nothing on it has a drive letter".into() } else { names.join(", ") });
    if disk.is_system {
        words.push("Windows runs from here".into());
    }
    words.join("  ·  ")
}

impl Recovery {
    pub fn paint(&mut self, c: &Canvas) -> Result<()> {
        self.spots.clear();
        self.notice_area = c.notice_box();
        if let Some(section) = self.section {
            self.paint_settings(c, section)?;
        } else {
            self.paint_bar(c)?;
            match self.screen {
                Screen::Start => self.paint_start(c)?,
                Screen::Plan => self.paint_plan(c)?,
                Screen::Found => self.paint_found(c)?,
            }
            self.paint_card(c)?;
        }
        match &self.notice {
            Some((words, _)) => c.notice(words),
            None => Ok(()),
        }
    }

    /// The strip at the top.
    fn paint_bar(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let top = TITLE * d;
        let mut x = 8.0 * d;
        let mut buttons = vec![("\u{E80F}", Hit::Home)];
        if self.screen == Screen::Found && !self.searching() {
            buttons.push(("\u{E74E}", Hit::SaveSearch));
        }
        for (symbol, hit) in buttons {
            self.tool(c, symbol, rect(x, 3.0 * d, x + 34.0 * d, 37.0 * d), hit)?;
            x += 38.0 * d;
        }
        let gear = window::gear(c);
        let right = gear.left;
        self.tool(c, "\u{E713}", gear, Hit::Settings)?;
        x += 8.0 * d;
        let mut end = right - 10.0 * d;
        if self.screen == Screen::Found {
            let area = rect(end - 240.0 * d, 5.0 * d, end, top - 5.0 * d);
            c.card(area, CONTROL);
            c.outline(area, 8.0, if self.typing { t.accent } else { t.line });
            c.symbol("\u{E721}", rect(area.left + 4.0 * d, area.top, area.left + 30.0 * d, area.bottom), 12.0, t.dim)?;
            let inner = rect(area.left + 34.0 * d, area.top, area.right - 10.0 * d, area.bottom);
            self.field.draw(c, inner, 13.0, self.typing, "Name or folder")?;
            self.spots.push((area, Hit::Field));
            end = area.left - 12.0 * d;
        }
        let name = match (&self.disk, self.screen) {
            (Some(disk), Screen::Plan | Screen::Found) => disk.model.as_str(),
            _ => "Fast File Recovery",
        };
        c.line_in(name, rect(x, 0.0, end, top), 13.0, true, Align::Left, t.text)
    }

    fn tool(&mut self, c: &Canvas, symbol: &str, area: Rect, hit: Hit) -> Result<()> {
        c.round_box(area, CONTROL, c.theme.raised, c.fade("tool", area, self.hot.as_ref() == Some(&hit)));
        c.symbol(symbol, area, 14.0, c.theme.text)?;
        self.spots.push((area, hit));
        Ok(())
    }

    /// A page in the middle of the window.
    fn page<'a>(&self, c: &'a Canvas, title: &str, words: &str) -> Result<Page<'a, Hit>> {
        let (d, t) = (c.dpi, c.theme);
        let width = (c.width - 64.0 * d).min(720.0 * d);
        let left = ((c.width - width) / 2.0).round();
        let mut y = (if c.height > 700.0 * d { 84.0 } else { 56.0 }) * d;
        y += c.text(title, left, y, width, 26.0, true, t.text)? + 6.0 * d;
        y += c.text(words, left, y, width, 14.0, false, t.dim)? + 22.0 * d;
        Ok(Page { canvas: c, hot: self.hot.clone(), spots: Vec::new(), left, right: left + width, y: y.round() })
    }

    fn paint_start(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let words = "Choose the disk the files were on, and stop using it: everything that is written to it can take the \
                     place of what you want back.";
        let mut p = self.page(c, "Where were your files?", words)?;
        let disks = self.disks.as_deref().unwrap_or_default();
        // the two cards below always stay in sight
        let room = c.height - p.y - 160.0 * d;
        let each = (room / disks.len().max(1) as f32).clamp(52.0 * d, 80.0 * d).round();
        let tight = each < 70.0 * d;
        for (at, disk) in disks.iter().enumerate() {
            let area = rect(p.left, p.y, p.right, p.y + each - 8.0 * d);
            let hit = Hit::Disk(at);
            c.card(area, CARD);
            c.card_shown(area, CARD, c.fade("disk", area, p.is_hot(&hit)));
            let symbol = if disk.removable { "\u{E88E}" } else { "\u{EDA2}" };
            let middle = (area.top + area.bottom) / 2.0;
            let half = if tight { 17.0 } else { 21.0 } * d;
            let tile = rect(area.left + 37.0 * d - half, middle - half, area.left + 37.0 * d + half, middle + half);
            c.tile(symbol, tile, t.tint(if disk.removable { Tint::Orange } else { Tint::Sky }))?;
            let line = |from: f32| {
                rect(area.left + 72.0 * d, middle + from * d, area.right - 20.0 * d, middle + (from + 20.0) * d)
            };
            c.line_in(
                &text::size(disk.size),
                line(if tight { -20.0 } else { -23.0 }),
                13.0,
                false,
                Align::Right,
                t.dim,
            )?;
            let name = line(if tight { -20.0 } else { -23.0 });
            c.line_in(
                &disk.model,
                rect(name.right - (name.right - name.left), name.top, name.right - 90.0 * d, name.bottom),
                15.0,
                true,
                Align::Left,
                t.text,
            )?;
            c.line_in(&about(disk), line(if tight { 0.0 } else { 3.0 }), 13.0, false, Align::Left, t.dim)?;
            p.spots.push((area, hit));
            p.y += each;
        }
        if self.disks.is_none() {
            c.text("Looking for disks…", p.left, p.y, 400.0 * d, 14.0, false, t.dim)?;
            p.y += 40.0 * d;
        }
        p.y += 4.0 * d;
        let open = |hit| [("Open…", false, hit)];
        p.card_buttons("A copy of a disk", "An image file, such as .img, .dd or .iso.", &open(Hit::OpenImage))?;
        p.card_buttons("An earlier search", "Look at it again without searching.", &open(Hit::OpenSearch))?;
        self.spots.extend(p.spots);
        Ok(())
    }

    fn paint_plan(&mut self, c: &Canvas) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let Some(disk) = self.disk.clone() else { return Ok(()) };
        let image = work::is_image(&disk);
        let words = match (image, disk.is_system) {
            (true, _) => format!("A copy of a disk, {}.", text::size(disk.size)),
            (_, true) => format!(
                "{}. Windows runs from this disk and keeps writing to it. Close everything else, and don’t install or \
                 download anything until you have your files.",
                text::size(disk.size)
            ),
            _ => format!("{}, {}. It is only read, never written to.", disk.bus.label(), text::size(disk.size)),
        };
        let mut p = self.page(c, &disk.model, &words)?;

        // where: the whole disk or a part of it, as many as fit
        let mut places = vec![(
            None,
            if image { "The whole image" } else { "The whole disk" }.to_string(),
            disk.size,
            String::new(),
        )];
        if disk.partitions.len() > 1 || disk.partitions.first().is_some_and(|p| p.len + (64 << 20) < disk.size) {
            for part in &disk.partitions {
                places.push((Some(part.index), name_of(part), part.len, part.fs.label().to_string()));
            }
        }
        const LINE: f32 = 38.0;
        let fit = ((c.height - p.y - 270.0 * d) / (LINE * d)).max(2.0) as usize;
        let chosen = places.iter().position(|p| p.0 == self.part).unwrap_or(0);
        let first = if places.len() > fit { chosen.saturating_sub(fit / 2).min(places.len() - fit) } else { 0 };
        let shown = places.len().min(fit);
        let area = rect(p.left, p.y, p.right, p.y + (shown as f32 * LINE + 12.0) * d);
        c.card(area, CARD);
        for (i, (part, name, size, system)) in places.into_iter().skip(first).take(shown).enumerate() {
            let y = area.top + (6.0 + i as f32 * LINE) * d;
            let line = rect(area.left + 6.0 * d, y, area.right - 6.0 * d, y + LINE * d);
            let (hit, on) = (Hit::Part(part), part == self.part);
            if on || p.is_hot(&hit) {
                c.round_box(line, 8.0, t.raised, if on { 1.0 } else { 0.5 });
            }
            let (x, middle) = (line.left + 19.0 * d, (line.top + line.bottom) / 2.0);
            c.circle(x, middle, 7.0 * d, if on { t.accent } else { t.line });
            c.circle(x, middle, if on { 3.0 } else { 5.5 } * d, if on { t.on_accent } else { t.surface });
            let words = rect(line.left + 38.0 * d, line.top, line.right - 12.0 * d, line.bottom);
            let detail = if system.is_empty() { text::size(size) } else { format!("{system}, {}", text::size(size)) };
            let width = c.measure(&detail, 13.0, false)?;
            c.line_in(&detail, words, 13.0, false, Align::Right, t.dim)?;
            let name_area = rect(words.left, words.top, words.right - width - 12.0 * d, words.bottom);
            c.line_in(&name, name_area, 14.0, on, Align::Left, t.text)?;
            p.spots.push((line, hit));
        }
        p.y = area.bottom + 8.0 * d;

        let words = if self.quick {
            "Reads the lists of files, where deleted ones often still stand with their name and folder. A few minutes."
        } else {
            "Also looks at every part of the disk for the beginnings of files. Finds the most. A large disk can take hours."
        };
        let choices = [("Thorough", !self.quick, Hit::Quick(false)), ("Quick", self.quick, Hit::Quick(true))];
        p.choice("How to search", words, &choices)?;
        if !image && !disk.is_system {
            p.switch(
                "Lock the disk meanwhile",
                "Nothing can write to it, and it can’t be used until the search is over.",
                self.lock,
                Hit::Lock,
            )?;
        }
        let y = p.y + 8.0 * d;
        let start = match (self.starting, self.closed()) {
            (true, _) => "One moment…",
            (_, true) => "Search as administrator",
            _ => "Search",
        };
        let next = p.button(start, p.left, y, true, Hit::Start)?;
        if !image && self.job.is_none() {
            p.button("Copy the disk first…", next, y, false, Hit::CopyDisk)?;
        }
        let words = if self.closed() {
            "Only an administrator can read a whole disk, so Windows will ask you."
        } else if !image {
            "If the disk makes noises or keeps failing, copy it first and search in the copy."
        } else {
            ""
        };
        c.text(words, p.left, y + 46.0 * d, p.right - p.left, 13.0, false, t.dim)?;
        self.spots.extend(p.spots);
        let foot = rect(12.0 * d, c.height - FOOT * d, c.width - 12.0 * d, c.height - 8.0 * d);
        self.paint_job(c, foot).map(|_| ())
    }

    // ---- what was found ----

    fn paint_found(&mut self, c: &Canvas) -> Result<()> {
        let d = c.dpi;
        let mut top = TITLE * d + 4.0 * d;
        if self.searching() {
            let strip = rect(10.0 * d, top, c.width - 10.0 * d, top + 58.0 * d);
            self.paint_search(c, strip)?;
            top = strip.bottom + 8.0 * d;
        }
        let bottom = c.height - FOOT * d;
        self.paint_kinds(c, rect(10.0 * d, top, SIDE * d, bottom))?;
        let wide = c.width > 980.0 * d;
        let right = c.width - 10.0 * d;
        let end = if wide { right - (LOOK + 8.0) * d } else { right };
        self.paint_list(c, rect((SIDE + 8.0) * d, top, end, bottom))?;
        if wide {
            self.paint_look(c, rect(end + 8.0 * d, top, right, bottom))?;
        }
        self.paint_foot(c, rect(10.0 * d, bottom, right, c.height))
    }

    /// How far the search is.
    fn paint_search(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let Some(search) = &self.search else { return Ok(()) };
        c.card(area, CARD);
        let paused = search.handle.is_paused();
        let title = match search.phase {
            _ if search.handle.is_cancelled() => "Stopping…",
            _ if paused => "Paused",
            Phase::Preparing => "Getting ready…",
            Phase::Locking => "Locking the disk…",
            Phase::QuickScan => "Reading the lists of files…",
            Phase::DeepScan => "Looking at every part of the disk…",
            Phase::Finishing => "Almost done…",
        };
        let mut words = Vec::new();
        if search.all > 0 && search.phase == Phase::DeepScan {
            words.push(format!("{} of {}", text::size(search.done), text::size(search.all)));
            if !paused && search.speed > 1.0 {
                words.push(format!("{}/s", text::size(search.speed as u64)));
                words.extend(search.left.map(|l| format!("{} left", text::spell(l))));
            }
        }
        let share = search.done as f32 / search.all.max(1) as f32;
        let edge = area.right - 88.0 * d;
        let line = rect(area.left + 16.0 * d, area.top + 9.0 * d, edge, area.top + 29.0 * d);
        let words = words.join("  ·  ");
        c.line_in(&words, line, 12.0, false, Align::Right, t.dim)?;
        let end = line.right - c.measure(&words, 12.0, false)? - 12.0 * d;
        c.line_in(title, rect(line.left, line.top, end, line.bottom), 13.0, true, Align::Left, t.text)?;
        self.bar(c, rect(line.left, area.top + 38.0 * d, edge, area.top + 44.0 * d), share, paused);
        let button = |right: f32| {
            rect(area.right - right * d, area.top + 13.0 * d, area.right - (right - 32.0) * d, area.top + 45.0 * d)
        };
        self.tool(c, if paused { "\u{E768}" } else { "\u{E769}" }, button(76.0), Hit::Pause)?;
        self.tool(c, "\u{E71A}", button(42.0), Hit::Stop)
    }

    fn bar(&self, c: &Canvas, area: Rect, share: f32, paused: bool) {
        let t = c.theme;
        c.round_box(area, 3.0, t.raised, 1.0);
        if share > 0.0 {
            let end = area.left + ((area.right - area.left) * share.min(1.0)).max(6.0 * c.dpi);
            c.round_box(rect(area.left, area.top, end, area.bottom), 3.0, if paused { t.dim } else { t.accent }, 1.0);
        }
    }

    fn paint_kinds(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        fast_common::page::side_bar(c, area);
        let mut p = Page {
            canvas: c,
            hot: self.hot.clone(),
            spots: Vec::new(),
            left: area.left + 8.0 * d,
            right: area.right - 8.0 * d,
            y: area.top + 8.0 * d,
        };
        let all = [(None, "\u{E71D}", "All files", self.list.counts.iter().sum::<u64>())];
        let kinds = KINDS.map(|(kind, symbol, name)| (Some(kind), symbol, name, self.list.counts[kind.index()]));
        for (kind, symbol, name, count) in all.into_iter().chain(kinds) {
            let line = rect(p.left, p.y, p.right, p.y + 36.0 * d);
            p.side_item(line, &TabItem { symbol, name, open: self.view.kind == kind, action: Hit::Kind(kind) })?;
            if count > 0 {
                let words = rect(line.left, line.top, line.right - 12.0 * d, line.bottom);
                c.line_in(&text::count(count), words, 12.0, false, Align::Right, t.dim)?;
            }
            p.y += 38.0 * d;
        }
        p.y += 6.0 * d;
        c.fill(rect(p.left + 10.0 * d, p.y, p.right - 10.0 * d, p.y + 1.0), t.line, 1.0);
        p.y += 8.0 * d;
        let line = rect(p.left, p.y, p.right, p.y + 36.0 * d);
        if p.is_hot(&Hit::Sound) {
            c.round_box(line, 9.0, t.raised, 0.5);
        }
        self.tick_box(c, line.left + 14.0 * d, (line.top + line.bottom) / 2.0, self.view.sound)?;
        let words = rect(line.left + 42.0 * d, line.top, line.right, line.bottom);
        c.line_in("Hide broken ones", words, 13.0, false, Align::Left, t.dim)?;
        p.spots.push((line, Hit::Sound));
        self.spots.extend(p.spots);
        Ok(())
    }

    /// A box to tick, its left edge at `x`.
    fn tick_box(&self, c: &Canvas, x: f32, middle: f32, on: bool) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let area = rect(x.round(), (middle - 8.0 * d).round(), (x + 16.0 * d).round(), (middle + 8.0 * d).round());
        if on {
            c.round_box(area, 4.0, t.accent, 1.0);
            c.symbol("\u{E73E}", area, 10.0, t.on_accent)
        } else {
            c.outline(area, 4.0, t.dim);
            Ok(())
        }
    }

    /// The scroll bar's thumb.
    pub fn thumb(&self) -> Option<Rect> {
        let (a, count) = (self.list_area, self.list.rows.len());
        if count <= self.rows || self.rows == 0 {
            return None;
        }
        let whole = a.bottom - a.top;
        let height = (whole * self.rows as f32 / count as f32).max(ROW * 0.9);
        let part = self.scroll as f32 / (count - self.rows) as f32;
        let top = a.top + (whole - height) * part;
        Some(rect(a.right - ROW * 0.4, top, a.right, top + height))
    }

    fn paint_list(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        c.card(area, CARD);
        if self.list.rows.is_empty() {
            let (title, words) = if self.searching() && self.list.counts == [0; 6] {
                ("Nothing yet", "Files show up here as soon as they are found.")
            } else if self.listing {
                ("One moment…", "")
            } else if self.list.counts == [0; 6] {
                ("Nothing was found", "")
            } else {
                ("Nothing like that", "Look for another name, or choose All files on the left.")
            };
            return c.message(area, title, words);
        }
        let width = (area.right - area.left) / d;
        let right = area.right - 18.0 * d;
        // from the right; the folder only where there is room
        let mut columns = vec![(Column::Size, right - 84.0 * d, right, "Size")];
        let mut edge = right - 96.0 * d;
        columns.push((Column::Condition, edge - 78.0 * d, edge, "Condition"));
        edge -= 90.0 * d;
        let left = area.left + 42.0 * d;
        if width > 520.0 {
            let start = left + (edge - left) * 0.58;
            columns.push((Column::Folder, start, edge, "Folder"));
            edge = start - 12.0 * d;
        }
        columns.push((Column::Name, left, edge, "Name"));
        let head = rect(area.left, area.top, area.right, area.top + HEADER * d);
        let middle = (head.top + head.bottom) / 2.0;
        self.tick_box(c, area.left + 14.0 * d, middle, self.all_ticked())?;
        self.spots.push((rect(area.left, head.top, left - 4.0 * d, head.bottom), Hit::TickAll));
        for (column, from, to, title) in &columns {
            let hit = Hit::Column(*column);
            let ink = if self.hot.as_ref() == Some(&hit) || self.view.sort == Some(*column) { t.text } else { t.dim };
            let cell = rect(*from, head.top, *to, head.bottom);
            let arrow = if self.view.down { " ↓" } else { " ↑" };
            let title = format!("{title}{}", if self.view.sort == Some(*column) { arrow } else { "" });
            let align = if *column == Column::Size { Align::Right } else { Align::Left };
            c.line_in(&title, cell, 12.0, true, align, ink)?;
            self.spots.push((cell, hit));
        }
        c.fill(rect(area.left, head.bottom, area.right, head.bottom + 1.0), t.line, 1.0);

        let list = rect(area.left, head.bottom + 4.0 * d, area.right - 4.0 * d, area.bottom - 6.0 * d);
        self.list_area = list;
        self.rows = ((list.bottom - list.top) / (ROW * d)) as usize;
        self.scroll = self.scroll.min(self.list.rows.len().saturating_sub(self.rows));
        let Some(session) = self.session.clone() else { return Ok(()) };
        let session = session.read().unwrap();
        let roll = c.roll("files", self.scroll, ROW * d);
        let (spots, clip) = (self.spots.len(), c.clip(list));
        for at in roll.first..(roll.first + self.rows + 1).min(self.list.rows.len()) {
            let y = list.top + (at - roll.first) as f32 * ROW * d - roll.up;
            let line = rect(list.left + 4.0 * d, y, list.right - 10.0 * d, y + ROW * d);
            self.paint_row(c, &session, at, line, &columns)?;
        }
        drop(clip);
        fast_common::page::within(&mut self.spots, spots, list);
        if let Some(thumb) = self.thumb() {
            let hot = self.held.is_some() || self.hot == Some(Hit::Scroll);
            let wide = if hot { 7.0 } else { 4.0 } * d;
            c.round_box(
                rect(thumb.right - wide, thumb.top, thumb.right, thumb.bottom),
                3.0,
                t.dim,
                if hot { 1.0 } else { 0.4 },
            );
            self.spots.push((rect(list.right - 12.0 * d, list.top, area.right, list.bottom), Hit::Scroll));
        }
        Ok(())
    }

    fn paint_row(
        &mut self,
        c: &Canvas,
        session: &Session,
        at: usize,
        line: Rect,
        columns: &[(Column, f32, f32, &str)],
    ) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        let id = self.list.rows[at];
        let Some(hit) = session.hits.get(id as usize) else { return Ok(()) };
        let extra = session.extra(hit);
        let open = self.focus == Some(id);
        if open || matches!(self.hot, Some(Hit::Row(r) | Hit::Tick(r)) if r == at) {
            c.round_box(line, 8.0, t.raised, if open { 1.0 } else { 0.5 });
        }
        self.tick_box(c, line.left + 10.0 * d, (line.top + line.bottom) / 2.0, self.ticks.has(id))?;
        for (column, from, to, _) in columns {
            let cell = rect(*from, line.top, *to, line.bottom);
            match column {
                Column::Name => {
                    let symbol = rect(cell.left, cell.top, cell.left + 18.0 * d, cell.bottom);
                    c.symbol(symbol_of(hit.kind().category), symbol, 13.0, t.dim)?;
                    let name = rect(cell.left + 26.0 * d, cell.top, cell.right, cell.bottom);
                    c.line_in(&session.display_name(hit), name, 13.0, false, Align::Left, t.text)?;
                }
                Column::Folder => {
                    let folder = extra.and_then(|e| e.path.as_deref()).unwrap_or_default().replace('/', "\\");
                    c.line_in(&folder, cell, 12.5, false, Align::Left, t.dim)?;
                }
                Column::Condition => {
                    let condition = Condition::of(hit);
                    let ink = match condition {
                        Condition::Good => t.good,
                        Condition::Fair => t.dim,
                        Condition::Poor | Condition::Damaged => t.bad,
                    };
                    c.line_in(condition.name(), cell, 12.5, false, Align::Left, ink)?;
                }
                Column::Size => c.line_in(&text::size(hit.len), cell, 12.5, false, Align::Right, t.dim)?,
            }
        }
        self.spots.push((line, Hit::Row(at)));
        self.spots.push((rect(line.left, line.top, line.left + 34.0 * d, line.bottom), Hit::Tick(at)));
        Ok(())
    }

    /// The file that is chosen.
    fn paint_look(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        c.card(area, CARD);
        let (Some(id), Some(session)) = (self.focus, self.session.clone()) else {
            let middle = rect(area.left, area.top, area.right, area.bottom);
            return c.line_in("Select a file to see it here.", middle, 13.0, false, Align::Centre, t.dim);
        };
        let session = session.read().unwrap();
        let Some(hit) = session.hits.get(id as usize) else { return Ok(()) };
        let extra = session.extra(hit);
        let room = inset(area, 16.0 * d);
        let width = room.right - room.left;
        let frame = rect(room.left, room.top, room.right, room.top + width.min((room.bottom - room.top) * 0.45));
        match &mut self.look {
            Some((of, Look::Picture(w, h, pixels), made)) if *of == id => {
                if made.is_none() {
                    *made = c.image(*w, *h, pixels).ok();
                }
                if let Some(image) = made {
                    // small ones are not blown up
                    let scale = (width / *w as f32).min((frame.bottom - frame.top) / *h as f32).min(d);
                    let (w, h) = ((*w as f32 * scale).round(), (*h as f32 * scale).round());
                    let x = (frame.left + (width - w) / 2.0).round();
                    let y = (frame.top + (frame.bottom - frame.top - h) / 2.0).round();
                    c.draw_image(image, rect(x, y, x + w, y + h), 1.0);
                }
            }
            Some((of, Look::Text(words), _)) if *of == id => {
                c.round_box(frame, 8.0, t.background, 1.0);
                let inner = inset(frame, 10.0 * d);
                c.clipped(inner, || {
                    c.text(words, inner.left, inner.top, inner.right - inner.left, 11.0, false, t.dim)
                })?;
            }
            look => {
                c.round_box(frame, 8.0, t.background, 1.0);
                let middle = (frame.top + frame.bottom) / 2.0;
                let symbol = rect(frame.left, middle - 42.0 * d, frame.right, middle - 2.0 * d);
                c.symbol(symbol_of(hit.kind().category), symbol, 30.0, t.dim)?;
                if let Some((of, Look::Words(words), _)) = look
                    && *of == id
                {
                    let height = c.measure_height(words, 12.0, width - 32.0 * d)?;
                    if height < 24.0 * d {
                        let line =
                            rect(frame.left + 8.0 * d, middle + 6.0 * d, frame.right - 8.0 * d, middle + 28.0 * d);
                        c.line_in(words, line, 12.0, false, Align::Centre, t.dim)?;
                    } else {
                        c.text(words, frame.left + 16.0 * d, middle + 8.0 * d, width - 32.0 * d, 12.0, false, t.dim)?;
                    }
                }
            }
        }
        let mut y = frame.bottom + 14.0 * d;
        y += c.text(&session.display_name(hit), room.left, y, width, 15.0, true, t.text)? + 10.0 * d;
        let mut facts = vec![("Kind", hit.kind().description.to_string()), ("Size", text::size(hit.len))];
        if let Some(meta) = extra.and_then(|e| e.meta.as_ref()) {
            if meta.width > 0 {
                facts.push(("Picture", format!("{} × {}", meta.width, meta.height)));
            }
            if meta.duration_ms > 0 {
                facts.push(("Length", text::spell(std::time::Duration::from_millis(meta.duration_ms as u64))));
            }
        }
        if let Some(folder) = extra.and_then(|e| e.path.as_deref()).filter(|p| !p.is_empty()) {
            facts.push(("Folder", folder.replace('/', "\\")));
        }
        if let Some(changed) = extra.and_then(|e| e.modified) {
            const FROM_1601: i64 = 11_644_473_600;
            facts.push(("Changed", text::date(((changed + FROM_1601).max(0) as u64) * 10_000_000)));
        }
        let condition = match Condition::of(hit) {
            Condition::Good => "Good: it looks complete",
            Condition::Fair => "Fair: likely complete",
            Condition::Poor => "Poor: parts may be overwritten",
            Condition::Damaged => "Damaged: a part of it is missing",
        };
        facts.push(("Condition", condition.into()));
        for (name, value) in facts {
            let x = room.left + 74.0 * d;
            let height = c.measure_height(&value, 12.5, room.right - x)?;
            if y + height > room.bottom {
                break;
            }
            c.text(name, room.left, y, 74.0 * d, 12.5, false, t.dim)?;
            c.text(&value, x, y, room.right - x, 12.5, false, t.text)?;
            y += height + 6.0 * d;
        }
        Ok(())
    }

    /// What is ticked, and the button to bring it back. Or how far that is.
    fn paint_foot(&mut self, c: &Canvas, area: Rect) -> Result<()> {
        let (d, t) = (c.dpi, c.theme);
        if self.paint_job(c, rect(area.left, area.top + 6.0 * d, area.right, area.bottom - 6.0 * d))? {
            return Ok(());
        }
        let mut p = Page {
            canvas: c,
            hot: self.hot.clone(),
            spots: Vec::new(),
            left: area.left,
            right: area.right,
            y: area.top,
        };
        let middle = (area.top + area.bottom) / 2.0;
        let words = rect(area.left + 12.0 * d, area.top, area.right, area.bottom);
        let mut edge = area.right;
        if self.ticks.count > 0 {
            let name = format!("Bring back {}…", text::plural(self.ticks.count as u64, "file"));
            let left = area.right - p.button_width(&name)?;
            p.button(&name, left, middle - 17.0 * d, true, Hit::Recover)?;
            edge = left - 16.0 * d;
            let size = text::size(self.ticks.bytes);
            c.line_in(&size, rect(words.left, words.top, edge, words.bottom), 13.0, false, Align::Right, t.dim)?;
            edge -= c.measure(&size, 13.0, false)? + 16.0 * d;
        }
        let shown = text::plural(self.list.rows.len() as u64, "file");
        let line = match &self.summary {
            _ if self.ticks.count == 0 && !self.list.rows.is_empty() => {
                format!("{shown}. Tick the ones you want back.")
            }
            Some(s) if s.cancelled => format!("{shown}. The search was stopped after {}.", text::spell(s.elapsed)),
            Some(s) => {
                format!("{shown}. Searched {} in {}.", text::size(s.bytes_scanned.max(1)), text::spell(s.elapsed))
            }
            None => shown,
        };
        c.line_in(&line, rect(words.left, words.top, edge, words.bottom), 13.0, false, Align::Left, t.dim)?;
        self.spots.extend(p.spots);
        Ok(())
    }

    /// Files on their way back, or a disk that is copied. False if there is nothing of the kind.
    fn paint_job(&mut self, c: &Canvas, area: Rect) -> Result<bool> {
        let (d, t) = (c.dpi, c.theme);
        let Some(job) = &self.job else { return Ok(false) };
        c.card(area, CARD);
        let stopping = job.handle.is_cancelled();
        let edge = area.right - 52.0 * d;
        let line = rect(area.left + 14.0 * d, area.top + 5.0 * d, edge, area.top + 25.0 * d);
        let words = match (stopping, job.all) {
            (true, _) => "Stopping…".into(),
            (_, 0) => "Getting ready…".into(),
            _ => format!("{} of {}  ·  {}/s", text::size(job.done), text::size(job.all), text::size(job.speed as u64)),
        };
        c.line_in(&words, line, 12.0, false, Align::Right, t.dim)?;
        let end = line.right - c.measure(&words, 12.0, false)? - 14.0 * d;
        c.line_in(&job.title, rect(line.left, line.top, end, line.bottom), 13.0, true, Align::Left, t.text)?;
        let from = line.left + c.measure(&job.title, 13.0, true)? + 12.0 * d;
        if from < end - 60.0 * d {
            c.line_in(&job.now, rect(from, line.top, end, line.bottom), 12.0, false, Align::Left, t.dim)?;
        }
        let share = job.done as f32 / job.all.max(1) as f32;
        self.bar(c, rect(line.left, area.bottom - 14.0 * d, edge, area.bottom - 8.0 * d), share, stopping);
        let middle = (area.top + area.bottom) / 2.0;
        self.tool(
            c,
            "\u{E71A}",
            rect(area.right - 42.0 * d, middle - 16.0 * d, area.right - 10.0 * d, middle + 16.0 * d),
            Hit::StopJob,
        )?;
        Ok(true)
    }

    /// The question in the middle.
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
        let area = rect(x, y, x + width, y + height);
        c.panel(area, PANEL);
        c.text(&card.title, x + 24.0 * d, y + 22.0 * d, text_width, 18.0, true, t.text)?;
        c.text(&card.words, x + 24.0 * d, y + 32.0 * d + title, text_width, 14.0, false, t.dim)?;
        let mut p = Page { canvas: c, hot: self.hot.clone(), spots: Vec::new(), left: x, right: area.right, y };
        // the main one is rightmost
        let mut right = area.right - 22.0 * d;
        for (name, main, hit) in &card.buttons {
            let left = right - p.button_width(name)?;
            p.button(name, left, area.bottom - 56.0 * d, *main, hit.clone())?;
            right = left - 10.0 * d;
        }
        self.spots.extend(p.spots);
        Ok(())
    }

    fn paint_settings(&mut self, c: &Canvas, section: Section) -> Result<()> {
        let tabs = [(Section::General, "\u{E713}", "General"), (Section::About, "\u{EB52}", "About")];
        let tabs = tabs.map(|(s, symbol, name)| TabItem { symbol, name, open: s == section, action: Hit::Section(s) });
        let top = TITLE * c.dpi;
        let mut p = Page::new(c, "Settings", &tabs, self.hot.clone(), top, Some(Hit::CloseSettings), Hit::Author)?;
        p.scrolled(section as u32, |p| {
        match section {
            Section::General => {
                p.title("General")?;
                p.theme(Hit::Theme)?;
                let (words, choices) = (
                    match self.layout {
                        Layout::ByType => "A folder for each kind of file.",
                        Layout::OriginalPaths => "The folders they were in, where that is still known.",
                        Layout::Flat => "All in one folder.",
                    },
                    [
                        ("By kind", self.layout == Layout::ByType, Hit::Layout(Layout::ByType)),
                        ("As before", self.layout == Layout::OriginalPaths, Hit::Layout(Layout::OriginalPaths)),
                        ("Together", self.layout == Layout::Flat, Hit::Layout(Layout::Flat)),
                    ],
                );
                p.choice("How files are brought back", words, &choices)?;
                let (count, bytes) = self.notes;
                let buttons = [("Delete", false, Hit::DeleteNotes)];
                p.card_buttons(
                    "Earlier searches",
                    &match count {
                        0 => "None. The last five are kept, so that a stopped one can go on.".to_string(),
                        _ => format!(
                            "{} kept, {}, so that a stopped one can go on.",
                            text::count(count as u64),
                            text::size(bytes)
                        ),
                    },
                    if count > 0 { &buttons } else { &[] },
                )?;
                p.card(
                    "Your disk is safe",
                    "The disk that is searched is only read. Files are brought back to another disk, never to the same one, \
                     and not even a search is saved there.",
                    0.0,
                )?;
            }
            Section::About => p.about(
                "Fast File Recovery",
                "Deleted is not gone",
                "aho-corasick, rayon, blake3, image and windows-rs.",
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
