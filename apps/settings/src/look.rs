//! What stands for a page: a symbol in a colour of its own, and where it belongs.

use fast_common::theme::Tint::{self, *};

use crate::catalog::{Entry, Opens};

pub type Badge = (&'static str, Tint);

/// The pages of Windows' settings in groups, as there are far too many for one list.
pub const TOPICS: [&str; 13] = [
    "Screen and sound",
    "Look",
    "Network",
    "Devices",
    "Apps",
    "Accounts and signing in",
    "Time, language and writing",
    "Games",
    "Accessibility",
    "Privacy",
    "Updates and repair",
    "Security",
    "Power and storage",
];
pub const REST: usize = TOPICS.len();
/// What is left: Windows and the PC itself.
pub const SYSTEM: &str = "Windows and this PC";

/// A word in the name of a page or in what Windows calls it, its symbol and its topic. The first that fits counts.
const PAGES: &[(&str, &str, Tint, usize)] = &[
    // the words that say most come first
    ("manage cameras", "\u{E722}", Green, 3),
    ("startup apps", "\u{E945}", Orange, 4),
    ("phone and modem", "\u{E717}", Grey, 2),
    ("keyboard language", "\u{E92E}", Violet, 6),
    ("taskbar", "\u{E90E}", Blue, 1),
    ("location", "\u{E81D}", Blue, 9),
    ("camera", "\u{E722}", Green, 9),
    ("microphone", "\u{E720}", Orange, 9),
    ("call history", "\u{E81C}", Green, 9),
    ("phone calls", "\u{E717}", Green, 9),
    ("messaging", "\u{E8BD}", Green, 9),
    ("contacts", "\u{E77B}", Grey, 9),
    ("calendar", "\u{E787}", Red, 9),
    ("email privacy", "\u{E715}", Blue, 9),
    ("activity history", "\u{E81C}", Violet, 9),
    ("pictures library", "\u{E8B9}", Pink, 9),
    ("videos library", "\u{E714}", Violet, 9),
    ("music library", "\u{E8D6}", Red, 9),
    ("documents library", "\u{E8A5}", Blue, 9),
    ("downloads folder", "\u{E896}", Teal, 9),
    ("file downloads", "\u{E896}", Teal, 9),
    ("file system", "\u{E8B7}", Orange, 9),
    ("screenshot", "\u{E722}", Violet, 9),
    ("notifications privacy", "\u{EA8F}", Red, 9),
    ("account privacy", "\u{E77B}", Blue, 9),
    ("speech privacy", "\u{E720}", Violet, 9),
    ("voice activation", "\u{E720}", Violet, 9),
    ("diagnostics", "\u{E9D9}", Sky, 9),
    ("personalized offers", "\u{E8EC}", Pink, 9),
    ("recall", "\u{E81C}", Violet, 9),
    ("click to do", "\u{E99A}", Violet, 9),
    ("user intent", "\u{E99A}", Violet, 9),
    ("text and image generation", "\u{E99A}", Violet, 9),
    ("privacy", "\u{E72E}", Blue, 9),
    ("foreground text", "\u{E72E}", Blue, 9),
    // screen and sound
    ("accessibility audio", "\u{E767}", Pink, 8),
    ("accessibility mouse", "\u{E962}", Grey, 8),
    ("keyboard accessibility", "\u{E92E}", Grey, 8),
    ("keyboardaccess", "\u{E92E}", Grey, 8),
    ("color filter", "\u{E790}", Orange, 8),
    ("contrast", "\u{E793}", Grey, 8),
    ("narrator", "\u{E767}", Blue, 8),
    ("magnifier", "\u{E71E}", Blue, 8),
    ("caption", "\u{E7F0}", Violet, 8),
    ("text cursor", "\u{E8D2}", Sky, 8),
    ("pointer and touch", "\u{E962}", Sky, 8),
    ("text size", "\u{E8E9}", Blue, 8),
    ("hearing", "\u{E7F6}", Teal, 8),
    ("eye control", "\u{E7B3}", Teal, 8),
    ("visual effects", "\u{E706}", Violet, 8),
    ("voice typing", "\u{E720}", Orange, 8),
    ("reading assist", "\u{E8A5}", Orange, 8),
    ("screen tint", "\u{E706}", Orange, 8),
    ("ease of access", "\u{E776}", Blue, 8),
    ("display", "\u{E7F4}", Blue, 0),
    ("sound", "\u{E767}", Pink, 0),
    ("notifications", "\u{EA8F}", Red, 0),
    ("focus", "\u{E708}", Violet, 0),
    ("quiet", "\u{E708}", Violet, 0),
    ("multitasking", "\u{E7C4}", Teal, 0),
    ("projection", "\u{E7F4}", Teal, 0),
    ("video playback", "\u{E714}", Violet, 0),
    ("color management", "\u{E790}", Orange, 0),
    // look
    ("background image", "\u{E8B9}", Sky, 1),
    ("lock screen", "\u{E72E}", Grey, 1),
    ("lighting", "\u{E706}", Orange, 1),
    ("color", "\u{E790}", Pink, 1),
    ("theme", "\u{E771}", Violet, 1),
    ("font", "\u{E8D2}", Grey, 1),
    ("start", "\u{E8FC}", Sky, 1),
    ("context menu", "\u{E8FD}", Grey, 1),
    // network
    ("wi-fi", "\u{E701}", Blue, 2),
    ("ethernet", "\u{E839}", Blue, 2),
    ("vpn", "\u{E705}", Sky, 2),
    ("airplane", "\u{E709}", Orange, 2),
    ("hotspot", "\u{E88A}", Green, 2),
    ("proxy", "\u{E774}", Violet, 2),
    ("cellular", "\u{EC3B}", Green, 2),
    ("dial-up", "\u{E717}", Grey, 2),
    ("directaccess", "\u{E968}", Grey, 2),
    ("internet", "\u{E774}", Blue, 2),
    ("network", "\u{E968}", Blue, 2),
    ("firewall", "\u{EA18}", Red, 11),
    ("nearby", "\u{E72D}", Blue, 2),
    // devices
    ("bluetooth", "\u{E702}", Blue, 3),
    ("printer", "\u{E749}", Grey, 3),
    ("mouse", "\u{E962}", Grey, 3),
    ("wheel", "\u{E962}", Grey, 3),
    ("touchpad", "\u{E962}", Grey, 3),
    ("keyboard device", "\u{E92E}", Grey, 3),
    ("pen &", "\u{E76D}", Orange, 3),
    ("touch", "\u{E815}", Sky, 3),
    ("usb", "\u{E88E}", Grey, 3),
    ("mobile devices", "\u{E8EA}", Green, 3),
    ("autoplay", "\u{E768}", Green, 3),
    ("connected device", "\u{E772}", Teal, 3),
    ("find my device", "\u{E707}", Green, 3),
    // apps
    ("default app", "\u{E73E}", Blue, 4),
    ("installed apps", "\u{E71D}", Blue, 4),
    ("advanced app", "\u{E71D}", Grey, 4),
    ("app updates", "\u{E895}", Blue, 4),
    ("background apps", "\u{E71D}", Teal, 4),
    ("optional features", "\u{E710}", Green, 4),
    ("programs and features", "\u{E71D}", Orange, 4),
    ("map updates", "\u{E707}", Green, 4),
    ("app actions", "\u{E945}", Orange, 4),
    ("copilot", "\u{E99A}", Violet, 4),
    ("ai components", "\u{E99A}", Violet, 4),
    ("resume", "\u{E768}", Teal, 4),
    ("system component", "\u{E71D}", Grey, 4),
    ("cloud pc", "\u{E753}", Sky, 4),
    // accounts
    ("account info", "\u{E77B}", Blue, 5),
    ("user accounts", "\u{E77B}", Blue, 5),
    ("email", "\u{E715}", Sky, 5),
    ("sign-in", "\u{E8D7}", Grey, 5),
    ("passkey", "\u{E8D7}", Green, 5),
    ("credential", "\u{E8D7}", Orange, 5),
    ("family", "\u{E716}", Pink, 5),
    ("other users", "\u{E716}", Teal, 5),
    ("work or school", "\u{E821}", Violet, 5),
    ("enroll", "\u{E821}", Grey, 5),
    ("sync", "\u{E895}", Sky, 5),
    // not a date
    ("windows update", "\u{E895}", Blue, 10),
    ("mus update", "\u{E895}", Blue, 10),
    // time, language and writing
    ("date", "\u{E787}", Red, 6),
    ("language", "\u{F2B7}", Blue, 6),
    ("region", "\u{E774}", Sky, 6),
    ("typing", "\u{E92E}", Grey, 6),
    ("text input", "\u{E92E}", Violet, 6),
    ("speech", "\u{E720}", Orange, 6),
    ("clipboard", "\u{E77F}", Teal, 6),
    // games
    ("game", "\u{E7FC}", Green, 7),
    ("xbox", "\u{E7FC}", Green, 7),
    ("captures", "\u{E722}", Red, 7),
    // the system
    ("insider", "\u{E8B8}", Orange, 10),
    ("backup", "\u{E753}", Sky, 10),
    ("file history", "\u{E81C}", Sky, 10),
    ("recovery", "\u{E777}", Green, 10),
    ("activation", "\u{E73E}", Green, 10),
    ("troubleshoot", "\u{E90F}", Orange, 10),
    ("power", "\u{E83F}", Green, 12),
    ("temporary files", "\u{E74D}", Orange, 12),
    ("storage", "\u{EDA2}", Grey, 12),
    ("explorer", "\u{E8B7}", Orange, 13),
    ("encryption", "\u{E72E}", Green, 11),
    ("protection", "\u{EA18}", Green, 11),
    ("security", "\u{EA18}", Green, 11),
    ("remote", "\u{E8AF}", Violet, 13),
    ("search", "\u{E721}", Blue, 13),
    ("indexing", "\u{E721}", Blue, 13),
    ("about", "\u{E946}", Grey, 13),
    ("windows tools", "\u{EC7A}", Grey, 13),
    // what says least comes last
    ("default programs", "\u{E73E}", Blue, 4),
    ("device manager", "\u{E950}", Grey, 3),
    ("keyboard", "\u{E92E}", Grey, 3),
    ("system", "\u{E770}", Blue, 13),
];

/// What a single setting is about, by a word in its name. The first that fits counts. The colour is that of its page.
const SYMBOLS: &[(&str, &str)] = &[
    ("device manager", "\u{E950}"),
    ("task manager", "\u{E9D9}"),
    ("print screen", "\u{E722}"),
    ("screenshot", "\u{E722}"),
    ("num lock", "\u{E8EF}"),
    ("caps lock", "\u{E767}"),
    ("lock screen", "\u{E72E}"),
    ("blue screen", "\u{E7BA}"),
    ("dark mode", "\u{E708}"),
    ("update", "\u{E895}"),
    ("font", "\u{E8D2}"),
    ("remote", "\u{E8AF}"),
    ("device installation", "\u{E896}"),
    ("screen saver", "\u{E7F4}"),
    ("advanced system", "\u{E770}"),
    ("performance", "\u{EC4A}"),
    ("event viewer", "\u{E9D9}"),
    ("partition", "\u{EDA2}"),
    ("accent", "\u{E790}"),
    ("transparen", "\u{E890}"),
    ("animation", "\u{E768}"),
    ("shadow", "\u{E81E}"),
    ("edges of letters", "\u{E8D2}"),
    ("picture", "\u{E8B9}"),
    ("wallpaper", "\u{E8B9}"),
    ("recycle bin", "\u{E74D}"),
    ("temporary files", "\u{E74D}"),
    ("network", "\u{E968}"),
    ("your own folder", "\u{E77B}"),
    ("icons on the desktop", "\u{E7F4}"),
    ("on the desktop", "\u{E7F4}"),
    ("main screen", "\u{E7F4}"),
    ("several screens", "\u{E7C4}"),
    ("stands", "\u{E8AB}"),
    ("brightness", "\u{E706}"),
    ("hdr", "\u{E793}"),
    ("resolution", "\u{E740}"),
    ("refresh rate", "\u{EC4A}"),
    ("orientation", "\u{E7AD}"),
    ("scale", "\u{E8E9}"),
    ("size of texts", "\u{E8E9}"),
    ("colour", "\u{E790}"),
    ("color", "\u{E790}"),
    ("microphone", "\u{E720}"),
    ("speech", "\u{E720}"),
    ("headset", "\u{E7F6}"),
    ("speakers", "\u{E7F5}"),
    ("volume", "\u{E767}"),
    ("both ears", "\u{E7F6}"),
    ("beep", "\u{E767}"),
    ("call", "\u{E717}"),
    ("sound", "\u{E767}"),
    ("wi-fi", "\u{E701}"),
    ("bluetooth", "\u{E702}"),
    ("mobile data", "\u{EC3B}"),
    ("dns", "\u{E774}"),
    ("proxy", "\u{E774}"),
    ("setup script", "\u{E943}"),
    ("firewall", "\u{EA18}"),
    ("time zone", "\u{E774}"),
    ("decimals", "\u{E8EF}"),
    ("thousands", "\u{E8EF}"),
    ("units", "\u{E8EF}"),
    ("week begins", "\u{E787}"),
    ("date", "\u{E787}"),
    ("double click", "\u{E962}"),
    ("wheel", "\u{E8CB}"),
    ("scroll", "\u{E8CB}"),
    ("trail", "\u{E962}"),
    ("acceleration", "\u{EC4A}"),
    ("left and right button", "\u{E8AB}"),
    ("between screens", "\u{E8AB}"),
    ("pointer", "\u{E962}"),
    ("mouse", "\u{E962}"),
    ("holding the button", "\u{E962}"),
    ("keyboard", "\u{E92E}"),
    ("held key", "\u{E92E}"),
    ("sticky keys", "\u{E92E}"),
    ("filter keys", "\u{E92E}"),
    ("underline", "\u{E8DC}"),
    ("suggest words", "\u{E82F}"),
    ("mistake", "\u{E70F}"),
    ("languages", "\u{F2B7}"),
    ("language", "\u{F2B7}"),
    ("clipboard", "\u{E77F}"),
    ("write", "\u{E70F}"),
    ("search", "\u{E721}"),
    ("looked for", "\u{E721}"),
    ("task view", "\u{E7C4}"),
    ("alt+tab", "\u{E7C4}"),
    ("virtual desktop", "\u{E7C4}"),
    ("desktops", "\u{E7C4}"),
    ("seconds on", "\u{E823}"),
    ("clock", "\u{E823}"),
    ("where the time", "\u{E823}"),
    ("after", "\u{E823}"),
    ("how long", "\u{E823}"),
    ("time", "\u{E823}"),
    ("end task", "\u{E711}"),
    ("advert", "\u{E789}"),
    ("number", "\u{EA8F}"),
    ("flash", "\u{E945}"),
    ("hide", "\u{ED1A}"),
    ("hidden files", "\u{E890}"),
    ("protected files", "\u{EA18}"),
    ("encrypted", "\u{E72E}"),
    ("extensions", "\u{E8EC}"),
    ("boxes to tick", "\u{E73A}"),
    ("drives", "\u{EDA2}"),
    ("disk", "\u{EDA2}"),
    ("files opened", "\u{E81C}"),
    ("files used", "\u{E81C}"),
    ("used often", "\u{E81C}"),
    ("most used", "\u{E81C}"),
    ("new programs", "\u{E710}"),
    ("remember", "\u{E81C}"),
    ("cloud", "\u{E753}"),
    ("same name", "\u{E8C8}"),
    ("right-click menu", "\u{E8FD}"),
    ("menus", "\u{E8FD}"),
    ("path", "\u{E71B}"),
    ("status bar", "\u{E946}"),
    ("side list", "\u{E8FD}"),
    ("share", "\u{E72D}"),
    ("sharing", "\u{E72D}"),
    ("details", "\u{E946}"),
    ("tell more", "\u{E946}"),
    ("say more", "\u{E946}"),
    ("game", "\u{E7FC}"),
    ("graphics card", "\u{E950}"),
    ("processor", "\u{E950}"),
    ("usb", "\u{E88E}"),
    ("stick", "\u{E88E}"),
    ("lid", "\u{E7F8}"),
    ("power button", "\u{E7E8}"),
    ("sleep button", "\u{E708}"),
    ("fast startup", "\u{E945}"),
    ("sleep", "\u{E708}"),
    ("hibernate", "\u{E708}"),
    ("wake", "\u{E706}"),
    ("battery", "\u{E83F}"),
    ("power", "\u{E83F}"),
    ("printer", "\u{E749}"),
    ("print", "\u{E749}"),
    ("restart", "\u{E72C}"),
    ("again", "\u{E72C}"),
    ("suggest", "\u{E82F}"),
    ("tips", "\u{E82F}"),
    ("websites", "\u{E774}"),
    ("internet", "\u{E774}"),
    ("camera", "\u{E722}"),
    ("where you are", "\u{E81D}"),
    ("location", "\u{E81D}"),
    ("notification", "\u{EA8F}"),
    ("your name", "\u{E77B}"),
    ("account", "\u{E77B}"),
    ("user", "\u{E77B}"),
    ("contacts", "\u{E716}"),
    ("calendar", "\u{E787}"),
    ("mail", "\u{E715}"),
    ("text messages", "\u{E8BD}"),
    ("tasks", "\u{E9D5}"),
    ("without pairing", "\u{E772}"),
    ("documents", "\u{E8A5}"),
    ("video", "\u{E714}"),
    ("music", "\u{E8D6}"),
    ("folder", "\u{E8B7}"),
    ("explorer", "\u{E8B7}"),
    ("files", "\u{E8A5}"),
    ("snap", "\u{E7C4}"),
    ("maximize", "\u{E740}"),
    ("minimize", "\u{E921}"),
    ("windows", "\u{E7C4}"),
    ("taskbar", "\u{E90E}"),
    ("start", "\u{E8FC}"),
    ("password", "\u{E8D7}"),
    ("certificate", "\u{EB95}"),
    ("variable", "\u{E943}"),
    ("services", "\u{E912}"),
    ("service", "\u{E912}"),
    ("features", "\u{E710}"),
    ("programs", "\u{E71D}"),
    ("apps", "\u{E71D}"),
    ("name", "\u{E8AC}"),
    ("backup", "\u{E753}"),
    ("restore", "\u{E777}"),
    ("recovery", "\u{E777}"),
    ("event", "\u{E7BA}"),
    ("memory", "\u{E950}"),
    ("monitor", "\u{E9D9}"),
    ("security", "\u{EA18}"),
    ("speed", "\u{EC4A}"),
];

fn symbol(name: &str) -> Option<&'static str> {
    let name = name.to_lowercase();
    SYMBOLS.iter().find(|s| name.contains(s.0)).map(|s| s.1)
}

