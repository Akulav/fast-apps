//! Drawing the task manager, and where everything is.

use std::collections::HashMap;
use std::time::Instant;

use fast_common::canvas::{Align, CONTROL, Canvas, Rect, inset, inside, rect};
use fast_common::glow::Look;
use fast_common::page::{self, Page, TabItem};
use fast_common::theme::Theme;
use fast_common::window::TITLE;
use fast_common::{settings, text};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::core::Result;

use crate::disk::Disk;
use crate::processes::Process;
use crate::table::{COLUMNS, Column, Pick, Row, duration, percent, rate, status_of};
use crate::{Device, Hit, Past, ROW, TABS, Tab, Tasks};
use fast_common::services::{self, By, Service};

/// The side bar of every page (`Page::new`).
const SIDE: f32 = page::WIDE;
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

/// A line of a graph: its values, in which colour, and what they are.
struct Curve<'a> {
    values: Option<&'a Past>,
    rgb: u32,
    name: &'a str,
}

/// What a graph is about has a colour of its own, the same everywhere. They were checked against what is behind them, and
/// next to each other for people who see colours differently.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Ink {
    Processor,
    Memory,
    Graphics,
    Disk,
    Network,
    Warmth,
    /// The second line in any graph.
    Second,
}

impl Ink {
    fn rgb(self, t: &Theme) -> u32 {
        let (dark, light) = match self {
            Ink::Processor => (0x3d8bff, 0x1f6fe0),
            Ink::Memory => (0x9a7bff, 0x7a45d6),
            Ink::Graphics => (0xe5609a, 0xbf2f74),
            Ink::Disk => (0x1fab74, 0x009080),
            Ink::Network => (0x1f9fd6, 0x0a76a8),
            Ink::Warmth => (0xf0524f, 0xc42b2b),
            Ink::Second => (0xde7a22, 0xc05a08),
        };
        if t.dark { dark } else { light }
    }
}

/// The three that use the most, with the processes of each name together.
fn most<'a>(all: impl Iterator<Item = (&'a str, f64)>) -> Vec<(&'a str, f64)> {
    let mut sums: HashMap<&str, f64> = HashMap::new();
    for (name, value) in all.filter(|a| a.1 > 0.0) {
        *sums.entry(name).or_default() += value;
    }
    let mut sums: Vec<_> = sums.into_iter().collect();
    sums.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
    sums.truncate(3);
    sums
}

/// What the height of a graph means.
#[derive(Clone, Copy)]
enum Scale {
    /// Of everything there is: values between 0 and 1.
    Percent,
    Degrees,
    /// Bytes per second, up to this many.
    Rate(f32),
}

impl Scale {
    fn top(self) -> f32 {
        match self {
            Scale::Percent => 1.0,
            Scale::Degrees => 100.0,
            Scale::Rate(top) => top,
        }
    }

    /// What is written at a line of the scale.
    fn label(self, value: f32) -> String {
        match self {
            Scale::Percent => format!("{:.0} %", value * 100.0),
            Scale::Degrees => degrees(value),
            Scale::Rate(_) => rate(value as f64),
        }
    }

    fn exact(self, value: f32) -> String {
        if let Scale::Percent = self { percent(value * 100.0) } else { self.label(value) }
    }
}

/// How far back a graph goes, and up to when.
#[derive(Clone, Copy)]
struct Times {
    now: Instant,
    seconds: f32,
}

/// "45 s", "3 min", and "now" at the end.
fn ago(seconds: f32) -> String {
    match seconds {
        s if s < 0.5 => "now".into(),
        s if s >= 120.0 || s == 60.0 => format!("{} min", (s / 6.0).round() / 10.0),
        s => format!("{} s", (s * 10.0).round() / 10.0),
    }
}

/// Into how many parts the time is divided, so that round numbers come out.
fn parts(seconds: f32) -> usize {
    if seconds % 4.0 == 0.0 { 4 } else { 3 }
}

