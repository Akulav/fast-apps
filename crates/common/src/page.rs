//! The settings pages, and the pieces they are made of. A page is painted from top to bottom and collects everything that
//! can be pressed while doing so: there is one layout, not two. `A` is what an app calls its actions.

use std::hash::{Hash, Hasher};

use windows::core::Result;

use crate::canvas::{Align, CARD, CONTROL, Canvas, Image, Rect, inset, inside, rect};
use crate::glow::Look;
use crate::search::{Status, UNKNOWN};
use crate::settings::Setting;
use crate::theme::{Choice, Tint};
use crate::window::TITLE;
use crate::{VERSION, service};

pub type Spot<A> = (Rect, A);

/// What is at a point. The last one painted is on top.
pub fn hit<A: Clone>(spots: &[Spot<A>], x: f32, y: f32) -> Option<A> {
    spots.iter().rev().find(|(r, _)| inside(r, x, y)).map(|s| s.1.clone())
}

/// Cuts the places of what was painted from `first` on to a box: rows of a list that stick out at its ends.
pub fn within<A>(spots: &mut Vec<Spot<A>>, first: usize, area: Rect) {
    let mut at = 0;
    spots.retain_mut(|(r, _)| {
        at += 1;
        if at > first {
            (r.top, r.bottom) = (r.top.max(area.top), r.bottom.min(area.bottom));
        }
        at <= first || r.bottom > r.top
    });
}

/// The next thing that can be pressed, for the Tab key.
pub fn next_spot<A: Clone + PartialEq>(spots: &[Spot<A>], hot: Option<&A>, back: bool) -> Option<A> {
    let count = spots.len().max(1);
    let at = spots.iter().position(|s| Some(&s.1) == hot);
    let next = at.map_or(0, |i| (i + if back { count - 1 } else { 1 }) % count);
    spots.get(next).map(|s| s.1.clone())
}

/// The edges of a page right of a side bar: in the middle of the room, and no wider than is good to read.
pub fn middle(canvas: &Canvas, side: f32, widest: f32) -> (f32, f32) {
    let d = canvas.dpi;
    let room = canvas.width - side - 56.0 * d;
    let width = room.min(widest * d);
    let left = (side + 28.0 * d + (room - width) / 2.0).round();
    (left, left + width)
}

/// What a window shows while nothing is open: the app's icon, what to do, and a button for it.
pub fn start<A: Clone + PartialEq>(
    c: &Canvas,
    spots: &mut Vec<Spot<A>>,
    icon: Option<&Image>,
    (title, words): (&str, &str),
    (button, open, hot): (&str, A, bool),
) -> Result<()> {
    let (d, t) = (c.dpi, c.theme);
    let (middle, across) = ((c.height / 2.0).round(), (c.width / 2.0).round());
    if let Some(icon) = icon.filter(|_| c.height > 420.0 * d) {
        let side = (84.0 * d).round();
        c.draw_image(
            icon,
            rect(across - side / 2.0, middle - 164.0 * d, across + side / 2.0, middle - 164.0 * d + side),
            1.0,
        );
    }
    c.message(rect(0.0, 0.0, c.width, c.height - 60.0 * d), title, words)?;
    let half = c.measure(button, 14.0, true)?.max(116.0 * d) / 2.0 + 22.0 * d;
    let area = rect(across - half, middle + 40.0 * d, across + half, middle + 78.0 * d);
    c.round_box(area, 10.0, t.accent, 1.0);
    c.round_box(area, 10.0, t.on_accent, 0.14 * c.fade("start", area, hot));
    c.line_in(button, area, 14.0, true, Align::Centre, t.on_accent)?;
    spots.push((area, open));
    Ok(())
}

const SIDE: &str = "side";
/// How wide the bar on the left is, at 96 dpi. A narrow window has only room for its symbols.
pub const WIDE: f32 = 208.0;
const SLIM: f32 = 64.0;
const NARROW: f32 = 640.0;

fn side(canvas: &Canvas) -> f32 {
    if canvas.width < NARROW * canvas.dpi { SLIM * canvas.dpi } else { WIDE * canvas.dpi }
}

/// A side bar: a card along the left edge, and the highlight that follows the mouse along its `side_item`s. They begin
/// 8 below its top and are 8 narrower on both sides.
pub fn side_bar(canvas: &Canvas, area: Rect) {
    canvas.card(area, CARD);
    let look = Look { rgb: canvas.theme.raised, alpha: 0.5, line: false, bouncy: false };
    canvas.glow(SIDE, (0.0, 0.0), look);
}