/// What stands next to a setting, wherever it is shown.
pub fn entry(entry: &Entry) -> Badge {
    match &entry.opens {
        Opens::Page(id, _) => {
            let page = page(&entry.place, id).0;
            (if entry.whole() { page.0 } else { symbol(&entry.name).unwrap_or(page.0) }, page.1)
        }
        Opens::Panel(_) => {
            let page = panel(entry).0;
            (if entry.whole() { page.0 } else { symbol(&entry.name).unwrap_or(page.0) }, page.1)
        }
        Opens::Live(live) => {
            let group = kind(live.group);
            let what = live.id.split_once(':').map_or("", |i| i.1);
            // the names of programs, services and variables say nothing about what they are
            let named = ["start ", "note ", "service ", "variable", "app "].iter().any(|n| what.starts_with(n));
            let name = if what.starts_with("may ") && what.contains('\\') { &live.head } else { &live.name };
            (symbol(name).filter(|_| !named).unwrap_or(group.0), group.1)
        }
        Opens::Own(_) => {
            let group = kind(&entry.place);
            (symbol(&entry.name).unwrap_or(group.0), group.1)
        }
        Opens::Tool(..) => {
            // in the colour of what it is about, if that is known
            let (group, name) = (kind(&entry.place), entry.name.to_lowercase());
            let tint = PAGES.iter().find(|p| name.contains(p.0)).map_or(group.1, |p| p.2);
            (symbol(&entry.name).unwrap_or(group.0), tint)
        }
    }
}

