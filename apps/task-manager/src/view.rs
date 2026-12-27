//! Drawing the task manager, and where everything is.

use std::collections::VecDeque;

use fast_common::canvas::{Align, Canvas, Rect, inset, rect};
use fast_common::glow::Look;
use fast_common::page::{Page, TabItem};
use fast_common::text;
use fast_common::theme::Theme;
use fast_common::window::TITLE;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::core::Result;

use crate::disk::Disk;
use crate::table::{COLUMNS, Column, Pick, Row, duration, percent, rate, status_of};
use crate::{Device, Hit, KEPT, ROW, TABS, Tab, Tasks};

/// The side bar of every page (`Page::new`).
const SIDE: f32 = 196.0;
/// The headings of the list, with what all processes take together.
const HEAD: f32 = 46.0;

fn degrees(t: f32) -> String {
    format!("{t:.0} °C")
}

/// "2.5 Gbit/s": network cards count in thousands.
fn bits(speed: u64) -> String {
    match speed as f64 {
        s if s >= 1e9 => format!("{} Gbit/s", (s / 1e8).round() / 10.0),
        s => format!("{:.0} Mbit/s", s / 1e6),
    }
}

/// The top of a graph: the next round number above everything in it.
fn round_top(values: impl Iterator<Item = f32>, least: f32) -> f32 {
    let most = values.fold(least, f32::max);
    let mut top = least;
    while top < most {
        top *= 2.0;
    }
    top
}

/// The colour of a temperature: fine, warm, too warm.
fn warmth(t: &Theme, degrees: f32, hot: f32) -> u32 {
    if degrees >= hot { t.bad } else { t.text }
}

/// One of the numbers under a graph.
struct Fact {
    name: &'static str,
    value: String,
    ink: Option<u32>,
}

fn fact(name: &'static str, value: impl Into<String>) -> Fact {
    Fact { name, value: value.into(), ink: None }
}

/// A line of a graph: its values, in which colour.
struct Curve<'a> {
    values: Option<&'a VecDeque<f32>>,
    rgb: u32,
}

/// Draws the values at the right edge; they move left as new ones come.
fn curves(c: &Canvas, area: Rect, lines: &[Curve], top: f32, small: bool) -> Result<()> {
    let (d, t) = (c.dpi, c.theme);
    let radius = if small { 4.0 } else { 8.0 };
    c.round_box(area, radius, if small { t.raised } else { t.surface }, if small { 0.5 } else { 1.0 });
    let inner = inset(area, 1.0 * d);
    if !small {
        for part in 1..4 {
            let y = (area.top + (area.bottom - area.top) * part as f32 / 4.0).round();
            c.fill(rect(inner.left, y, inner.right, y + 1.0), t.line, 1.0);
        }
    }
    let step = (inner.right - inner.left) / (KEPT - 1) as f32;
    c.clipped(inner, || {
        for line in lines {
            let Some(values) = line.values else { continue };
            let values: Vec<f32> = values.iter().map(|v| v / top).collect();
            let left = inner.right - step * (values.len().max(1) - 1) as f32;
            let area = rect(left, inner.top + 1.0 * d, inner.right, inner.bottom);
            c.graph(area, &values, line.rgb, if small { 1.0 } else { 1.5 })?;
        }
        Ok(())
    })
}

impl Tasks {
    pub fn paint(&mut self, c: &Canvas) -> Result<()> {
        let tabs =
            TABS.map(|(tab, symbol, name)| TabItem { symbol, name, open: self.tab == tab, action: Hit::Tab(tab) });
        let mut p = Page::new(c, "Task Manager", &tabs, self.hot.clone(), TITLE * c.dpi, Hit::Author)?;
        match self.tab {
            Tab::Settings => self.paint_settings(&mut p)?,
            Tab::About => p.about(
                "Fast Task Manager",
                "Sees everything, takes next to nothing",
                "windows-rs. Processor temperatures come from MSI Afterburner, HWiNFO or Core Temp, while one of them runs.",
                self.icon.as_ref(),
                [Hit::Author, Hit::Project, Hit::Launcher],
            )?,
            _ => {
                // these use all of the room
                (p.left, p.right) = ((SIDE + 20.0) * c.dpi, c.width - 20.0 * c.dpi);
                p.y = TITLE * c.dpi + 4.0 * c.dpi;
                match self.tab {
                    Tab::Processes => self.paint_processes(&mut p)?,
                    Tab::Performance => self.paint_performance(&mut p)?,
                    Tab::Startup => self.paint_startup(&mut p)?,
                    _ => self.paint_services(&mut p)?,
                }
            }
        }
        self.spots = p.spots;
        Ok(())
    }