pub struct TabItem<'a, A> {
    pub symbol: &'a str,
    pub name: &'a str,
    pub open: bool,
    pub action: A,
}

pub struct Page<'a, A> {
    pub canvas: &'a Canvas,
    /// Under the mouse, or reached with Tab.
    pub hot: Option<A>,
    pub spots: Vec<Spot<A>>,
    /// The content's edges, and where the next row goes.
    pub left: f32,
    pub right: f32,
    pub y: f32,
}

impl<'a, A: Clone + PartialEq> Page<'a, A> {
    /// The whole window: a title and tabs on the left, and before the title the way back, if the page can be left. `top`
    /// is what a window without a title bar keeps free.
    pub fn new(
        canvas: &'a Canvas,
        title: &str,
        tabs: &[TabItem<A>],
        hot: Option<A>,
        top: f32,
        back: Option<A>,
        author: A,
    ) -> Result<Self> {
        let (d, t) = (canvas.dpi, &canvas.theme);
        // it may be opened over a picture
        canvas.fill(rect(0.0, 0.0, canvas.width, canvas.height), t.background, 1.0);
        canvas.backdrop();
        // the strip with the name; without a title bar of ours it is a part of the page
        let strip = if top > 0.0 { 0.0 } else { 4.0 * d };
        let top = strip + TITLE * d;
        let slim = canvas.width < NARROW * d;
        let side = side(canvas);
        let bar = rect(8.0 * d, top + 4.0 * d, side - 4.0 * d, canvas.height - 8.0 * d);
        side_bar(canvas, bar);
        let (left, right) = middle(canvas, side, 720.0);
        let mut p = Page { canvas, hot, spots: Vec::new(), left, right, y: top + 16.0 * d };

        let mut x = 20.0 * d;
        if let Some(back) = back {
            let area = rect(8.0 * d, strip + 3.0 * d, 42.0 * d, strip + 37.0 * d);
            canvas.round_box(area, CONTROL, t.raised, canvas.fade("back", area, p.is_hot(&back)));
            canvas.symbol("\u{E72B}", area, 14.0, t.text)?;
            p.spots.push((area, back));
            x = 52.0 * d;
        }
        let name = rect(x, strip, canvas.width - 150.0 * d, top);
        canvas.line_in(title, name, 13.0, true, Align::Left, t.text)?;
        let inner = |y: f32, high: f32| rect(bar.left + 8.0 * d, y, bar.right - 8.0 * d, y + high * d);
        for (i, tab) in tabs.iter().enumerate() {
            p.side_item(inner(bar.top + (8.0 + 42.0 * i as f32) * d, 38.0), tab)?;
        }
        let foot = inner(bar.bottom - 42.0 * d, 34.0);
        if p.is_hot(&author) {
            canvas.light(SIDE, (0.0, 0.0), foot, CONTROL);
        }
        if slim {
            canvas.line_in("♥", foot, 15.0, true, Align::Centre, t.heart)?;
        } else {
            p.signature(foot.left + 10.0 * d, foot.top + 8.0 * d, 13.0)?;
        }
        p.spots.push((foot, author));
        Ok(p)
    }

    fn d(&self) -> f32 {
        self.canvas.dpi
    }

    pub fn is_hot(&self, action: &A) -> bool {
        self.hot.as_ref() == Some(action)
    }

    /// A line of a side bar: a symbol and a name.
    pub fn side_item(&mut self, area: Rect, item: &TabItem<A>) -> Result<()> {
        let t = self.canvas.theme;
        self.side_item_in(area, item, if item.open { t.accent } else { t.dim })
    }

    /// The same with a symbol in a colour of its own.
    pub fn side_item_in(&mut self, area: Rect, item: &TabItem<A>, colour: u32) -> Result<()> {
        let (d, t, c) = (self.d(), self.canvas.theme, self.canvas);
        if self.is_hot(&item.action) {
            c.light(SIDE, (0.0, 0.0), area, CONTROL);
        }
        let open = c.fade("open", area, item.open);
        c.round_box(area, CONTROL, t.raised, 0.9 * open);
        let ink = if item.open { t.text } else { t.dim };
        let symbol = rect(area.left + 4.0 * d, area.top, area.left + 36.0 * d, area.bottom);
        c.symbol(item.symbol, symbol, 15.0, colour)?;
        let name = rect(area.left + 42.0 * d, area.top, area.right - 6.0 * d, area.bottom);
        if name.right > name.left {
            c.line_in(item.name, name, 14.0, item.open, Align::Left, ink)?;
        }
        self.spots.push((area, item.action.clone()));
        Ok(())
    }