/// Something in the Control Panel: a window of it, or one thing in such a window.
pub fn panel(entry: &Entry) -> (Badge, usize) {
    if entry.whole() { page(&entry.name, "") } else { page(&entry.place, &entry.name) }
}

/// A page of Windows' settings or of the Control Panel. `id` is what Windows calls it, the same in every language.
pub fn page(name: &str, id: &str) -> (Badge, usize) {
    let (name, id) = (name.to_lowercase(), id.to_lowercase());
    let plain = |word: &str| word.replace([' ', '-'], "");
    let id = plain(&id);
    let found = PAGES.iter().find(|p| name.contains(p.0)).or_else(|| PAGES.iter().find(|p| id.contains(&plain(p.0))));
    found.map_or((("\u{E770}", Grey), REST), |p| ((p.1, p.2), p.3))
}

/// A page of what is changed right here.
pub struct Topic {
    pub name: &'static str,
    pub badge: Badge,
    pub words: &'static str,
    /// Of `own.rs` and of `live`, in this order.
    pub groups: &'static [&'static str],
}

const fn here(
    name: &'static str,
    symbol: &'static str,
    tint: Tint,
    words: &'static str,
    groups: &'static [&'static str],
) -> Topic {
    Topic { name, badge: (symbol, tint), words, groups }
}