/// Draws the values at the time they are from: the newest at the right edge.
fn curves(c: &Canvas, area: Rect, lines: &[Curve], top: f32, times: Times, small: bool) -> Result<()> {
    let (d, t) = (c.dpi, c.theme);
    let radius = if small { 4.0 } else { 8.0 };
    // a calm, even ground: darker than the glass around it, or lighter in the light theme
    c.round_box(area, radius, if t.dark { 0x05070d } else { 0xffffff }, if small { 0.45 } else { 0.6 });
    c.edge(area, radius, t.text, 0.07);
    let inner = inset(area, 1.0 * d);
    if !small {
        for part in 1..4 {
            let y = (area.top + (area.bottom - area.top) * part as f32 / 4.0).round();
            c.fill(rect(inner.left, y, inner.right, y + 1.0), t.text, 0.07);
        }
        let parts = parts(times.seconds);
        for part in 1..parts {
            let x = (area.left + (area.right - area.left) * part as f32 / parts as f32).round();
            c.fill(rect(x, inner.top, x + 1.0, inner.bottom), t.text, 0.04);
        }
    }
    c.clipped(inner, || {
        for (at, line) in lines.iter().enumerate() {
            let Some(values) = line.values else { continue };
            let place = |(at, v): &(Instant, f32)| {
                (1.0 - times.now.saturating_duration_since(*at).as_secs_f32() / times.seconds, v / top)
            };
            let values: Vec<(f32, f32)> = values.iter().map(place).collect();
            let area = rect(inner.left, inner.top + 1.0 * d, inner.right, inner.bottom);
            // the ground below two lines would be a colour that belongs to neither
            let below = if at > 0 { 0.0 } else { 0.3 };
            c.graph(area, &values, line.rgb, if small { 1.5 } else { 2.0 }, below)?;
        }
        Ok(())
    })
}