    /// The field to search in, at the left edge; returns where the rest begins.
    fn paint_search(&self, p: &mut Page<Hit>, hint: &str) -> Result<f32> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let width = ((p.right - p.left) * 0.4).min(320.0 * d);
        let area = rect(p.left, p.y, p.left + width, p.y + 34.0 * d);
        c.round_box(area, 10.0, t.surface, 1.0);
        c.outline(area, 10.0, if self.filter.is_empty() { t.line } else { t.accent });
        c.symbol("\u{E721}", rect(area.left + 6.0 * d, area.top, area.left + 32.0 * d, area.bottom), 13.0, t.dim)?;
        let inner = rect(area.left + 36.0 * d, area.top, area.right - 10.0 * d, area.bottom);
        self.filter.draw(c, inner, 13.0, true, hint)?;
        p.spots.push((area, Hit::Search));
        Ok(area.right + 10.0 * d)
    }

    // ---- processes ----

    fn paint_processes(&mut self, p: &mut Page<Hit>) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let left = self.paint_search(p, "Name, window, service or PID")?;
        let top = p.y;
        let next = p.button("Run…", left, top, false, Hit::Run)?;
        let words = if self.grouped { "Show all one by one" } else { "Group by app" };
        if next + p.button_width(words)? + p.button_width("End task")? < p.right {
            p.button(words, next, top, false, Hit::Grouped)?;
        }
        let width = p.button_width("End task")?;
        let can = self.picked.is_some_and(|k| !matches!(k, Pick::Head(_)));
        p.button_of(width, "End task", p.right - width, top, can, Hit::End)?;

        // as many columns as there is room for next to the name
        let mut columns: Vec<(Column, &str, f32)> =
            COLUMNS.iter().filter(|k| self.columns.contains(&k.0)).copied().collect();
        let room = p.right - p.left - 12.0 * d;
        while columns.iter().map(|k| k.2 * d).sum::<f32>() > room - 200.0 * d {
            // what is told least about the rest goes first
            let gone = columns.iter().position(|k| matches!(k.0, Column::Status | Column::Pid | Column::User));
            columns.remove(gone.unwrap_or(columns.len() - 1));
        }
        let mut x = p.right - 8.0 * d;
        let mut places = Vec::new();
        for (column, name, width) in columns.into_iter().rev() {
            places.push((column, name, x - width * d, x));
            x -= width * d;
        }
        places.reverse();
        let names = x;

        let head = rect(p.left, top + 42.0 * d, p.right, top + (42.0 + HEAD) * d);
        let whole = |column| match column {
            Column::Cpu => percent(self.now.cpu.load),
            Column::Memory => {
                let m = &self.now.memory;
                percent(100.0 * (m.total - m.available) as f32 / m.total.max(1) as f32)
            }
            Column::Disk => rate(self.now.disks.iter().map(|k| k.read + k.written).sum()),
            Column::Network => rate(self.now.networks.iter().map(|n| n.received + n.sent).sum()),
            Column::Gpu => percent(self.now.gpus.iter().map(|g| g.load).fold(0.0, f32::max)),
            Column::GpuMemory => text::size(self.now.gpus.iter().map(|g| g.memory).sum()),
            _ => String::new(),
        };
        let heading = |p: &mut Page<Hit>, column: Column, name: &str, area: Rect, align: Align| -> Result<()> {
            let sorted = self.sort.0 == column;
            let hot = p.is_hot(&Hit::Sort(column));
            let ink = if sorted || hot { t.text } else { t.dim };
            let above = rect(area.left, area.top + 2.0 * d, area.right, area.top + 24.0 * d);
            let below = rect(area.left, area.top + 24.0 * d, area.right, area.bottom - 4.0 * d);
            c.line_in(&whole(column), above, 14.0, true, align, t.text)?;
            c.line_in(name, below, 12.0, sorted, align, ink)?;
            if sorted {
                let middle = if align == Align::Left { area.left + 60.0 * d } else { area.right - 10.0 * d };
                let arrow = rect(middle - 10.0 * d, area.top - 6.0 * d, middle + 10.0 * d, area.top + 4.0 * d);
                c.symbol(if self.sort.1 { "\u{E70D}" } else { "\u{E70E}" }, arrow, 7.0, t.dim)?;
            }
            p.spots.push((area, Hit::Sort(column)));
            Ok(())
        };
        heading(p, Column::Name, "Name", rect(p.left + 12.0 * d, head.top, names, head.bottom), Align::Left)?;
        for (column, name, from, to) in &places {
            heading(p, *column, name, rect(*from + 4.0 * d, head.top, *to - 8.0 * d, head.bottom), Align::Right)?;
        }
        c.fill(rect(p.left, head.bottom - 1.0, p.right, head.bottom), t.line, 1.0);

        let area = rect(p.left, head.bottom, p.right, c.height - 10.0 * d);
        if self.now.processes.is_empty() {
            return Ok(()); // for a blink at the start
        }
        if self.rows.is_empty() {
            return c.message(area, "Nothing found", "No process, window or service has this in its name.");
        }
        let rows = std::mem::take(&mut self.rows);
        let done = self.list(p, area, rows.len(), |app, p, at, line| app.paint_row(p, &rows[at], line, names, &places));
        self.rows = rows;
        done
    }

    /// The visible rows of a list, and its scroll bar.
    fn list(
        &mut self,
        p: &mut Page<Hit>,
        area: Rect,
        count: usize,
        mut row: impl FnMut(&Self, &mut Page<Hit>, usize, Rect) -> Result<()>,
    ) -> Result<()> {
        let (c, d) = (p.canvas, p.canvas.dpi);
        let height = ROW * d;
        (self.scroll.fit, self.scroll.count) = ((area.bottom - area.top) / height, count);
        self.scroll.by(0.0);
        let first = self.scroll.at as usize;
        let origin = (area.left, (area.top - self.scroll.at * height).round());
        c.clipped(area, || {
            c.glow("rows", origin, Look { rgb: c.theme.raised, alpha: 0.6, line: false, bouncy: false });
            for at in first..count.min(first + self.scroll.fit.ceil() as usize + 1) {
                let y = origin.1 + (at as f32 * height).round();
                row(self, p, at, rect(area.left, y, area.right, y + height))?;
            }
            Ok::<_, windows::core::Error>(())
        })?;
        if count as f32 > self.scroll.fit {
            let long = area.bottom - area.top;
            let size = (long * self.scroll.fit / count as f32).max(24.0 * d);
            let at = self.scroll.at / (count as f32 - self.scroll.fit);
            let y = area.top + (long - size) * at;
            let x = area.right + 4.0 * d;
            c.round_box(rect(x, y, x + 5.0 * d, y + size), 2.5, c.theme.dim, 0.5);
        }
        Ok(())
    }

    /// Lights a row that the mouse is on or that is chosen, and notes where it is. Rows can stick out at both ends.
    fn row_box(&self, p: &mut Page<Hit>, line: Rect, chosen: bool, hot: bool, hit: Hit) {
        let c = p.canvas;
        let inner = rect(line.left, line.top + 1.0, line.right, line.bottom - 1.0);
        if chosen {
            c.round_box(inner, 6.0, c.theme.accent, 0.28);
        } else if hot {
            let height = ROW * c.dpi;
            let area_top = (TITLE + 4.0 + 42.0 + HEAD) * c.dpi;
            let origin = (line.left, (area_top - self.scroll.at * height).round());
            let origin = if self.tab == Tab::Processes { origin } else { (line.left, self.list_top(c)) };
            c.light("rows", origin, inner, 6.0);
        }
        p.spots.push((line, hit));
    }

    /// Where the first row of a plain list would be.
    fn list_top(&self, c: &Canvas) -> f32 {
        ((TITLE + 4.0 + 42.0) * c.dpi - self.scroll.at * ROW * c.dpi).round()
    }

    fn paint_row(
        &self,
        p: &mut Page<Hit>,
        row: &Row,
        line: Rect,
        names: f32,
        places: &[(Column, &str, f32, f32)],
    ) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let hit = Hit::Row(row.pick);
        let hot = p.is_hot(&hit) || p.is_hot(&Hit::Arrow(row.pick));
        let chosen = self.picked == Some(row.pick);
        if let Pick::Head(kind) = row.pick {
            self.row_box(p, line, chosen, hot, hit);
            let closed = self.closed.contains(&kind) && self.filter.is_empty();
            let arrow = rect(line.left + 4.0 * d, line.top, line.left + 24.0 * d, line.bottom);
            c.symbol(if closed { "\u{E76C}" } else { "\u{E70D}" }, arrow, 9.0, t.dim)?;
            let words = format!("{} ({})", kind.name(), row.at);
            let area = rect(line.left + 28.0 * d, line.top, names, line.bottom);
            return c.line_in(&words, area, 13.0, true, Align::Left, t.accent);
        }
        for (column, _, from, to) in places {
            let heat = row.sum.heat(*column, self.now.memory.total);
            if heat > 0.0 {
                let cell = rect(*from + 2.0 * d, line.top + 1.0, *to - 1.0 * d, line.bottom - 1.0);
                c.round_box(cell, 4.0, t.accent, 0.06 + heat * 0.34);
            }
        }
        self.row_box(p, line, chosen, hot, hit);
        let process = &self.now.processes[row.at];
        let inside = self.grouped && row.count == 1 && matches!(row.pick, Pick::One(_)) && self.is_inside(row);
        let mut x = line.left + 6.0 * d;
        if row.count > 1 {
            let arrow = rect(x, line.top, x + 18.0 * d, line.bottom);
            let open = self.open.contains(&row.pick);
            c.symbol(if open { "\u{E70D}" } else { "\u{E76C}" }, arrow, 9.0, t.dim)?;
            p.spots.push((arrow, Hit::Arrow(row.pick)));
        }
        if self.grouped {
            x += if inside { 44.0 } else { 20.0 } * d;
        }
        let side = (18.0 * d).round();
        let y = ((line.top + line.bottom - side) / 2.0).round();
        let place = rect(x.round(), y, x.round() + side, y + side);
        let image = process.facts.as_ref().filter(|f| !f.path.is_empty());
        match image.and_then(|f| self.pictures.get(&f.path, side as u32)) {
            Some(image) => c.draw_image(&image, place, 1.0),
            None => c.symbol("\u{E756}", place, 13.0, t.dim)?,
        }
        x = place.right + 8.0 * d;
        let mut name = process.title().to_string();
        if row.count > 1 {
            name += &format!(" ({})", row.count);
        }
        // what tells processes of the same name apart
        let more = match &process.window {
            _ if !process.services.is_empty() => &*process.services,
            Some(window) if **window != name => window,
            _ => "",
        };
        let width = c.measure(&name, 13.0, false)?;
        let end = names - 6.0 * d;
        c.line_in(&name, rect(x, line.top, end, line.bottom), 13.0, false, Align::Left, t.text)?;
        if !more.is_empty() && x + width + 40.0 * d < end {
            let area = rect(x + width + 10.0 * d, line.top, end, line.bottom);
            c.line_in(more, area, 12.0, false, Align::Left, t.dim)?;
        }
        for (column, _, from, to) in places {
            let area = rect(*from, line.top, *to - 8.0 * d, line.bottom);
            let (words, ink) = match column {
                Column::Pid => (process.id.0.to_string(), t.dim),
                Column::User => (process.facts.as_ref().map(|f| f.user.clone()).unwrap_or_default(), t.dim),
                Column::Status => {
                    let words = status_of(&self.now.processes, row, &self.now.groups);
                    (words.to_string(), if words == "Not responding" { t.bad } else { t.dim })
                }
                _ => {
                    let words = row.sum.text(*column);
                    let nothing = matches!(words.as_str(), "0" | "0 %" | "–");
                    (words, if nothing { t.dim } else { t.text })
                }
            };
            c.line_in(&words, area, 12.0, false, Align::Right, ink)?;
        }
        Ok(())
    }

    /// Is this a process below its open group?
    fn is_inside(&self, row: &Row) -> bool {
        self.now.groups.iter().any(|g| g.members.len() > 1 && g.members.contains(&row.at))
    }

    // ---- performance ----

    fn paint_performance(&self, p: &mut Page<Hit>) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let now = &self.now;
        let history = |key: &str| self.history.get(key);
        let mut devices = vec![(
            Device::Cpu,
            "Processor".to_string(),
            [Some(percent(now.cpu.load)), now.sensors.cpu.map(degrees)],
            vec![Curve { values: history("cpu"), rgb: t.accent }],
            1.0,
        )];
        let used = now.memory.total - now.memory.available;
        let words = format!("{} of {}", text::size(used), text::size(now.memory.total));
        let line = vec![Curve { values: history("memory"), rgb: t.accent }];
        devices.push((Device::Memory, "Memory".into(), [Some(words), None], line, 1.0));
        for (i, g) in now.gpus.iter().enumerate() {
            let name = if now.gpus.len() > 1 { format!("Graphics {}", i + 1) } else { "Graphics".into() };
            let line = vec![Curve { values: history(&format!("gpu {i}")), rgb: t.accent }];
            devices.push((Device::Gpu(i), name, [Some(percent(g.load)), g.temperature.map(degrees)], line, 1.0));
        }
        for k in &now.disks {
            let name = if k.letters.is_empty() { format!("Disk {}", k.number) } else { format!("Disk {}", k.letters) };
            let line = vec![Curve { values: history(&format!("disk {}", k.number)), rgb: t.accent }];
            let words = [Some(percent(k.active)), k.health.temperature.map(degrees)];
            devices.push((Device::Disk(k.number), name, words, line, 1.0));
        }
        for n in &now.networks {
            let (inn, out) = (history(&format!("net {} in", n.id)), history(&format!("net {} out", n.id)));
            let top = round_top(inn.iter().chain(&out).flat_map(|v| v.iter().copied()), 16_384.0);
            let line = vec![Curve { values: inn, rgb: t.accent }, Curve { values: out, rgb: t.good }];
            let words = [Some(format!("↓ {}  ↑ {}", rate(n.received), rate(n.sent))), None];
            devices.push((Device::Network(n.id), n.name.clone(), words, line, top));
        }
        let wide = 208.0 * d;
        let room = c.height - p.y - 10.0 * d;
        let height = (room / devices.len() as f32 - 6.0 * d).min(62.0 * d);
        let mut y = p.y;
        c.glow("devices", (0.0, 0.0), Look { rgb: t.raised, alpha: 0.5, line: false, bouncy: false });
        for (device, name, words, lines, top) in devices {
            let area = rect(p.left, y, p.left + wide, y + height);
            let (hit, open) = (Hit::Device(device), self.device == device);
            if open {
                c.round_box(area, 10.0, t.surface, 1.0);
                c.round_box(
                    rect(area.left, area.top + 14.0 * d, area.left + 3.0 * d, area.bottom - 14.0 * d),
                    1.5,
                    t.accent,
                    1.0,
                );
            } else if p.is_hot(&hit) {
                c.light("devices", (0.0, 0.0), area, 10.0);
            }
            let graph = rect(area.left + 12.0 * d, area.top + 9.0 * d, area.left + 66.0 * d, area.bottom - 9.0 * d);
            curves(c, graph, &lines, top, true)?;
            let middle = (area.top + area.bottom) / 2.0;
            let left = graph.right + 10.0 * d;
            let above = rect(left, middle - 19.0 * d, area.right - 6.0 * d, middle);
            c.line_in(&name, above, 13.0, true, Align::Left, t.text)?;
            let words = words.into_iter().flatten().collect::<Vec<_>>().join("  ");
            let below = rect(left, middle, area.right - 4.0 * d, middle + 18.0 * d);
            c.line_in(&words, below, 12.0, false, Align::Left, t.dim)?;
            p.spots.push((area, hit));
            y += height + 6.0 * d;
        }
        let area = rect(p.left + wide + 20.0 * d, p.y, p.right, c.height - 12.0 * d);
        match self.device {
            Device::Cpu => self.paint_cpu(p, area),
            Device::Memory => self.paint_memory(p, area),
            Device::Disk(number) => match now.disks.iter().find(|k| k.number == number) {
                Some(disk) => self.paint_disk(p, area, disk),
                None => Ok(()),
            },
            Device::Network(id) => self.paint_network(p, area, id),
            Device::Gpu(at) => self.paint_gpu(p, area, at),
        }
    }

    /// The name of a device at the top of its page. Returns what is left below.
    fn paint_name(&self, p: &Page<Hit>, area: Rect, what: &str, name: &str) -> Result<Rect> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let line = rect(area.left, area.top, area.right, area.top + 34.0 * d);
        let width = c.measure(what, 22.0, true)?;
        c.line_in(what, line, 22.0, true, Align::Left, t.text)?;
        c.line_in(
            name,
            rect(line.left + width + 20.0 * d, line.top, line.right, line.bottom),
            13.0,
            false,
            Align::Right,
            t.dim,
        )?;
        Ok(rect(area.left, line.bottom + 8.0 * d, area.right, area.bottom))
    }

    /// The numbers in columns, from the bottom up. Returns where they begin.
    fn paint_facts(&self, p: &Page<Hit>, area: Rect, facts: &[Fact]) -> Result<f32> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let columns = (((area.right - area.left) / (138.0 * d)) as usize).clamp(2, 6);
        let lines = facts.len().div_ceil(columns);
        let high = 46.0 * d;
        let top = area.bottom - lines as f32 * high;
        let wide = (area.right - area.left) / columns as f32;
        for (i, f) in facts.iter().enumerate() {
            let (x, y) = (area.left + wide * (i % columns) as f32, top + high * (i / columns) as f32);
            let right = x + wide - 8.0 * d;
            c.line_in(f.name, rect(x, y, right, y + 17.0 * d), 12.0, false, Align::Left, t.dim)?;
            let value = rect(x, y + 16.0 * d, right, y + 39.0 * d);
            c.line_in(&f.value, value, 15.0, true, Align::Left, f.ink.unwrap_or(t.text))?;
        }
        Ok(top - 12.0 * d)
    }

    /// A graph with what it shows above it.
    fn paint_graph(&self, p: &Page<Hit>, area: Rect, words: (&str, &str), lines: &[Curve], top: f32) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let line = rect(area.left, area.top, area.right, area.top + 20.0 * d);
        c.line_in(words.0, line, 12.0, false, Align::Left, t.dim)?;
        c.line_in(words.1, line, 12.0, false, Align::Right, t.dim)?;
        if area.bottom - line.bottom > 12.0 * d {
            curves(c, rect(area.left, line.bottom, area.right, area.bottom), lines, top, false)?;
        }
        Ok(())
    }

    /// How long the graphs reach back.
    fn span(&self) -> String {
        let seconds = (KEPT - 1) as u32 * self.pause / 1000;
        if seconds >= 120 {
            format!("the last {} minutes", seconds / 60)
        } else {
            format!("the last {seconds} seconds")
        }
    }

    /// Two graphs above each other: what it does, and how warm it gets, if that is known.
    fn paint_with_warmth(&self, p: &Page<Hit>, area: Rect, what: &str, key: &str, lines: &[Curve]) -> Result<()> {
        let d = p.canvas.dpi;
        let span = self.span();
        let Some(warm) = self.history.get(&format!("{key} warm")).filter(|_| area.bottom - area.top > 200.0 * d) else {
            return self.paint_graph(p, area, (what, &span), lines, 1.0);
        };
        let split = area.top + (area.bottom - area.top) * 0.68;
        self.paint_graph(p, rect(area.left, area.top, area.right, split - 6.0 * d), (what, &span), lines, 1.0)?;
        let most = warm.iter().copied().fold(0.0, f32::max);
        let words = format!("up to {}", degrees(most));
        let line = [Curve { values: Some(warm), rgb: p.canvas.theme.heart }];
        let below = rect(area.left, split + 2.0 * d, area.right, area.bottom);
        self.paint_graph(p, below, ("Temperature", &words), &line, 100.0)
    }

    fn paint_cpu(&self, p: &mut Page<Hit>, area: Rect) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let (cpu, memory, sensors) = (&self.now.cpu, &self.now.memory, &self.now.sensors);
        let area = self.paint_name(p, area, "Processor", &cpu.name)?;
        let warm = match sensors.cpu {
            Some(w) => Fact { ink: Some(warmth(&t, w, 90.0)), ..fact("Temperature", degrees(w)) },
            None => Fact { ink: Some(t.dim), ..fact("Temperature", "Not told") },
        };
        let mut facts =
            vec![fact("In use", percent(cpu.load)), fact("Speed", format!("{:.2} GHz", cpu.speed / 1000.0)), warm];
        facts.extend(sensors.cpu_power.map(|w| fact("Power", format!("{w:.0} W"))));
        let up = unsafe { GetTickCount64() } / 1000;
        facts.extend([
            fact("By Windows itself", percent(cpu.kernel)),
            fact("Processes", text::count(memory.processes as u64)),
            fact("Threads", text::count(memory.threads as u64)),
            fact("Handles", text::count(memory.handles as u64)),
            fact("On for", duration(up)),
            fact("Base speed", format!("{:.2} GHz", cpu.base / 1000.0)),
            fact("Cores", format!("{}, {} threads", cpu.physical, cpu.cores.len())),
        ]);
        let caches = cpu.caches.map(text::size);
        facts.push(fact("L2 cache", caches[1].clone()));
        facts.push(fact("L3 cache", caches[2].clone()));
        if sensors.cpu.is_none() {
            // why, and what helps
            let line = rect(area.left, area.bottom - 20.0 * d, area.right, area.bottom);
            let words = "Windows has no temperature for the processor. Start MSI Afterburner, HWiNFO (with shared memory) or Core Temp to see it here.";
            c.line_in(words, line, 12.0, false, Align::Left, t.dim)?;
        } else {
            let line = rect(area.left, area.bottom - 20.0 * d, area.right, area.bottom);
            c.line_in(&format!("Temperature and power from {}", sensors.from), line, 12.0, false, Align::Left, t.dim)?;
        }
        let words = if self.per_core { "One graph" } else { "Every thread" };
        let width = p.button_width(words)?;
        let room = rect(area.left, area.top, area.right, area.bottom - 28.0 * d);
        let bottom = self.paint_facts(p, room, &facts)?;
        p.button(words, area.right - width, area.top - 2.0 * d, false, Hit::PerCore)?;
        let graphs = rect(area.left, area.top + 38.0 * d, area.right, bottom);
        if !self.per_core {
            let kernel = Curve { values: self.history.get("kernel"), rgb: t.dim };
            let lines = [Curve { values: self.history.get("cpu"), rgb: t.accent }, kernel];
            return self.paint_with_warmth(p, graphs, "In use, and in grey what Windows itself takes", "cpu", &lines);
        }
        let count = cpu.cores.len().max(1);
        let columns = match count {
            0..=8 => count.div_ceil(2),
            9..=16 => 4,
            17..=36 => 6,
            _ => 10,
        };
        let lines = count.div_ceil(columns);
        let gap = 6.0 * d;
        let wide = (graphs.right - graphs.left + gap) / columns as f32;
        let high = (graphs.bottom - graphs.top + gap) / lines as f32;
        for (i, load) in cpu.cores.iter().enumerate() {
            let (x, y) = (graphs.left + wide * (i % columns) as f32, graphs.top + high * (i / columns) as f32);
            let area = rect(x, y, x + wide - gap, y + high - gap);
            let line = [Curve { values: self.history.get(&format!("core {i}")), rgb: t.accent }];
            curves(c, area, &line, 1.0, true)?;
            if high > 30.0 * d {
                let words = rect(area.left + 6.0 * d, area.top + 2.0 * d, area.right - 6.0 * d, area.top + 18.0 * d);
                c.line_in(&percent(*load), words, 11.0, false, Align::Right, t.dim)?;
            }
        }
        Ok(())
    }

    fn paint_memory(&self, p: &mut Page<Hit>, area: Rect) -> Result<()> {
        let (d, t, m) = (p.canvas.dpi, p.canvas.theme, &self.now.memory);
        let title = format!("{} {}", text::size(m.total), m.kind);
        let area = self.paint_name(p, area, "Memory", &title)?;
        let used = m.total - m.available;
        let mut facts = vec![
            fact("In use", text::size(used)),
            fact("Available", text::size(m.available)),
            fact("Reserved", format!("{} of {}", text::size(m.committed), text::size(m.limit))),
            fact("Cached files", text::size(m.cached)),
            fact("Windows, swappable", text::size(m.paged)),
            fact("Windows, fixed", text::size(m.nonpaged)),
        ];
        if m.slots.1 > 0 {
            facts.push(fact("Slots", format!("{} of {} used", m.slots.0, m.slots.1)));
        }
        let bottom = self.paint_facts(p, area, &facts)?;
        let bar = rect(area.left, bottom - 14.0 * d, area.right, bottom - 4.0 * d);
        let part = used as f32 / m.total.max(1) as f32;
        p.bar(bar, part, if part > 0.9 { t.bad } else { t.accent });
        let line = [Curve { values: self.history.get("memory"), rgb: t.accent }];
        let graph = rect(area.left, area.top, area.right, bar.top - 12.0 * d);
        self.paint_graph(p, graph, ("In use", &self.span()), &line, 1.0)
    }

    fn paint_disk(&self, p: &mut Page<Hit>, area: Rect, disk: &Disk) -> Result<()> {
        let (c, d, t, h) = (p.canvas, p.canvas.dpi, p.canvas.theme, &disk.health);
        let kind = if disk.ssd { "SSD" } else { "Hard disk" };
        let title =
            if disk.letters.is_empty() { format!("Disk {}", disk.number) } else { format!("Disk {}", disk.letters) };
        let area = self.paint_name(p, area, &title, &format!("{}  {} {kind}", disk.name, disk.bus))?;
        let mut facts = vec![
            fact("Busy", percent(disk.active)),
            fact("Answers in", if disk.response > 0.0 { format!("{:.2} ms", disk.response) } else { "–".into() }),
            fact("Reads", rate(disk.read)),
            fact("Writes", rate(disk.written)),
            fact("Size", text::size(disk.size)),
        ];
        facts.extend(h.temperature.map(|w| Fact { ink: Some(warmth(&t, w, 70.0)), ..fact("Temperature", degrees(w)) }));
        let worn = h.used.is_some_and(|u| u >= 90);
        facts.extend(h.used.map(|u| Fact { ink: worn.then_some(t.bad), ..fact("Life used up", format!("{u} %")) }));
        facts.extend(h.spare.map(|s| fact("Spare blocks left", format!("{s} %"))));
        facts.extend(h.written.map(|b| fact("Written so far", text::size(b))));
        facts.extend(h.read.map(|b| fact("Read so far", text::size(b))));
        facts.extend(h.hours.map(|n| fact("On for", format!("{} hours", text::count(n)))));
        facts.extend(h.starts.map(|n| fact("Turned on", format!("{} times", text::count(n)))));
        let faulty = h.errors.is_some_and(|e| e > 0);
        facts.extend(h.errors.map(|e| Fact { ink: faulty.then_some(t.bad), ..fact("Data errors", text::count(e)) }));
        let words = match () {
            _ if h.warning => "This disk says that something is wrong with it. Copy what matters to another one now.",
            _ if faulty => "Some data could not be read or written. Keep a copy of what matters.",
            _ if worn => "Nearly all of what it was made to write is written. It can go on for long, but keep a copy.",
            _ if h.used.is_some() => "Healthy.",
            _ => "This disk doesn’t tell how healthy it is.",
        };
        let line = rect(area.left, area.bottom - 20.0 * d, area.right, area.bottom);
        let ink = if h.warning || faulty || worn { t.bad } else { t.dim };
        c.line_in(words, line, 12.0, false, Align::Left, ink)?;
        let bottom = self.paint_facts(p, rect(area.left, area.top, area.right, line.top - 8.0 * d), &facts)?;
        let key = format!("disk {}", disk.number);
        let half = area.top + (bottom - area.top) * 0.5;
        let busy = [Curve { values: self.history.get(&key), rgb: t.accent }];
        self.paint_graph(p, rect(area.left, area.top, area.right, half - 8.0 * d), ("Busy", &self.span()), &busy, 1.0)?;
        let of = |what: &str| self.history.get(&format!("{key} {what}"));
        self.paint_rates(
            p,
            rect(area.left, half, area.right, bottom),
            ("reading", of("read")),
            ("writing", of("write")),
        )
    }

    /// Two rates in one graph, in different colours that the words above it explain.
    fn paint_rates(
        &self,
        p: &Page<Hit>,
        area: Rect,
        (first, a): (&str, Option<&VecDeque<f32>>),
        (second, b): (&str, Option<&VecDeque<f32>>),
    ) -> Result<()> {
        let t = p.canvas.theme;
        let top = round_top(a.iter().chain(&b).flat_map(|v| v.iter().copied()), 65_536.0);
        let lines = [Curve { values: a, rgb: t.accent }, Curve { values: b, rgb: t.good }];
        let words = format!("Blue: {first}, green: {second}");
        self.paint_graph(p, area, (&words, &format!("up to {}", rate(top as f64))), &lines, top)
    }

    fn paint_network(&self, p: &mut Page<Hit>, area: Rect, id: u64) -> Result<()> {
        let Some(n) = self.now.networks.iter().find(|n| n.id == id) else { return Ok(()) };
        let area = self.paint_name(p, area, &n.name, &n.device)?;
        let mut facts = vec![
            fact("Receives", rate(n.received)),
            fact("Sends", rate(n.sent)),
            fact("Connected with", bits(n.speed)),
            fact("Kind", if n.wireless { "Wi-Fi" } else { "Cable" }),
        ];
        if !n.address.is_empty() {
            facts.push(fact("Address", n.address.clone()));
        }
        let bottom = self.paint_facts(p, area, &facts)?;
        let of = |what: &str| self.history.get(&format!("net {id} {what}"));
        self.paint_rates(
            p,
            rect(area.left, area.top, area.right, bottom),
            ("receiving", of("in")),
            ("sending", of("out")),
        )
    }

    fn paint_gpu(&self, p: &mut Page<Hit>, area: Rect, at: usize) -> Result<()> {
        let (d, t) = (p.canvas.dpi, p.canvas.theme);
        let Some(g) = self.now.gpus.get(at) else { return Ok(()) };
        let area = self.paint_name(p, area, "Graphics", &g.name)?;
        let mut facts = vec![
            fact("In use", percent(g.load)),
            fact("Own memory", format!("{} of {}", text::size(g.memory), text::size(g.memory_total))),
            fact("Shared memory", text::size(g.shared)),
        ];
        facts.extend(g.temperature.map(|w| Fact { ink: Some(warmth(&t, w, 90.0)), ..fact("Temperature", degrees(w)) }));
        facts.extend(g.fan.map(|f| fact("Fan", format!("{} rpm", text::count(f as u64)))));
        facts.extend(g.power.map(|w| fact("Power", percent(w))));
        let bottom = self.paint_facts(p, area, &facts)?;
        // what its parts do, the busy ones first
        let mut engines: Vec<_> = g.engines.iter().collect();
        engines.sort_by(|a, b| b.1.total_cmp(&a.1));
        engines.truncate(5);
        let top = bottom - engines.len() as f32 * 22.0 * d;
        for (i, (name, load)) in engines.iter().enumerate() {
            let y = top + 22.0 * d * i as f32;
            let line = rect(area.left, y, area.right, y + 20.0 * d);
            let c = p.canvas;
            c.line_in(name, line, 12.0, false, Align::Left, t.dim)?;
            c.line_in(&percent(*load), line, 12.0, false, Align::Right, t.dim)?;
            let middle = (line.top + line.bottom) / 2.0;
            let bar = rect(line.left + 150.0 * d, middle - 3.0 * d, line.right - 60.0 * d, middle + 3.0 * d);
            p.bar(bar, load / 100.0, t.accent);
        }
        let lines = [Curve { values: self.history.get(&format!("gpu {at}")), rgb: t.accent }];
        let graphs = rect(area.left, area.top, area.right, top - 12.0 * d);
        self.paint_with_warmth(p, graphs, "In use", &format!("gpu {at}"), &lines)
    }

    // ---- startup and services ----

    fn paint_startup(&mut self, p: &mut Page<Hit>) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let line = rect(p.left, p.y, p.right, p.y + 34.0 * d);
        let Some(entries) = self.startup.take() else { return Ok(()) };
        let on = entries.iter().filter(|e| e.0.on).count();
        let words = format!("{on} of {} start with Windows. The fewer, the sooner it is ready.", entries.len());
        c.line_in(&words, line, 13.0, false, Align::Left, t.dim)?;
        let area = rect(p.left, p.y + 42.0 * d, p.right, c.height - 10.0 * d);
        let done = self.list(p, area, entries.len(), |app, p, at, line| {
            let (e, program) = &entries[at];
            let (hit, switch) = (Hit::Entry(at), Hit::Switch(at));
            let hot = p.is_hot(&hit) || p.is_hot(&switch);
            app.row_box(p, line, app.chosen == Some(at), hot, hit);
            let side = (18.0 * d).round();
            let y = ((line.top + line.bottom - side) / 2.0).round();
            let place = rect(line.left + 10.0 * d, y, line.left + 10.0 * d + side, y + side);
            let image = if program.is_empty() { None } else { app.pictures.get(program, side as u32) };
            match image {
                Some(image) => c.draw_image(&image, place, 1.0),
                None => c.symbol("\u{E7B8}", place, 13.0, t.dim)?,
            }
            let names = rect(place.right + 10.0 * d, line.top, line.left + 280.0 * d, line.bottom);
            c.line_in(&e.title, names, 13.0, false, Align::Left, if e.on { t.text } else { t.dim })?;
            let command = rect(names.right + 10.0 * d, line.top, line.right - 160.0 * d, line.bottom);
            c.line_in(&e.command, command, 12.0, false, Align::Left, t.dim)?;
            let who = rect(command.right + 8.0 * d, line.top, line.right - 60.0 * d, line.bottom);
            c.line_in(if e.everyone { "All users" } else { "" }, who, 12.0, false, Align::Right, t.dim)?;
            let middle = (line.top + line.bottom) / 2.0;
            let knob = rect(line.right - 48.0 * d, middle - 9.0 * d, line.right - 12.0 * d, middle + 9.0 * d);
            let way = c.fade_of(0x5AFE_0000 + at as u64, e.on);
            p.ring(knob, 9.0, &switch);
            c.round_box(knob, 9.0, t.raised, 1.0);
            c.round_box(knob, 9.0, t.accent, way);
            let x = knob.left + 9.0 * d + (knob.right - knob.left - 18.0 * d) * way;
            c.circle(x, middle, 6.0 * d, if e.on { t.on_accent } else { t.dim });
            p.spots.push((knob, switch));
            Ok(())
        });
        self.startup = Some(entries);
        done
    }

    fn paint_services(&mut self, p: &mut Page<Hit>) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        self.paint_search(p, "Name of a service")?;
        let services: Vec<_> = self.shown_services().into_iter().cloned().collect();
        let running = services.iter().filter(|s| s.running).count();
        let line = rect(p.left + 340.0 * d, p.y, p.right, p.y + 34.0 * d);
        c.line_in(&format!("{running} of {} run", services.len()), line, 13.0, false, Align::Right, t.dim)?;
        let area = rect(p.left, p.y + 42.0 * d, p.right, c.height - 10.0 * d);
        if services.is_empty() && self.services.is_some() {
            return c.message(area, "Nothing found", "No service has this in its name.");
        }
        self.list(p, area, services.len(), |app, p, at, line| {
            let s = &services[at];
            let hit = Hit::Service(at);
            let hot = p.is_hot(&hit);
            app.row_box(p, line, app.chosen == Some(at), hot, hit);
            let middle = (line.top + line.bottom) / 2.0;
            let ink = if s.running { t.good } else { t.line };
            c.circle(line.left + 16.0 * d, middle, 4.0 * d, ink);
            let wide = line.right - line.left;
            let names = rect(line.left + 32.0 * d, line.top, line.left + wide * 0.5, line.bottom);
            c.line_in(&s.title, names, 13.0, false, Align::Left, if s.running { t.text } else { t.dim })?;
            let short = rect(names.right + 10.0 * d, line.top, line.left + wide * 0.76, line.bottom);
            c.line_in(&s.name, short, 12.0, false, Align::Left, t.dim)?;
            let state = match () {
                _ if s.changing => "Changing…".to_string(),
                _ if s.running => format!("PID {}", s.process),
                _ => "Stopped".into(),
            };
            let end = rect(short.right, line.top, line.right - 12.0 * d, line.bottom);
            c.line_in(&state, end, 12.0, false, Align::Right, t.dim)
        })
    }

    fn paint_settings(&self, p: &mut Page<Hit>) -> Result<()> {
        p.title("Settings")?;
        p.theme(Hit::Theme)?;
        let choice = |name, pause| (name, self.pause == pause, Hit::Pause(pause));
        p.choice(
            "How often it looks",
            "Twice a second, every second, or every four. While its window is minimized, it looks less often.",
            &[choice("Often", 500), choice("Normal", 1000), choice("Seldom", 4000)],
        )?;
        p.switch("Always on top", "The window stays above all others.", self.on_top, Hit::OnTop)?;
        if self.elevated {
            p.card("Administrator", "It runs as administrator, and can end and change what belongs to others.", 0.0)?;
        } else {
            p.card_buttons(
                "Administrator",
                "Most works without. Services, startup apps for all users and programs of others need one. Windows asks you first.",
                &[("Continue as one", false, Hit::Administrator)],
            )?;
        }
        p.card(
            "Good to know",
            "Hold Ctrl and the list stands still. Right-click the headings to choose what they show. Type to search. \
             Read and write counts everything a program reads and writes, not only what reaches a disk.",
            0.0,
        )?;
        Ok(())
    }
}