pub const TOPICS_HERE: [Topic; 13] = [
    here(
        "Screens and sound",
        "\u{E7F4}",
        Blue,
        "Size, speed, and what plays",
        &["Screens", "When a screen comes or goes", "Sound"],
    ),
    here("Look", "\u{E790}", Pink, "Light and dark, the desktop and effects", &["Look", "Effects", "Desktop"]),
    here(
        "Taskbar and Start",
        "\u{E90E}",
        Sky,
        "Windows’ own taskbar and its Start menu",
        &["Windows’ taskbar", "Windows’ Start menu"],
    ),
    here(
        "Windows",
        "\u{E7C4}",
        Teal,
        "Snapping, moving and several desktops",
        &["Windows on the screen", "Several desktops"],
    ),
    here(
        "Explorer",
        "\u{E8B7}",
        Orange,
        "What folders show, and how",
        &["Files and folders", "The window of a folder", "What was used last"],
    ),
    here(
        "Mouse and keyboard",
        "\u{E962}",
        Grey,
        "Speed, wheel, and help with writing",
        &["Mouse", "Keyboard", "Writing and copying"],
    ),
    here("Network", "\u{E968}", Blue, "Wireless, addresses and a proxy", &["Network", "Proxy"]),
    here(
        "Programs",
        "\u{E71D}",
        Teal,
        "What starts by itself, and what may speak up",
        &["Programs that start with Windows", "Notifications"],
    ),
    here(
        "Privacy",
        "\u{E72E}",
        Green,
        "What Windows and apps may see, hear and tell",
        &["What Windows remembers and tells", "Advertising and tips", "What apps may do"],
    ),
    here(
        "Time and formats",
        "\u{E787}",
        Red,
        "The clock, dates and numbers",
        &["Date and time", "How dates and numbers look"],
    ),
    here(
        "Easier to use",
        "\u{E776}",
        Violet,
        "Larger, calmer, easier to hit",
        &["Easier to see", "Easier to hear and to press"],
    ),
    here(
        "Power and games",
        "\u{E83F}",
        Green,
        "Sleep, buttons and full speed",
        &["Power", "Screen and sleep", "Buttons and lid", "Saving power", "Games"],
    ),
    here(
        "System",
        "\u{E770}",
        Blue,
        "The PC’s name, files, printers, variables and services",
        &[
            "This PC",
            "Starting and signing in",
            "Files and storage",
            "When something goes wrong",
            "Printers",
            "Environment variables",
            "Services",
        ],
    ),
];

