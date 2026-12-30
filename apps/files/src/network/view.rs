//! Draws the steps.

use std::path::PathBuf;

use fast_common::canvas::{Align, Canvas, Rect, rect};
use fast_common::page::{Page, TabItem};
use fast_common::window::TITLE;
use windows::core::Result;

use super::share::Shared;
use super::{Focus, Hit, Network, Platform, Tab, own_name};

type Paper<'a> = Page<'a, Hit>;

/// How to connect from a system: its steps, and the address in its way of writing.
struct Way {
    steps: Vec<String>,
    address: String,
}

fn way(platform: Platform, pc: &str, address: Option<&str>, share: &str) -> Way {
    // a number always works; a name only where the router or the system knows it
    let host = address.unwrap_or(pc);
    let linked = share.replace(' ', "%20").replace('#', "%23");
    let (steps, address): (&[&str], String) = match platform {
        Platform::Apple => (
            &[
                "Be in the same Wi-Fi as this PC, and open the Files app.",
                "Tap ••• at the top right, then “Connect to Server”.",
                "Type the address below and tap Connect.",
                "Choose “Registered User”, then type the name and the password. The folder stays in the list on the left.",
            ],
            format!("smb://{host}/{linked}"),
        ),
        Platform::Mac => (
            &[
                "In the Finder, press ⌘K, or choose Go > Connect to Server.",
                "Type the address below and click Connect.",
                "Choose “Registered User”, then type the name and the password.",
                "To have it again after a restart, drag it into System Settings > General > Login Items.",
            ],
            format!("smb://{host}/{linked}"),
        ),
        Platform::Windows => (
            &[
                "Open Fast Files there and choose “Network”, or press Win+R.",
                "Type the address below.",
                "Type the name and the password. Tick “Remember” to be asked only once.",
            ],
            format!(r"\\{host}\{share}"),
        ),
        Platform::Android => (
            &[
                "Open a file manager that knows SMB. Many phones have one, the Play Store has more.",
                "Look for “Network”, “Remote” or “SMB”, and add a new place.",
                "Type the address below. If it asks for host and folder one by one: they are its two parts.",
                "Type the name and the password.",
            ],
            format!("smb://{host}/{linked}"),
        ),
        Platform::Linux => (
            &[
                "In the file manager, press Ctrl+L and type the address below. It asks for the name and the password.",
                "Or in a terminal, with cifs-utils installed, copy the command below.",
            ],
            format!("smb://{host}/{linked}"),
        ),
    };
    Way { steps: steps.iter().map(|s| s.to_string()).collect(), address }
}

/// For a terminal on Linux. Quoted, so that nothing in a name is a command.
fn mount(host: &str, share: &str, user: &str) -> String {
    let quoted = |text: String| format!("'{}'", text.replace('\'', r"'\''"));
    let from = quoted(format!("//{host}/{share}"));
    let who = quoted(format!("username={user}"));
    format!("sudo mkdir -p /mnt/shared && sudo mount -t cifs {from} /mnt/shared -o {who},uid=$(id -u)")
}

impl Network {
    pub fn paint(&mut self, c: &Canvas) -> Result<()> {
        let tabs = [
            (Tab::Connect, "\u{E8CE}", "Connect"),
            (Tab::Share, "\u{E72D}", "Share a folder"),
            (Tab::Now, "\u{E968}", "Overview"),
        ];
        let tabs =
            tabs.map(|(tab, symbol, name)| TabItem { symbol, name, open: tab == self.tab, action: Hit::Tab(tab) });
        let hot = self.hot.clone();
        let mut p = Page::new(c, "Network", &tabs, hot, TITLE * c.dpi, Some(Hit::Close), Hit::Author)?;
        let which = (self.tab as u32, self.connecting.step, self.sharing.step);
        p.scrolled(which, |p| match (self.tab, self.connecting.step, self.sharing.step) {
            (Tab::Connect, 0, _) => self.which_server(p),
            (Tab::Connect, 1, _) => self.who_are_you(p),
            (Tab::Connect, 2, _) => self.which_folder(p),
            (Tab::Connect, ..) => self.connected(p),
            (Tab::Share, _, 0) => self.what_to_share(p),
            (Tab::Share, _, 1) => self.for_whom(p),
            (Tab::Share, ..) => self.how_to_connect(p),
            (Tab::Now, ..) => self.what_there_is(p),
        })?;
        self.spots = p.spots;
        Ok(())
    }