    /// The same with a symbol on a small tile in a strong colour.
    pub fn side_badge(&mut self, area: Rect, item: &TabItem<A>, tint: Tint) -> Result<()> {
        let (d, t, c) = (self.d(), self.canvas.theme, self.canvas);
        if self.is_hot(&item.action) {
            c.light(SIDE, (0.0, 0.0), area, CONTROL);
        }
        let open = c.fade(("open", item.name), area, item.open);
        c.round_box(area, CONTROL, t.accent, 0.9 * open);
        let side = (22.0 * d).min(area.bottom - area.top - 4.0 * d).round();
        let (x, y) = ((area.left + 8.0 * d).round(), ((area.top + area.bottom - side) / 2.0).round());
        c.badge(item.symbol, rect(x, y, x + side, y + side), tint)?;
        let name = rect(x + side + 10.0 * d, area.top, area.right - 6.0 * d, area.bottom);
        c.line_in(item.name, name, 14.0, item.open, Align::Left, if item.open { t.on_accent } else { t.text })?;
        self.spots.push((area, item.action.clone()));
        Ok(())
    }

    /// "Made by Akulav" and a red heart.
    pub fn signature(&self, x: f32, y: f32, size: f32) -> Result<()> {
        let (words, t, d) = ("Made by Akulav", self.canvas.theme, self.d());
        self.canvas.text(words, x, y, 400.0 * d, size, true, t.text)?;
        let width = self.canvas.measure(words, size, true)?;
        self.canvas.text("♥", x + width + size * 0.4 * d, y, 60.0 * d, size, true, t.heart)?;
        Ok(())
    }

    /// Everything `draw` puts on the page moves with the mouse wheel if the window is too small for it. What was drawn
    /// before stays where it is. `which` says what is shown: another page begins at the top.
    pub fn scrolled(&mut self, which: impl Hash, draw: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        let mut hasher = std::hash::DefaultHasher::new();
        which.hash(&mut hasher);
        let (c, d, id) = (self.canvas, self.d(), hasher.finish());
        let (at, follow) = c.scrolled(id);
        let (top, fixed) = (self.y, self.spots.len());
        let room = rect(side(c), top - 8.0 * d, c.width, c.height);
        self.y -= at * d;
        let begin = self.y;
        c.clipped(room, || c.arriving(id, || draw(self)))?;
        let most = ((self.y - begin - (c.height - top)) / d).max(0.0);
        let mut to = at;
        let hot = self.spots[fixed..].iter().find(|s| self.is_hot(&s.1)).map(|s| s.0);
        if let Some(hot) = hot.filter(|_| follow) {
            if self.spots[fixed..].first().is_some_and(|s| self.is_hot(&s.1)) {
                to = 0.0; // with the title above it
            } else if hot.top < top {
                to -= (top - hot.top) / d;
            } else if hot.bottom > c.height - 8.0 * d {
                to += (hot.bottom - c.height) / d + 8.0;
            }
        }
        c.set_scrolled(id, (to != at).then_some(to), most);
        // what is scrolled away can still be reached with the keyboard, but not with the mouse
        for (area, _) in &mut self.spots[fixed..] {
            area.top = area.top.max(room.top);
        }
        if most > 0.0 {
            let long = c.height - top;
            let size = (long * long / (long + most * d)).max(28.0 * d);
            let y = top + (long - size) * at.min(most) / most;
            let line = rect(c.width - 8.0 * d, y, c.width - 4.5 * d, y + size - 4.0 * d);
            c.round_box(line, 1.75, c.theme.dim, 0.5);
        }
        Ok(())
    }

    pub fn title(&mut self, title: &str) -> Result<()> {
        let y = self.y - 4.0 * self.d();
        self.canvas.text(title, self.left, y, self.right - self.left, 20.0, true, self.canvas.theme.text)?;
        self.y += 38.0 * self.d();
        Ok(())
    }