/// Groups with a look of their own, where the one of their page would say too little.
const GROUPS: [(&str, &str, Tint); 12] = [
    ("Sound", "\u{E767}", Pink),
    ("Windows’ Start menu", "\u{E8FC}", Sky),
    ("Keyboard", "\u{E92E}", Grey),
    ("Proxy", "\u{E774}", Violet),
    ("Programs that start with Windows", "\u{E945}", Orange),
    ("Notifications", "\u{EA8F}", Red),
    ("Games", "\u{E7FC}", Green),
    ("Files and storage", "\u{EDA2}", Grey),
    ("When something goes wrong", "\u{E7BA}", Orange),
    ("Printers", "\u{E749}", Grey),
    ("Environment variables", "\u{E943}", Violet),
    ("Services", "\u{E912}", Teal),
];

/// What stands for a group or a list, next to what was found.
pub fn kind(name: &str) -> Badge {
    if let Some(group) = GROUPS.iter().find(|g| g.0 == name) {
        return (group.1, group.2);
    }
    if let Some(topic) = TOPICS_HERE.iter().find(|t| t.groups.contains(&name)) {
        return topic.badge;
    }
    match name {
        "Old windows with settings" => ("\u{E7C4}", Sky),
        "Manage this PC" => ("\u{E770}", Blue),
        "Look and repair" => ("\u{E90F}", Orange),
        "Security and accounts" => ("\u{EA18}", Green),
        _ => page(name, "").0,
    }
}

