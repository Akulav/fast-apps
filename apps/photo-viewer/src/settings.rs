//! The settings page. `draw` paints it and returns everything that can be pressed.

use fast_common::canvas::{Align, Image, rect};
use fast_common::page::{Page, Spot, TabItem};
use fast_common::theme::Choice;
use windows::core::Result;

use crate::decode::EXTENSIONS;
use crate::gpu::Canvas;
use crate::hdr::Screen;
use crate::shell::{EVERYDAY, Preferences};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tab {
    Viewing,
    Default,
    About,
}

const TABS: [(Tab, &str, &str); 3] = [
    (Tab::Viewing, "\u{E7B3}", "Viewing"),
    (Tab::Default, "\u{E8FB}", "Default app"),
    (Tab::About, "\u{EB52}", "About"),
];

impl Tab {
    /// The tab above (-1) or below (1).
    pub fn step(self, by: isize) -> Self {
        let at = TABS.iter().position(|t| t.0 == self).unwrap() as isize;
        TABS[(at + by).rem_euclid(TABS.len() as isize) as usize].0
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    /// Not in the settings, but on the page that is there before a picture is.
    Open,
    Tab(Tab),
    Close,
    Theme(Choice),
    Hdr,
    WheelZooms(bool),
    FullScreen,
    Black(bool),
    MakeDefault,
    Author,
    Project,
    Launcher,
}

pub struct State<'a> {
    pub tab: Tab,
    /// Under the mouse, or reached with Tab.
    pub hot: Option<Action>,
    pub preferences: Preferences,
    pub screen: Screen,
    pub not_default: &'a [&'a str],
    pub icon: Option<&'a Image>,
}

pub fn draw(canvas: &Canvas, state: &State) -> Result<Vec<Spot<Action>>> {
    let tabs =
        TABS.map(|(tab, symbol, name)| TabItem { symbol, name, open: state.tab == tab, action: Action::Tab(tab) });
    let mut page = Page::new(canvas, "Settings", &tabs, state.hot, 0.0, Action::Author)?;
    page.close(0.0, Action::Close)?;
    match state.tab {
        Tab::Viewing => viewing(&mut page, state)?,
        Tab::Default => default_app(&mut page, state)?,
        Tab::About => page.about(
            "Fast Photo Viewer",
            "Open a photo and see it",
            "image, zune-jpeg, heifer, jxl-oxide, resvg, moxcms, rayon, half and windows-rs. Each keeps its own licence.",
            state.icon,
            [Action::Author, Action::Project, Action::Launcher],
        )?,
    }
    Ok(page.spots)
}

fn viewing(page: &mut Page<Action>, state: &State) -> Result<()> {
    page.title("Viewing")?;
    let (chosen, screen) = (state.preferences, state.screen);
    let detail = match (chosen.hdr, screen.is_hdr()) {
        (true, true) => format!("On. This screen gets {:.1} times brighter than white.", screen.headroom),
        (true, false) => {
            "This screen isn’t in HDR mode, so bright parts are toned down to fit. Turn HDR on in Windows’ display settings if your screen has it."
                .into()
        }
        (false, _) => "Off. Bright parts are toned down to fit.".into(),
    };
    page.switch("HDR pictures", &detail, chosen.hdr, Action::Hdr)?;
    page.choice(
        "Mouse wheel",
        "With Ctrl it does the other one.",
        &[
            ("Zoom", chosen.wheel_zooms, Action::WheelZooms(true)),
            ("Next", !chosen.wheel_zooms, Action::WheelZooms(false)),
        ],
    )?;
    page.switch("Start in full screen", "Esc closes the app then.", chosen.full_screen, Action::FullScreen)?;
    page.theme(Action::Theme)?;
    page.choice(
        "Background",
        "What is around the picture.",
        &[("Theme", !chosen.black, Action::Black(false)), ("Black", chosen.black, Action::Black(true))],
    )
}

fn default_app(page: &mut Page<Action>, state: &State) -> Result<()> {
    page.title("Default app")?;
    let (c, d, t) = (page.canvas, page.canvas.dpi, page.canvas.theme);
    let missing = state.not_default;
    let left = EVERYDAY.iter().filter(|e| missing.contains(e)).count();
    let detail = if left == 0 {
        "Your everyday photos open with Fast Photo Viewer."
    } else {
        "Opens this app’s page in Windows. Click each type there and pick Fast Photo Viewer; it gets its tick here. Windows gives a button for all at once only to browsers."
    };
    let (top, width) = (page.y, page.right - page.left - 32.0 * d);
    let under = top + c.measure_height(detail, 13.0, width)? + 46.0 * d;
    let (mut x, mut y) = (page.left + 16.0 * d, under);
    let start = x;
    let mut chips = Vec::new();
    for extension in EVERYDAY {
        let width = c.measure(extension, 13.0, true)? + 40.0 * d;
        if x + width > page.right - 16.0 * d {
            (x, y) = (start, y + 36.0 * d);
        }
        chips.push((rect(x, y, x + width, y + 28.0 * d), *extension));
        x += width + 8.0 * d;
    }
    let buttons = y + 42.0 * d;
    let bottom = if left == 0 { y + 44.0 * d } else { buttons + 50.0 * d };
    c.round_box(rect(page.left, top, page.right, bottom), 12.0, t.surface, 1.0);
    c.text("Everyday photos", start, top + 13.0 * d, width, 14.0, true, t.text)?;
    c.text(detail, start, top + 35.0 * d, width, 13.0, false, t.dim)?;
    for (area, extension) in chips {
        let ours = !missing.contains(&extension);
        c.round_box(area, 14.0, t.raised, 1.0);
        let tick = rect(area.left + 6.0 * d, area.top, area.left + 26.0 * d, area.bottom);
        if ours {
            c.symbol("\u{E73E}", tick, 11.0, t.good)?;
        } else {
            c.circle(tick.left + 10.0 * d, (area.top + area.bottom) / 2.0, 3.0 * d, t.dim);
        }
        let ink = if ours { t.text } else { t.dim };
        c.line_in(
            extension,
            rect(area.left + 28.0 * d, area.top, area.right, area.bottom),
            13.0,
            true,
            Align::Left,
            ink,
        )?;
    }
    if left > 0 {
        page.button("Make default", start, buttons, true, Action::MakeDefault)?;
    }
    page.y = bottom + 8.0 * d;
    let (all, ours) = (EXTENSIONS.len(), EXTENSIONS.len() - missing.len());
    let list = [("Windows’ list", false, Action::MakeDefault)];
    let count = format!("{ours} of {all} open with this app.");
    page.card_buttons("All picture types", &count, if left == 0 { &list } else { &[] })?;
    Ok(())
}