impl Tasks {
    pub fn paint(&mut self, c: &Canvas) -> Result<()> {
        let tabs =
            TABS.map(|(tab, symbol, name)| TabItem { symbol, name, open: self.tab == tab, action: Hit::Tab(tab) });
        let mut p = Page::new(c, "Fast Task Manager", &tabs, self.hot.clone(), TITLE * c.dpi, None, Hit::Author)?;
        self.listed = false;
        match self.tab {
            Tab::Settings => p.scrolled("settings", |p| self.paint_settings(p))?,
            Tab::About => p.about(
                "Fast Task Manager",
                "Sees everything, takes next to nothing",
                "windows-rs. Processor temperatures come from MSI Afterburner, HWiNFO or Core Temp, while one of them runs.",
                self.icon.as_ref(),
                [Hit::Author, Hit::Project, Hit::Launcher],
            )?,
            _ => {
                // these use all of the room
                (p.left, p.right) = ((SIDE + 12.0) * c.dpi, c.width - 20.0 * c.dpi);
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
        if !self.listed {
            self.line.hide();
        }
        Ok(())
    }

    /// The field to search in, at the left edge; returns where the rest begins.
    fn paint_search(&self, p: &mut Page<Hit>, hint: &str) -> Result<f32> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let width = ((p.right - p.left) * 0.4).min(320.0 * d);
        let area = rect(p.left, p.y, p.left + width, p.y + 34.0 * d);
        c.card(area, CONTROL);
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
        let at = c.slide(0x7A5C + self.tab as u64, self.scroll.at * height, 24.0 * height) / height;
        let first = at.max(0.0) as usize;
        let origin = (area.left, (area.top - at * height).round());
        self.origin = origin;
        c.clipped(area, || {
            c.glow("rows", origin, Look { rgb: c.theme.raised, alpha: 0.6, line: false, bouncy: false });
            for at in first..count.min(first + self.scroll.fit.ceil() as usize + 1) {
                let y = origin.1 + (at as f32 * height).round();
                row(self, p, at, rect(area.left, y, area.right, y + height))?;
            }
            Ok::<_, windows::core::Error>(())
        })?;
        let (all, fit) = (count as f32, self.scroll.fit);
        self.line.draw(c, area, area.right + 8.0 * d, fit / all, at / (all - fit).max(0.001), c.theme.dim);
        self.listed = true;
        Ok(())
    }

    /// Lights a row that the mouse is on or that is chosen, and notes where it is. Rows can stick out at both ends.
    /// The list sorts itself again all the time: the light stays under the mouse and doesn't follow what was there.
    fn row_box(&self, p: &mut Page<Hit>, line: Rect, chosen: bool, hit: Hit) {
        let c = p.canvas;
        let on_list =
            matches!(self.hot, Some(Hit::Row(_) | Hit::Arrow(_) | Hit::Entry(_) | Hit::Switch(_) | Hit::Service(_)));
        let hot = on_list && inside(&line, self.mouse.0, self.mouse.1);
        let inner = rect(line.left, line.top + 1.0, line.right, line.bottom - 1.0);
        if chosen {
            c.round_box(inner, 6.0, c.theme.accent, 0.28);
        } else if hot {
            c.light("rows", self.origin, inner, 6.0);
        }
        p.spots.push((line, hit));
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
        let chosen = self.picked == Some(row.pick);
        if let Pick::Head(kind) = row.pick {
            self.row_box(p, line, chosen, hit);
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
        self.row_box(p, line, chosen, hit);
        let process = &self.now.processes[row.at];
        let mut x = line.left + 6.0 * d;
        if row.count > 1 {
            let arrow = rect(x, line.top, x + 18.0 * d, line.bottom);
            let open = self.open.contains(&row.pick);
            c.symbol(if open { "\u{E70D}" } else { "\u{E76C}" }, arrow, 9.0, t.dim)?;
            p.spots.push((arrow, Hit::Arrow(row.pick)));
        }
        if self.grouped {
            x += if row.inside { 44.0 } else { 20.0 } * d;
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

    // ---- performance ----

    fn paint_performance(&self, p: &mut Page<Hit>) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let now = &self.now;
        let history = |key: &str| self.history.get(key);
        let curve = |values, rgb| Curve { values, rgb, name: "" };
        let mut devices = vec![(
            Device::Cpu,
            "Processor".to_string(),
            [Some(percent(now.cpu.load)), now.sensors.cpu.map(degrees)],
            vec![curve(history("cpu"), Ink::Processor.rgb(&t))],
            1.0,
        )];
        let used = now.memory.total - now.memory.available;
        let words = format!("{} of {}", text::size(used), text::size(now.memory.total));
        let line = vec![curve(history("memory"), Ink::Memory.rgb(&t))];
        devices.push((Device::Memory, "Memory".into(), [Some(words), None], line, 1.0));
        for (i, g) in now.gpus.iter().enumerate() {
            let name = if now.gpus.len() > 1 { format!("Graphics {}", i + 1) } else { "Graphics".into() };
            let line = vec![curve(history(&format!("gpu {i}")), Ink::Graphics.rgb(&t))];
            devices.push((Device::Gpu(i), name, [Some(percent(g.load)), g.temperature.map(degrees)], line, 1.0));
        }
        for k in &now.disks {
            let name = if k.letters.is_empty() { format!("Disk {}", k.number) } else { format!("Disk {}", k.letters) };
            let line = vec![curve(history(&format!("disk {}", k.number)), Ink::Disk.rgb(&t))];
            let words = [Some(percent(k.active)), k.health.temperature.map(degrees)];
            devices.push((Device::Disk(k.number), name, words, line, 1.0));
        }
        for n in &now.networks {
            let (inn, out) = (history(&format!("net {} in", n.id)), history(&format!("net {} out", n.id)));
            let top = round_top(inn.iter().chain(&out).flat_map(|v| v.iter().map(|v| v.1)), 16_384.0);
            let line = vec![curve(inn, Ink::Network.rgb(&t)), curve(out, Ink::Second.rgb(&t))];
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
                c.card(area, CONTROL);
                c.round_box(
                    rect(area.left, area.top + 14.0 * d, area.left + 3.0 * d, area.bottom - 14.0 * d),
                    1.5,
                    lines.first().map_or(t.accent, |l| l.rgb),
                    1.0,
                );
            } else if p.is_hot(&hit) {
                c.light("devices", (0.0, 0.0), area, 10.0);
            }
            let graph = rect(area.left + 12.0 * d, area.top + 9.0 * d, area.left + 66.0 * d, area.bottom - 9.0 * d);
            curves(c, graph, &lines, top, self.times(), true)?;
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

    /// Who uses the most of it now, on a line below the name. Programs with many processes count as one.
    fn paint_most(
        &self,
        p: &Page<Hit>,
        area: Rect,
        value: impl Fn(&Process) -> f64,
        words: impl Fn(f64) -> String,
    ) -> Result<Rect> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let line = rect(area.left, area.top - 6.0 * d, area.right, area.top + 14.0 * d);
        let most = most(self.now.processes.iter().map(|p| (p.title(), value(p))));
        let all: Vec<String> = most.iter().map(|(name, value)| format!("{name} {}", words(*value))).collect();
        let text = if all.is_empty() { "Nothing uses it now".into() } else { format!("Most: {}", all.join("  ·  ")) };
        c.line_in(&text, line, 12.0, false, Align::Left, t.dim)?;
        Ok(rect(area.left, line.bottom + 10.0 * d, area.right, area.bottom))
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

    /// A graph with what its lines are above it, a scale at its left and the time below.
    fn paint_graph(&self, p: &Page<Hit>, area: Rect, lines: &[Curve], scale: Scale) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let line = rect(area.left, area.top, area.right, area.top + 20.0 * d);
        let mut x = area.left;
        for curve in lines {
            let middle = (line.top + line.bottom) / 2.0;
            c.circle(x + 4.0 * d, middle + 1.0 * d, 4.0 * d, curve.rgb);
            x += 14.0 * d;
            c.line_in(curve.name, rect(x, line.top, line.right, line.bottom), 12.0, false, Align::Left, t.dim)?;
            x += c.measure(curve.name, 12.0, false)? + 16.0 * d;
        }
        // the first line is what the graph is about
        let times = self.times();
        let most = lines.iter().filter_map(|l| l.values).flatten().map(|v| v.1).fold(0.0, f32::max);
        let plot = rect(area.left + 62.0 * d, line.bottom + 4.0 * d, area.right, area.bottom - 20.0 * d);
        // under the mouse: what it was then
        let along = |x: f32| (1.0 - (x - plot.left) / (plot.right - plot.left)) * times.seconds;
        let pointed = inside(&plot, self.mouse.0, self.mouse.1).then(|| along(self.mouse.0)).and_then(|back| {
            let then = |v: &(Instant, f32)| times.now.saturating_duration_since(v.0).as_secs_f32();
            let near = |past: &Past| {
                let nearest = past.iter().min_by(|a, b| (then(a) - back).abs().total_cmp(&(then(b) - back).abs()))?;
                ((then(nearest) - back).abs() < times.seconds / 12.0).then(|| (then(nearest), nearest.1))
            };
            let values: Vec<_> = lines.iter().map(|l| l.values.and_then(near)).collect();
            let time = values.iter().flatten().next()?.0;
            Some((time, values))
        });
        let words = match &pointed {
            Some((time, values)) => {
                let all: Vec<String> = values.iter().flatten().map(|v| scale.exact(v.1)).collect();
                let when = if *time < 0.5 { "now".into() } else { format!("{} ago", ago(time.round())) };
                format!("{when}: {}", all.join("  ·  "))
            }
            None => format!("at most {}", scale.exact(most)),
        };
        if x + c.measure(&words, 12.0, false)? < line.right {
            c.line_in(
                &words,
                line,
                12.0,
                pointed.is_some(),
                Align::Right,
                if pointed.is_some() { t.text } else { t.dim },
            )?;
        }
        let high = plot.bottom - plot.top;
        if high < 24.0 * d {
            return Ok(());
        }
        curves(c, plot, lines, scale.top(), times, false)?;
        if let Some((time, values)) = pointed {
            let x = plot.left + (plot.right - plot.left) * (1.0 - time / times.seconds);
            c.fill(rect(x.round(), plot.top, x.round() + 1.0, plot.bottom), t.text, 0.35);
            for (curve, value) in lines.iter().zip(values) {
                if let Some((_, value)) = value {
                    let y = plot.bottom - (high - d) * (value / scale.top()).clamp(0.0, 1.0);
                    c.circle(x, y, 5.5 * d, if t.dark { 0x0b0f1c } else { 0xffffff });
                    c.circle(x, y, 4.0 * d, curve.rgb);
                }
            }
        }
        let every = if high < 90.0 * d { 2 } else { 1 };
        for part in (0..=4).step_by(every) {
            let y = plot.bottom - high * part as f32 / 4.0;
            // the ones at the ends stay beside the graph
            let y = y.clamp(plot.top + 6.0 * d, plot.bottom - 6.0 * d);
            let place = rect(area.left, y - 9.0 * d, plot.left - 8.0 * d, y + 9.0 * d);
            c.line_in(&scale.label(scale.top() * part as f32 / 4.0), place, 11.0, false, Align::Right, t.dim)?;
        }
        let parts = parts(times.seconds);
        for part in 0..=parts {
            let along = part as f32 / parts as f32;
            let x = plot.left + (plot.right - plot.left) * along;
            let (align, from) = match part {
                0 => (Align::Left, x),
                p if p == parts => (Align::Right, x - 80.0 * d),
                _ => (Align::Centre, x - 40.0 * d),
            };
            let place = rect(from, plot.bottom + 3.0 * d, from + 80.0 * d, plot.bottom + 20.0 * d);
            c.line_in(&ago(times.seconds * (1.0 - along)), place, 11.0, false, align, t.dim)?;
        }
        Ok(())
    }

    /// The time that the graphs show.
    fn times(&self) -> Times {
        Times { now: self.looked, seconds: self.span() }
    }

    /// Two graphs above each other: what it does, and how warm it gets, if that is known.
    fn paint_with_warmth(&self, p: &Page<Hit>, area: Rect, key: &str, lines: &[Curve]) -> Result<()> {
        let d = p.canvas.dpi;
        let Some(warm) = self.history.get(&format!("{key} warm")).filter(|_| area.bottom - area.top > 220.0 * d) else {
            return self.paint_graph(p, area, lines, Scale::Percent);
        };
        let split = area.top + (area.bottom - area.top) * 0.62;
        self.paint_graph(p, rect(area.left, area.top, area.right, split - 6.0 * d), lines, Scale::Percent)?;
        let line = [Curve { values: Some(warm), rgb: Ink::Warmth.rgb(&p.canvas.theme), name: "Temperature" }];
        self.paint_graph(p, rect(area.left, split + 2.0 * d, area.right, area.bottom), &line, Scale::Degrees)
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
            let words =
                "For its temperature, run Core Temp, MSI Afterburner, or HWiNFO with shared memory: Windows has none.";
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
        let beside = rect(area.left, area.top + 12.0 * d, area.right - width - 16.0 * d, area.bottom);
        self.paint_most(p, beside, |p| p.cpu as f64, |v| percent(v as f32))?;
        let graphs = rect(area.left, area.top + 38.0 * d, area.right, bottom);
        if !self.per_core {
            let second = Ink::Second.rgb(&t);
            let kernel = Curve { values: self.history.get("kernel"), rgb: second, name: "of that, Windows itself" };
            let lines =
                [Curve { values: self.history.get("cpu"), rgb: Ink::Processor.rgb(&t), name: "In use" }, kernel];
            return self.paint_with_warmth(p, graphs, "cpu", &lines);
        }
        let words = format!(
            "One box for each thread: from 0 % at the bottom to 100 % at the top, over the last {}",
            ago(self.span())
        );
        let line = rect(graphs.left, graphs.top - 4.0 * d, graphs.right, graphs.top + 14.0 * d);
        c.line_in(&words, line, 12.0, false, Align::Left, t.dim)?;
        let graphs = rect(graphs.left, graphs.top + 20.0 * d, graphs.right, graphs.bottom);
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
            let line =
                [Curve { values: self.history.get(&format!("core {i}")), rgb: Ink::Processor.rgb(&t), name: "" }];
            curves(c, area, &line, 1.0, self.times(), true)?;
            if high > 30.0 * d {
                let words = rect(area.left + 6.0 * d, area.top + 2.0 * d, area.right - 6.0 * d, area.top + 18.0 * d);
                c.line_in(&percent(*load), words, 11.0, false, Align::Right, t.dim)?;
                if wide > 84.0 * d {
                    c.line_in(&(i + 1).to_string(), words, 11.0, false, Align::Left, t.dim)?;
                }
            }
        }
        Ok(())
    }

    fn paint_memory(&self, p: &mut Page<Hit>, area: Rect) -> Result<()> {
        let (d, t, m) = (p.canvas.dpi, p.canvas.theme, &self.now.memory);
        let title = format!("{} {}", text::size(m.total), m.kind);
        let area = self.paint_name(p, area, "Memory", &title)?;
        let area = self.paint_most(p, area, |p| p.memory as f64, |v| text::size(v as u64))?;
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
        p.bar(bar, part, if part > 0.9 { t.bad } else { Ink::Memory.rgb(&t) });
        let line = [Curve { values: self.history.get("memory"), rgb: Ink::Memory.rgb(&t), name: "In use" }];
        let graph = rect(area.left, area.top, area.right, bar.top - 12.0 * d);
        self.paint_graph(p, graph, &line, Scale::Percent)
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
        let busy = [Curve { values: self.history.get(&key), rgb: Ink::Disk.rgb(&t), name: "Busy" }];
        self.paint_graph(p, rect(area.left, area.top, area.right, half - 8.0 * d), &busy, Scale::Percent)?;
        let of = |what: &str| self.history.get(&format!("{key} {what}"));
        self.paint_rates(
            p,
            rect(area.left, half, area.right, bottom),
            Ink::Disk,
            ("Reading", of("read")),
            ("Writing", of("write")),
        )
    }

    /// Two rates in one graph, in different colours.
    fn paint_rates(
        &self,
        p: &Page<Hit>,
        area: Rect,
        ink: Ink,
        (first, a): (&str, Option<&Past>),
        (second, b): (&str, Option<&Past>),
    ) -> Result<()> {
        let t = p.canvas.theme;
        let top = round_top(a.iter().chain(&b).flat_map(|v| v.iter().map(|v| v.1)), 65_536.0);
        let one = |values, ink: Ink, name| Curve { values, rgb: ink.rgb(&t), name };
        let lines = [one(a, ink, first), one(b, Ink::Second, second)];
        self.paint_graph(p, area, &lines, Scale::Rate(top))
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
            Ink::Network,
            ("Receiving", of("in")),
            ("Sending", of("out")),
        )
    }

    fn paint_gpu(&self, p: &mut Page<Hit>, area: Rect, at: usize) -> Result<()> {
        let (d, t) = (p.canvas.dpi, p.canvas.theme);
        let Some(g) = self.now.gpus.get(at) else { return Ok(()) };
        let area = self.paint_name(p, area, "Graphics", &g.name)?;
        let area = match self.now.gpus.len() {
            1 => self.paint_most(p, area, |p| p.gpu.unwrap_or(0.0) as f64, |v| percent(v as f32))?,
            _ => area, // it isn't told which of them a program uses
        };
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
            p.bar(bar, load / 100.0, Ink::Graphics.rgb(&t));
        }
        let lines =
            [Curve { values: self.history.get(&format!("gpu {at}")), rgb: Ink::Graphics.rgb(&t), name: "In use" }];
        let graphs = rect(area.left, area.top, area.right, top - 12.0 * d);
        self.paint_with_warmth(p, graphs, &format!("gpu {at}"), &lines)
    }