    /// Tabs in a row, and as many rows as it takes.
    pub fn tabs(&mut self, tabs: &[(&str, bool, A)]) -> Result<()> {
        let (d, t, c) = (self.d(), self.canvas.theme, self.canvas);
        let (mut x, high) = (self.left, 32.0 * d);
        for (name, open, action) in tabs {
            let width = (c.measure(name, 13.0, true)? + 22.0 * d).round();
            if x + width > self.right + 1.0 && x > self.left {
                (x, self.y) = (self.left, self.y + high + 4.0 * d);
            }
            let area = rect(x, self.y, x + width, self.y + high);
            c.round_box(area, CONTROL, t.raised, 0.6 * c.fade(("tab", name), area, self.is_hot(action)));
            let shown = c.fade(("open tab", name), area, *open);
            c.round_box(area, CONTROL, t.raised, shown);
            c.chosen(area, CONTROL, shown);
            c.line_in(name, area, 13.0, true, Align::Centre, if *open { t.text } else { t.dim })?;
            self.spots.push((area, action.clone()));
            x = area.right + 4.0 * d;
        }
        self.y += high + 14.0 * d;
        Ok(())
    }

    /// A card with a title and an explanation; `room` is left free on the right. Returns the card.
    pub fn card(&mut self, title: &str, detail: &str, room: f32) -> Result<Rect> {
        let (d, t) = (self.d(), self.canvas.theme);
        let width = self.right - self.left - (32.0 + room) * d;
        // a long name, such as a folder's, takes more than one line
        let name = self.canvas.size_of(&self.canvas.layout(title, 14.0, true, width)?)?.1;
        let below = 35.0 * d + (name - 24.0 * d).max(0.0);
        let height = self.canvas.measure_height(detail, 13.0, width)? + below + 17.0 * d;
        let area = rect(self.left, self.y, self.right, self.y + height.round());
        self.canvas.card(area, CARD);
        self.canvas.text(title, self.left + 16.0 * d, self.y + 13.0 * d, width, 14.0, true, t.text)?;
        self.canvas.text(detail, self.left + 16.0 * d, self.y + below, width, 13.0, false, t.dim)?;
        self.y = area.bottom + 8.0 * d;
        Ok(area)
    }

    pub fn ring(&self, area: Rect, radius: f32, action: &A) {
        let shown = self.canvas.fade("ring", area, self.is_hot(action));
        if shown > 0.0 {
            let ring = inset(area, -3.0 * shown * self.d());
            self.canvas.ring(ring, radius + 3.0 * shown, self.canvas.theme.dim, shown);
        }
    }

    /// A card with a switch. The whole card can be pressed.
    pub fn switch(&mut self, title: &str, detail: &str, on: bool, action: A) -> Result<()> {
        let card = self.card(title, detail, 60.0)?;
        let (d, t) = (self.d(), self.canvas.theme);
        // all of it can be pressed, so all of it answers
        self.canvas.round_box(card, CARD, t.text, 0.035 * self.canvas.fade("card", card, self.is_hot(&action)));
        let y = (card.top + card.bottom) / 2.0;
        let area = rect(card.right - 60.0 * d, y - 12.0 * d, card.right - 16.0 * d, y + 12.0 * d);
        self.ring(area, 12.0, &action);
        let way = self.canvas.fade("switch", area, on);
        self.canvas.switch(area, way);
        self.spots.push((card, action));
        Ok(())
    }

    /// A card with a few choices next to each other.
    pub fn choice(&mut self, title: &str, detail: &str, choices: &[(&str, bool, A)]) -> Result<()> {
        let (d, t) = (self.d(), self.canvas.theme);
        let each = if choices.len() > 2 { 76.0 } else { 92.0 };
        let card = self.card(title, detail, each * choices.len() as f32 + 16.0)?;
        let y = (card.top + card.bottom) / 2.0;
        let right = card.right - 16.0 * d;
        let whole = rect(right - each * d * choices.len() as f32, y - 16.0 * d, right, y + 16.0 * d);
        self.canvas.round_box(whole, 10.0, t.raised, 1.0);
        for (i, (name, chosen, action)) in choices.iter().enumerate() {
            let left = whole.left + each * d * i as f32;
            let area = rect(left, whole.top, left + each * d, whole.bottom);
            self.canvas.chosen(inset(area, 2.0 * d), 8.0, self.canvas.fade("chosen", area, *chosen));
            self.ring(area, 10.0, action);
            if !chosen {
                let light = self.canvas.fade("choice", area, self.is_hot(action));
                self.canvas.round_box(inset(area, 2.0 * d), 8.0, t.text, 0.06 * light);
            }
            let ink = if *chosen { t.text } else { t.dim };
            self.canvas.line_in(name, area, 13.0, true, Align::Centre, ink)?;
            self.spots.push((area, action.clone()));
        }
        Ok(())
    }