    /// The title of a step, with the dots that say how far it is.
    fn head(&self, p: &mut Paper, step: usize, of: usize, title: &str, words: &str) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        for i in 0..of {
            let x = p.left + i as f32 * 30.0 * d;
            let bar = rect(x, p.y, x + 24.0 * d, p.y + 4.0 * d);
            c.round_box(bar, 2.0, if i <= step { t.accent } else { t.raised }, 1.0);
        }
        p.y += 18.0 * d;
        let wide = p.right - p.left;
        p.y += c.text(title, p.left, p.y, wide, 24.0, true, t.text)? + 6.0 * d;
        if !words.is_empty() {
            p.y += c.text(words, p.left, p.y, wide, 14.0, false, t.dim)?;
        }
        p.y += 18.0 * d;
        Ok(())
    }

    /// A field with its name above it. `button` stands in its right end.
    fn field_box(
        &self,
        p: &mut Paper,
        label: &str,
        focus: Focus,
        hint: &str,
        button: Option<(&str, Hit)>,
    ) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        c.text(label, p.left, p.y, p.right - p.left, 13.0, true, t.text)?;
        p.y += 22.0 * d;
        let area = rect(p.left, p.y, p.right, p.y + 40.0 * d);
        let focused = self.focus == Some(focus);
        c.round_box(area, 10.0, t.surface, 1.0);
        c.ring(area, 10.0, if focused { t.accent } else { t.line }, 1.0);
        let field = match (self.tab, focus) {
            (Tab::Connect, Focus::User) => &self.connecting.user,
            (Tab::Connect, Focus::Password) => &self.connecting.password,
            (Tab::Connect, Focus::Name) => &self.connecting.folder,
            (_, Focus::User) => &self.sharing.user,
            (_, Focus::Password) => &self.sharing.password,
            (_, Focus::Name) => &self.sharing.name,
            (_, Focus::Address) => &self.connecting.address,
        };
        p.spots.push((area, Hit::Field(focus)));
        let mut end = area.right - 14.0 * d;
        if let Some((symbol, hit)) = button {
            let button = rect(area.right - 36.0 * d, area.top + 5.0 * d, area.right - 5.0 * d, area.bottom - 5.0 * d);
            c.round_box(button, 7.0, t.raised, c.fade("in field", button, p.is_hot(&hit)));
            c.symbol(symbol, button, 14.0, t.dim)?;
            p.spots.push((button, hit));
            end = button.left - 6.0 * d;
        }
        field.draw(c, rect(area.left + 14.0 * d, area.top, end, area.bottom), 15.0, focused, hint)?;
        p.y = area.bottom + 14.0 * d;
        Ok(())
    }

    /// What is wrong, and the buttons at the bottom of a step.
    fn foot(&self, p: &mut Paper, next: &str, back: bool) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        if !self.wrong.is_empty() {
            p.y += c.text(&self.wrong, p.left, p.y, p.right - p.left, 13.0, true, t.bad)? + 12.0 * d;
        }
        let y = (p.y + 4.0 * d).round();
        if self.busy {
            let words = if self.tab == Tab::Share {
                "One moment. Windows may ask for your permission…"
            } else {
                "One moment…"
            };
            let area = rect(p.left, y, p.right, y + 34.0 * d);
            return c.line_in(words, area, 14.0, false, Align::Left, t.dim);
        }
        let x = if back { p.button("Back", p.left, y, false, Hit::Back)? } else { p.left };
        p.button(next, x, y, true, Hit::Next).map(drop)
    }

    /// Lines to choose from, on one card.
    fn rows(&self, p: &mut Paper, rows: &[(&str, &str, bool, Hit)], most: usize) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let high = 42.0 * d;
        let shown = rows.len().min(most);
        c.round_box(rect(p.left, p.y, p.right, p.y + shown as f32 * high + 8.0 * d), 12.0, t.surface, 1.0);
        p.y += 4.0 * d;
        for (symbol, name, chosen, hit) in rows.iter().take(shown) {
            let row = rect(p.left + 4.0 * d, p.y, p.right - 4.0 * d, p.y + high);
            c.round_box(row, 9.0, t.raised, c.fade(("row", name), row, p.is_hot(hit)));
            if *chosen {
                c.round_box(row, 9.0, t.accent, 0.2);
                let tick = rect(row.right - 40.0 * d, row.top, row.right - 10.0 * d, row.bottom);
                c.symbol("\u{E73E}", tick, 14.0, t.accent)?;
            }
            c.symbol(symbol, rect(row.left + 6.0 * d, row.top, row.left + 40.0 * d, row.bottom), 16.0, t.accent)?;
            let words = rect(row.left + 48.0 * d, row.top, row.right - 44.0 * d, row.bottom);
            c.line_in(name, words, 14.0, true, Align::Left, t.text)?;
            p.spots.push((row, hit.clone()));
            p.y += high;
        }
        p.y += 18.0 * d;
        Ok(())
    }

    // ---- connecting ----

    fn which_server(&self, p: &mut Paper) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        self.head(p, 0, 3, "Connect to a PC or NAS", "Its folders then look like a drive of this PC.")?;
        self.field_box(p, "Name or address", Focus::Address, "nas, or 192.168.1.20", None)?;
        self.foot(p, "Continue", false)?;
        p.y += 62.0 * d;
        c.text("In your network", p.left, p.y, p.right - p.left, 13.0, true, t.text)?;
        p.y += 24.0 * d;
        match &self.connecting.found {
            Some(found) if !found.is_empty() => {
                let row = |f: &'_ String| ("\u{E7F4}", f.clone(), Hit::Server(f.clone()));
                let rows: Vec<_> = found.iter().map(row).collect();
                let rows: Vec<_> = rows.iter().map(|r| (r.0, &*r.1, false, r.2.clone())).collect();
                self.rows(p, &rows, rows.len())
            }
            Some(_) => {
                let words = "Windows sees no other PC. That is common: type the name or address above.";
                c.text(words, p.left, p.y, p.right - p.left, 13.0, false, t.dim).map(drop)
            }
            None => c.text("Looking around…", p.left, p.y, p.right - p.left, 13.0, false, t.dim).map(drop),
        }
    }

    fn who_are_you(&self, p: &mut Paper) -> Result<()> {
        let c = &self.connecting;
        let words = "The user name and password you have there, not those of this PC.";
        self.head(p, 1, 3, &format!("Sign in to {}", c.server), words)?;
        let choices = [("With name", !c.guest, Hit::Guest(false)), ("As a guest", c.guest, Hit::Guest(true))];
        p.choice("Who are you there?", "Guests need no password, but most don’t let them in.", &choices)?;
        p.y += 10.0 * p.canvas.dpi;
        if !c.guest {
            self.field_box(p, "User name", Focus::User, "", None)?;
            self.field_box(p, "Password", Focus::Password, "", Some(self.eye()))?;
        }
        self.foot(p, "Sign in", true)
    }

    fn eye(&self) -> (&'static str, Hit) {
        (if self.shown { "\u{ED1A}" } else { "\u{E7B3}" }, Hit::ShowPassword)
    }

    fn which_folder(&self, p: &mut Paper) -> Result<()> {
        let c = &self.connecting;
        self.head(p, 2, 3, &format!("Which folder of {}?", c.server), "")?;
        if c.folders.is_empty() {
            self.field_box(p, "Name of the folder", Focus::Name, "It doesn’t say which there are", None)?;
        } else {
            let chosen = c.folder.text();
            let row = |f: &String| ("\u{E8B7}", f.clone(), f.eq_ignore_ascii_case(&chosen), Hit::Folder(f.clone()));
            let rows: Vec<_> = c.folders.iter().map(row).collect();
            let rows: Vec<_> = rows.iter().map(|r| (r.0, &*r.1, r.2, r.3.clone())).collect();
            // the chosen one is always there
            let at = rows.iter().position(|r| r.2).unwrap_or(0);
            let room = ((p.canvas.height - p.y) / p.canvas.dpi - 270.0).max(84.0) as usize / 42;
            self.rows(p, &rows[(at + 1).saturating_sub(room)..], room)?;
            if rows.len() > room {
                let (c, t) = (p.canvas, p.canvas.theme);
                let words = format!("{} folders: the mouse wheel and ↑ ↓ go through them.", rows.len());
                p.y -= 8.0 * c.dpi;
                p.y += c.text(&words, p.left, p.y, p.right - p.left, 12.0, false, t.dim)? + 12.0 * c.dpi;
            }
        }
        let letter = format!("{}:", c.letter);
        p.card_buttons(
            "Drive letter",
            "Under this letter it appears next to your disks.",
            &[(&letter, false, Hit::Letters)],
        )?;
        let words = "After a restart too. Windows keeps the password for that, in its own safe.";
        p.switch("Always connect", words, c.again, Hit::Again)?;
        p.y += 10.0 * p.canvas.dpi;
        self.foot(p, "Add the drive", true)
    }

    fn connected(&self, p: &mut Paper) -> Result<()> {
        let c = &self.connecting;
        let words =
            format!("It is drive {}: now, next to your disks in Fast Files and in every other program.", c.letter);
        self.head(p, 3, 3, &format!("{} is connected", c.folder.text()), &words)?;
        let x = p.button("Open it", p.left, p.y, true, Hit::Open(PathBuf::from(format!("{}:\\", c.letter))))?;
        p.button("Connect another", x, p.y, false, Hit::Anew).map(drop)
    }

    // ---- sharing ----

    fn what_to_share(&self, p: &mut Paper) -> Result<()> {
        let s = &self.sharing;
        let words = "Phones, Macs and other PCs in your network can then open it. It stays on this PC, and nobody on the \
                     internet sees it.";
        self.head(p, 0, 2, "Share a folder", words)?;
        let folder =
            s.folder.as_ref().map_or("None yet. You can also drop one here.".into(), |f| f.display().to_string());
        let button = if s.folder.is_some() { "Choose another" } else { "Choose a folder" };
        p.card_buttons("Folder", &folder, &[(button, s.folder.is_none(), Hit::Choose)])?;
        if s.folder.is_none() {
            if !self.wrong.is_empty() {
                let (c, t) = (p.canvas, p.canvas.theme);
                c.text(&self.wrong, p.left, p.y + 8.0 * c.dpi, p.right - p.left, 13.0, true, t.bad)?;
            }
            return Ok(());
        }
        p.y += 10.0 * p.canvas.dpi;
        self.field_box(p, "Name the others see", Focus::Name, "", None)?;
        let choices = [("Look", !s.write, Hit::Write(false)), ("Change", s.write, Hit::Write(true))];
        let words = "Look: open and copy files. Change: also add, rename and delete them.";
        p.choice("What may they do?", words, &choices)?;
        p.y += 10.0 * p.canvas.dpi;
        self.foot(p, "Continue", false)
    }

    fn for_whom(&self, p: &mut Paper) -> Result<()> {
        let s = &self.sharing;
        self.head(p, 1, 2, "Who may open it?", "Everybody who knows this name and password, and nobody else.")?;
        let choices = [("A new name", !s.own, Hit::Own(false)), ("My account", s.own, Hit::Own(true))];
        let words = if s.own {
            "The name and password you sign in to this PC with. A PIN doesn’t work, and an empty password doesn’t either."
        } else {
            "Only for sharing. Nobody can sign in to this PC with it, and it goes when you stop sharing."
        };
        p.choice("Name and password", words, &choices)?;
        p.y += 10.0 * p.canvas.dpi;
        if s.own {
            p.card("Your user name", &own_name(), 0.0)?;
            p.y += 10.0 * p.canvas.dpi;
        } else {
            self.field_box(p, "User name", Focus::User, "", None)?;
            self.field_box(p, "Password", Focus::Password, "At least 8 characters", Some(self.eye()))?;
            let before = p.y;
            p.button("Make one for me", p.left, before - 4.0 * p.canvas.dpi, false, Hit::NewPassword)?;
            p.y = before + 44.0 * p.canvas.dpi;
            let same = |o: &&Shared| o.ours && o.user.eq_ignore_ascii_case(&s.user.text());
            if let Some(other) = self.shares.iter().find(same) {
                let (c, t) = (p.canvas, p.canvas.theme);
                let words = format!(
                    "{} is for this user as well. The password you type here is then the one for both.",
                    other.name
                );
                p.y += c.text(&words, p.left, p.y, p.right - p.left, 13.0, false, t.dim)? + 12.0 * c.dpi;
            }
        }
        if s.public {
            let words = "Windows takes your network for a public one and hides this PC in it. Turn this on if it is your own, \
                         or the others won’t find the folder. Never in a café or a hotel.";
            p.switch("This is my home network", words, s.home, Hit::Home)?;
            p.y += 10.0 * p.canvas.dpi;
        }
        if s.off {
            let words = "Sharing is turned off in this Windows. “Share it” turns it on, and it goes off again when you stop \
                         sharing your last folder.";
            let (c, t) = (p.canvas, p.canvas.theme);
            p.y += c.text(words, p.left, p.y, p.right - p.left, 13.0, false, t.dim)? + 12.0 * c.dpi;
        }
        self.foot(p, "Share it", true)
    }

    fn how_to_connect(&self, p: &mut Paper) -> Result<()> {
        let Some(shared) = self.sharing.done.clone() else { return Ok(()) };
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let words = "Choose what you want to open it with. This PC must be on, and both in the same network.";
        self.head(p, 2, 2, &format!("{} is shared", shared.name), words)?;
        let all = [
            (Platform::Apple, "iPhone, iPad"),
            (Platform::Mac, "Mac"),
            (Platform::Windows, "Windows"),
            (Platform::Android, "Android"),
            (Platform::Linux, "Linux"),
        ];
        let gap = 6.0 * d;
        let wide = (p.right - p.left - gap * 4.0) / 5.0;
        for (i, (platform, name)) in all.iter().enumerate() {
            let name = if wide < 96.0 * d { name.split(',').next().unwrap_or(name) } else { name };
            let x = p.left + i as f32 * (wide + gap);
            let area = rect(x, p.y, x + wide, p.y + 36.0 * d);
            let (on, hit) = (*platform == self.platform, Hit::Platform(*platform));
            c.round_box(area, 10.0, if on { t.accent } else { t.raised }, 1.0);
            c.round_box(area, 10.0, t.text, 0.09 * c.fade("platform", area, p.is_hot(&hit) && !on));
            c.line_in(name, area, 13.0, true, Align::Centre, if on { t.on_accent } else { t.text })?;
            p.spots.push((area, hit));
        }
        p.y += 50.0 * d;
        let way = way(self.platform, &self.name, self.address.as_deref(), &shared.name);
        for (i, step) in way.steps.iter().enumerate() {
            let circle = rect(p.left, p.y, p.left + 22.0 * d, p.y + 22.0 * d);
            c.round_box(circle, 11.0, t.accent, 0.2);
            c.line_in(&(i + 1).to_string(), circle, 12.0, true, Align::Centre, t.accent)?;
            let left = p.left + 34.0 * d;
            let high = c.text(step, left, p.y + 1.0 * d, p.right - left, 14.0, false, t.text)?;
            p.y += high.max(20.0 * d) + 9.0 * d;
        }
        p.y += 6.0 * d;
        self.copied(p, "Address", &way.address, &way.address)?;
        self.copied(p, "User name", &shared.user, &shared.user)?;
        let password = self.sharing.password.text();
        if !shared.ours {
            self.plain(p, "Password", "the one of your account on this PC")?;
        } else if password.is_empty() {
            self.plain(p, "Password", "only you know it: Fast Files doesn’t keep it")?;
        } else {
            let shown = if self.shown { password.clone() } else { "•".repeat(password.chars().count()) };
            self.copied(p, "Password", &shown, &password)?;
        }
        if self.platform == Platform::Linux {
            let host = self.address.as_deref().unwrap_or(&self.name);
            let command = mount(host, &shared.name, &shared.user);
            self.copied(p, "Command", &command, &command)?;
        }
        p.y += 6.0 * d;
        let y = p.y;
        let x = p.button("Share another folder", p.left, y, false, Hit::Anew)?;
        if !password.is_empty() && shared.ours {
            p.button(
                if self.shown { "Hide the password" } else { "Show the password" },
                x,
                y,
                false,
                Hit::ShowPassword,
            )?;
        }
        if self.address.is_some() {
            let words = format!(
                "If it stops working one day, your router gave this PC another number: look here again, or use {} in place of it.",
                self.name
            );
            c.text(&words, p.left, y + 46.0 * d, p.right - p.left, 12.0, false, t.dim)?;
        }
        Ok(())
    }

    fn line_of(&self, p: &Paper, label: &str, words: &str, right: f32) -> Result<Rect> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let area = rect(p.left, p.y, p.right, p.y + 38.0 * d);
        c.round_box(area, 10.0, t.surface, 1.0);
        c.line_in(
            label,
            rect(area.left + 14.0 * d, area.top, area.left + 100.0 * d, area.bottom),
            12.0,
            false,
            Align::Left,
            t.dim,
        )?;
        let value = rect(area.left + 104.0 * d, area.top, area.right - right, area.bottom);
        c.line_in(words, value, 14.0, true, Align::Left, t.text)?;
        Ok(area)
    }

    fn plain(&self, p: &mut Paper, label: &str, words: &str) -> Result<()> {
        self.line_of(p, label, words, 10.0 * p.canvas.dpi)?;
        p.y += 44.0 * p.canvas.dpi;
        Ok(())
    }

    /// A line with something to copy.
    fn copied(&self, p: &mut Paper, label: &str, shown: &str, text: &str) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let area = self.line_of(p, label, shown, 84.0 * d)?;
        let (button, hit) = (
            rect(area.right - 76.0 * d, area.top + 5.0 * d, area.right - 6.0 * d, area.bottom - 5.0 * d),
            Hit::Copy(text.into()),
        );
        c.round_box(button, 7.0, t.raised, 0.7 + 0.3 * c.fade("copy", button, p.is_hot(&hit)));
        c.line_in("Copy", button, 12.0, true, Align::Centre, t.text)?;
        p.spots.push((button, hit));
        p.y += 44.0 * d;
        Ok(())
    }

    // ---- what there is ----

    fn what_there_is(&self, p: &mut Paper) -> Result<()> {
        let (c, d, t) = (p.canvas, p.canvas.dpi, p.canvas.theme);
        let title = |p: &mut Paper, words: &str| -> Result<()> {
            c.text(words, p.left, p.y, p.right - p.left, 16.0, true, t.text)?;
            p.y += 30.0 * d;
            Ok(())
        };
        if !self.wrong.is_empty() {
            p.y += c.text(&self.wrong, p.left, p.y, p.right - p.left, 13.0, true, t.bad)? + 12.0 * d;
        }
        title(p, "Folders you share")?;
        if self.shares.is_empty() {
            p.card("None", "Nobody in your network can open a folder of this PC because of Fast Files.", 0.0)?;
        }
        for shared in &self.shares {
            let words = format!("{}, for {}", shared.folder.display(), shared.user);
            let buttons = if self.busy {
                vec![]
            } else {
                let how: Shared = shared.clone();
                vec![("How to connect", true, Hit::How(how)), ("Stop sharing", false, Hit::Stop(shared.clone()))]
            };
            p.card_buttons(&shared.name, &words, &buttons)?;
        }
        p.y += 14.0 * d;
        title(p, "Folders of others")?;
        if self.connections.is_empty() {
            p.card("None", "What you connect to appears here and next to your disks.", 0.0)?;
        }
        for (letter, remote) in &self.connections {
            let buttons = if self.busy {
                vec![]
            } else {
                let open = Hit::Open(PathBuf::from(format!("{letter}:\\")));
                vec![("Open", true, open), ("Disconnect", false, Hit::Disconnect(*letter))]
            };
            p.card_buttons(&format!("Drive {letter}:"), remote, &buttons)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_system() {
        let to = |p| way(p, "DESK", Some("192.168.1.5"), "My films").address;
        assert_eq!(to(Platform::Apple), "smb://192.168.1.5/My%20films");
        assert_eq!(to(Platform::Windows), r"\\192.168.1.5\My films");
        assert_eq!(way(Platform::Mac, "DESK", None, "Films").address, "smb://DESK/Films");
        let command = mount("192.168.1.5", "It's", "ana");
        assert!(command.contains(r"'//192.168.1.5/It'\''s'") && command.contains("'username=ana',uid"), "{command}");
    }
}