/// Windows writes "settings" behind most of its pages, which one knows here.
pub fn short(name: &str) -> &str {
    name.strip_suffix(" settings").or(name.strip_suffix(" Settings")).unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_pages_belong() {
        let topic = |name| TOPICS.get(page(name, "").1).copied().unwrap_or(SYSTEM);
        assert_eq!(topic("Camera privacy settings"), "Privacy");
        assert_eq!(topic("Accessibility mouse settings"), "Accessibility");
        assert_eq!(topic("Mouse settings"), "Devices");
        assert_eq!(topic("Wi-Fi settings"), "Network");
        assert_eq!(topic("Windows Update settings"), "Updates and repair");
        assert_eq!(topic("Virus & threat protection"), "Security");
        assert_eq!(topic("Startup Apps"), "Apps");
        assert_eq!(topic("Taskbar and Navigation"), "Look");
        assert_eq!(topic("Something new"), SYSTEM);
        // in another language, what Windows calls it itself
        assert_eq!(page("Maus", "SettingsPageMouse").1, 3);
        assert!(PAGES.iter().all(|p| p.3 <= REST && p.0 == p.0.to_lowercase() && !p.0.is_empty()));
        assert_eq!((short("Mouse settings"), short("Fonts")), ("Mouse", "Fonts"));
    }

    #[test]
    fn each_list_has_its_own_look() {
        for own in crate::own::ALL {
            assert!(TOPICS_HERE.iter().any(|t| t.groups.contains(&own.group)), "{}", own.group);
        }
        // no group is on two pages
        let mut all: Vec<&str> = TOPICS_HERE.iter().flat_map(|t| t.groups.iter().copied()).collect();
        let count = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), count);
        assert!(GROUPS.iter().all(|g| all.contains(&g.0)));
    }

    /// The gear says nothing: it only stands for all of Windows' settings together.
    #[test]
    fn nothing_is_left_with_a_gear() {
        let here: Vec<crate::live::Live> = crate::live::Part::ALL.into_iter().flat_map(|p| p.list()).collect();
        let all =
            [crate::catalog::own(), crate::catalog::live(&here), crate::catalog::tools(), crate::catalog::panel()];
        for one in all.concat() {
            assert_ne!(entry(&one).0, "\u{E713}", "{} › {}", one.place, one.name);
        }
        assert!(SYMBOLS.iter().all(|s| s.0 == s.0.to_lowercase()));
    }
}