    /// One of the settings that all apps have in one list. `action` gets what a click changes it to.
    pub fn setting(&mut self, setting: &Setting, now: u32, action: impl Fn(u32) -> A) -> Result<()> {
        if setting.choices.is_empty() {
            return self.switch(setting.title, setting.detail, now != 0, action((now == 0) as u32));
        }
        let choice = |c: &(&'static str, u32)| (c.0, c.1 == now, action(c.1));
        self.choice(setting.title, setting.detail, &setting.choices.iter().map(choice).collect::<Vec<_>>())
    }

    /// The light or dark card every app has.
    pub fn theme(&mut self, action: impl Fn(Choice) -> A) -> Result<()> {
        let now = Choice::load();
        let choice = |name, c| (name, now == c, action(c));
        self.choice(
            "Theme",
            "For all Fast Apps. System follows Windows.",
            &[choice("System", Choice::System), choice("Light", Choice::Light), choice("Dark", Choice::Dark)],
        )
    }

    pub fn button_width(&self, text: &str) -> Result<f32> {
        Ok(self.canvas.measure(text, 13.0, true)? + 36.0 * self.d())
    }

    /// Returns where the next button goes.
    pub fn button(&mut self, text: &str, left: f32, top: f32, accent: bool, action: A) -> Result<f32> {
        self.button_of(self.button_width(text)?, text, left, top, accent, action)
    }

    /// A button as wide as others in its column.
    pub fn button_of(&mut self, width: f32, text: &str, left: f32, top: f32, accent: bool, action: A) -> Result<f32> {
        let (d, t) = (self.d(), self.canvas.theme);
        let area = rect(left, top, left + width, top + 34.0 * d);
        self.ring(area, 10.0, &action);
        self.canvas.round_box(area, 10.0, if accent { t.accent } else { t.raised }, 1.0);
        // and it gets a little lighter, or darker in the light theme
        let light = self.canvas.fade("button", area, self.is_hot(&action));
        self.canvas.round_box(area, 10.0, if accent { t.on_accent } else { t.text }, 0.09 * light);
        self.canvas.line_in(text, area, 13.0, true, Align::Centre, if accent { t.on_accent } else { t.text })?;
        self.spots.push((area, action));
        Ok(area.right + 10.0 * d)
    }

    /// A card with buttons at its right edge, the first one leftmost.
    pub fn card_buttons(&mut self, title: &str, detail: &str, buttons: &[(&str, bool, A)]) -> Result<Rect> {
        let d = self.d();
        let mut width = 0.0;
        for b in buttons {
            width += self.button_width(b.0)? + 10.0 * d;
        }
        let card = self.card(title, detail, width / d)?;
        let (mut x, top) = (card.right - width - 6.0 * d, (card.top + card.bottom) / 2.0 - 17.0 * d);
        for (text, accent, action) in buttons {
            x = self.button(text, x, top, *accent, action.clone())?;
        }
        Ok(card)
    }

    /// A thin bar that is filled up to a part between 0 and 1.
    pub fn bar(&self, area: Rect, part: f32, rgb: u32) {
        let radius = (area.bottom - area.top) / 2.0 / self.d();
        self.canvas.round_box(area, radius, self.canvas.theme.raised, 1.0);
        let filled =
            rect(area.left, area.top, area.left + (area.right - area.left) * part.clamp(0.0, 1.0), area.bottom);
        if filled.right > filled.left {
            self.canvas.round_box(filled, radius, rgb, 1.0);
        }
    }

    /// The search service: what it does, and the buttons to turn it on, off and to remove it.
    pub fn service(&mut self, state: &service::State, busy: bool, action: impl Fn(service::Job) -> A) -> Result<()> {
        use service::{Job, State};
        let b = |name, accent, job| (name, accent, action(job));
        let (detail, buttons) = match state {
            _ if busy => ("One moment…".to_string(), vec![]),
            State::Missing => (
                "Not installed. The service keeps the names, sizes and dates of all files in memory, so every search \
                 answers while you type. Windows’ own index is turned off meanwhile; Remove turns it on again. Windows asks \
                 for your permission once."
                    .into(),
                vec![b("Turn on", true, Job::Install)],
            ),
            State::Stopped => (
                "Stopped. It uses nothing now and stays off until you start it or restart Windows.".into(),
                vec![b("Start", true, Job::Start), b("Remove", false, Job::Remove)],
            ),
            State::Working => ("Starting or stopping…".into(), vec![]),
            State::Running(status) => {
                (status.describe(), vec![b("Stop", false, Job::Stop), b("Remove", false, Job::Remove)])
            }
        };
        self.card_buttons("Instant search", &detail, &buttons)?;
        if let State::Running(status) = state
            && !status.reading.is_empty()
            && !busy
        {
            self.reading(status)?;
        }
        if let State::Running(status) = state
            && service::is_old(status)
            && !busy
        {
            let detail = format!(
                "The service is version {}, and the apps need a newer one. Windows asks for your permission.",
                status.version
            );
            self.card_buttons("Update the service", &detail, &[b("Update", true, Job::Install)])?;
        }
        Ok(())
    }

    /// A bar for each drive that is still being read.
    fn reading(&mut self, status: &Status) -> Result<()> {
        let (d, t, c) = (self.d(), self.canvas.theme, self.canvas);
        let count = status.reading.len() as f32;
        let area = rect(self.left, self.y, self.right, self.y + (44.0 + count * 26.0) * d);
        c.card(area, CARD);
        c.text("Reading your drives", area.left + 16.0 * d, area.top + 13.0 * d, area.right, 14.0, true, t.text)?;
        let mut y = area.top + 36.0 * d;
        for (i, drive) in status.reading.iter().enumerate() {
            let line = rect(area.left + 16.0 * d, y, area.right - 16.0 * d, y + 26.0 * d);
            c.line_in(drive, line, 13.0, false, Align::Left, t.dim)?;
            let middle = (line.top + line.bottom) / 2.0;
            let bar = rect(line.left + 36.0 * d, middle - 3.0 * d, line.right - 52.0 * d, middle + 3.0 * d);
            // a service from before 2.1 doesn't say how far it is
            let part = status.progress.get(i).filter(|p| **p != UNKNOWN);
            self.bar(bar, part.map_or(0.0, |p| *p as f32 / 100.0), t.accent);
            let words = part.map_or("…".into(), |p| format!("{p} %"));
            c.line_in(&words, line, 13.0, false, Align::Right, t.dim)?;
            y = line.bottom;
        }
        self.y = area.bottom + 8.0 * d;
        Ok(())
    }

    /// The last tab of every app's settings. `actions`: Akulav on GitHub, the project's page, the launcher.
    pub fn about(&mut self, name: &str, what: &str, thanks: &str, icon: Option<&Image>, actions: [A; 3]) -> Result<()> {
        let (d, t, c) = (self.d(), self.canvas.theme, self.canvas);
        let (left, width, top) = (self.left, self.right - self.left, self.y + 12.0 * d);
        if let Some(icon) = icon {
            c.draw_image(icon, rect(left, top, left + 88.0 * d, top + 88.0 * d), 1.0);
        }
        let x = left + 108.0 * d;
        c.text(name, x, top + 4.0 * d, width, 24.0, true, t.text)?;
        c.text(&format!("Version {VERSION}, part of Fast Apps"), x, top + 38.0 * d, width, 14.0, false, t.dim)?;
        self.signature(x, top + 60.0 * d, 16.0)?;
        self.y = top + 112.0 * d;
        self.card(what, "No ads, no telemetry, no account. Written in Rust, drawn by your graphics card.", 0.0)?;
        self.card("Thanks to", thanks, 0.0)?;
        let y = self.y + 8.0 * d;
        let [author, project, launcher] = actions;
        let next = self.button("Akulav on GitHub", left, y, true, author)?;
        let next = self.button("Project page", next, y, false, project)?;
        self.button("Updates and other apps", next, y, false, launcher)?;
        c.text("© 2026 Akulav. Source-available.", left, y + 48.0 * d, width, 12.0, false, t.dim)?;
        Ok(())
    }
}