    // ---- startup and services ----

    fn paint_startup(&mut self, p: &mut Page<Hit>) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let line = rect(p.left, p.y, p.right, p.y + 34.0 * d);
        let Some(entries) = self.startup.take() else { return Ok(()) };
        let on = entries.iter().filter(|e| e.0.on).count();
        let (folder, locate) = (p.button_width("Startup folder")?, p.button_width("Show in folder")?);
        let left = line.right - folder - locate - 10.0 * d;
        let next = p.button_of(locate, "Show in folder", left, line.top, self.chosen.is_some(), Hit::Locate)?;
        p.button_of(folder, "Startup folder", next, line.top, false, Hit::StartupFolder)?;
        let words = format!("{on} of {} start with Windows. The fewer, the sooner it is ready.", entries.len());
        c.line_in(&words, rect(line.left, line.top, left - 10.0 * d, line.bottom), 13.0, false, Align::Left, t.dim)?;
        let area = rect(p.left, p.y + 42.0 * d, p.right, c.height - 10.0 * d);
        let done = self.list(p, area, entries.len(), |app, p, at, line| {
            let (e, program) = &entries[at];
            let (hit, switch) = (Hit::Entry(at), Hit::Switch(at));
            app.row_box(p, line, app.chosen == Some(at), hit);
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
            c.switch(knob, way);
            p.spots.push((knob, switch));
            Ok(())
        });
        self.startup = Some(entries);
        done
    }

    fn paint_services(&mut self, p: &mut Page<Hit>) -> Result<()> {
        self.paint_search(p, "Name of a service")?;
        let all = self.services.take();
        let done = self.paint_service_list(p, all.as_deref());
        self.services = all;
        done
    }

    fn paint_service_list(&mut self, p: &mut Page<Hit>, all: Option<&[Service]>) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let services = services::found(all.unwrap_or_default(), &self.filter.text());
        let running = services.iter().filter(|s| s.running).count();
        let line = rect(p.left + 340.0 * d, p.y, p.right, p.y + 34.0 * d);
        c.line_in(&format!("{running} of {} run", services.len()), line, 13.0, false, Align::Right, t.dim)?;
        let wide = p.right - p.left;
        // name, short name, process and state: where each of them begins
        let places = [32.0 * d, wide * 0.48, wide * 0.72, wide - 100.0 * d, wide - 8.0 * d].map(|x| p.left + x);
        let head = rect(p.left, p.y + 42.0 * d, p.right, p.y + 68.0 * d);
        let names = [(By::Title, "Name"), (By::Name, "Short name"), (By::Process, "PID"), (By::State, "Status")];
        for (i, (by, name)) in names.into_iter().enumerate() {
            let hit = Hit::SortServices(by);
            let (sorted, hot) = (self.services_by.0 == by, p.is_hot(&hit));
            let cell = rect(places[i], head.top, places[i + 1] - 10.0 * d, head.bottom);
            c.line_in(name, cell, 12.0, sorted, Align::Left, if sorted || hot { t.text } else { t.dim })?;
            if sorted {
                let x = cell.left + c.measure(name, 12.0, true)? + 4.0 * d;
                let arrow = rect(x, cell.top + 1.0 * d, x + 14.0 * d, cell.bottom + 1.0 * d);
                c.symbol(if self.services_by.1 { "\u{E70D}" } else { "\u{E70E}" }, arrow, 7.0, t.dim)?;
            }
            p.spots.push((cell, hit));
        }
        c.fill(rect(p.left, head.bottom + 3.0 * d, p.right, head.bottom + 3.0 * d + 1.0), t.line, 1.0);
        let area = rect(p.left, head.bottom + 4.0 * d, p.right, c.height - 10.0 * d);
        if services.is_empty() && all.is_some() {
            return c.message(area, "Nothing found", "No service has this in its name.");
        }
        self.list(p, area, services.len(), |app, p, at, line| {
            let s = services[at];
            let hit = Hit::Service(at);
            app.row_box(p, line, app.chosen == Some(at), hit);
            let middle = (line.top + line.bottom) / 2.0;
            let ink = match () {
                _ if s.running => t.good,
                _ if s.paused || s.changing => t.accent,
                _ => t.line,
            };
            c.circle(line.left + 16.0 * d, middle, 4.0 * d, ink);
            let cell = |i: usize| rect(places[i], line.top, places[i + 1] - 10.0 * d, line.bottom);
            c.line_in(&s.title, cell(0), 13.0, false, Align::Left, if s.running { t.text } else { t.dim })?;
            c.line_in(&s.name, cell(1), 12.0, false, Align::Left, t.dim)?;
            let process = if s.process > 0 { s.process.to_string() } else { String::new() };
            c.line_in(&process, cell(2), 12.0, false, Align::Left, t.dim)?;
            c.line_in(s.state(), cell(3), 12.0, false, Align::Left, if s.running { t.text } else { t.dim })
        })
    }

    fn paint_settings(&self, p: &mut Page<Hit>) -> Result<()> {
        p.title("Settings")?;
        p.theme(Hit::Theme)?;
        p.setting(&settings::PAUSE, self.pause, Hit::Pause)?;
        p.setting(&settings::STAY_ON_TOP, self.on_top as u32, |_| Hit::OnTop)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_uses_the_most() {
        let all = [("a", 2.0), ("b", 5.0), ("a", 4.0), ("c", 1.0), ("d", 0.0), ("e", 0.5)];
        assert_eq!(most(all.into_iter()), [("a", 6.0), ("b", 5.0), ("c", 1.0)]);
        assert!(most([("a", 0.0)].into_iter()).is_empty());
    }

    #[test]
    fn scales() {
        for (seconds, words) in [
            (30.0, "30 s, 20 s, 10 s, now"),
            (60.0, "1 min, 45 s, 30 s, 15 s, now"),
            (240.0, "4 min, 3 min, 2 min, 1 min, now"),
        ] {
            let parts = parts(seconds);
            let all: Vec<_> = (0..=parts).map(|p| ago(seconds * (1.0 - p as f32 / parts as f32))).collect();
            assert_eq!(all.join(", "), words);
        }
        assert_eq!((Scale::Percent.label(0.75), Scale::Degrees.label(50.0)), ("75 %".into(), "50 °C".into()));
        let top = round_top([3e6, 9e5].into_iter(), 65_536.0);
        assert_eq!(Scale::Rate(top).label(top / 4.0), "1.0 MB/s");
    }
}
