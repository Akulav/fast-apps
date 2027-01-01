//! What stands for a page: a symbol in a colour of its own, and where it belongs.

use fast_common::theme::Tint::{self, *};

pub type Badge = (&'static str, Tint);

/// The pages of Windows' settings in groups, as there are far too many for one list.
pub const TOPICS: [&str; 10] = [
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
];
pub const REST: usize = TOPICS.len();
/// Everything about Windows and the PC itself.
pub const SYSTEM: &str = "System and updates";

/// A word in the name of a page or in what Windows calls it, its symbol and its topic. The first that fits counts.
const PAGES: &[(&str, &str, Tint, usize)] = &[
    // the words that say most come first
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
    ("taskbar", "\u{E90E}", Blue, 1),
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
    ("phone and modem", "\u{E717}", Grey, 2),
    ("internet", "\u{E774}", Blue, 2),
    ("network", "\u{E968}", Blue, 2),
    ("firewall", "\u{EA18}", Red, 10),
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
    ("power", "\u{E83F}", Green, 10),
    ("temporary files", "\u{E74D}", Orange, 10),
    ("storage", "\u{EDA2}", Grey, 10),
    ("explorer", "\u{E8B7}", Orange, 10),
    ("encryption", "\u{E72E}", Green, 10),
    ("protection", "\u{EA18}", Green, 10),
    ("security", "\u{EA18}", Green, 10),
    ("remote", "\u{E8AF}", Violet, 10),
    ("search", "\u{E721}", Blue, 10),
    ("indexing", "\u{E721}", Blue, 10),
    ("about", "\u{E946}", Grey, 10),
    ("windows tools", "\u{EC7A}", Grey, 10),
];

/// A page of Windows' settings or of the Control Panel. `id` is what Windows calls it, the same in every language.
pub fn page(name: &str, id: &str) -> (Badge, usize) {
    let (name, id) = (name.to_lowercase(), id.to_lowercase());
    let plain = |word: &str| word.replace([' ', '-'], "");
    let found = PAGES.iter().find(|p| name.contains(p.0)).or_else(|| PAGES.iter().find(|p| id.contains(&plain(p.0))));
    found.map_or((("\u{E713}", Grey), REST), |p| ((p.1, p.2), p.3))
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

pub const TOPICS_HERE: [Topic; 12] = [
    here("Screens and sound", "\u{E7F4}", Blue, "Size, speed, and what plays", &["Screens", "Sound"]),
    here("Look", "\u{E790}", Pink, "Light and dark, the desktop and effects", &["Look", "Desktop"]),
    here(
        "Taskbar and windows",
        "\u{E90E}",
        Sky,
        "Snapping and moving, and Windows’ own taskbar",
        &["Windows on the screen", "Windows’ taskbar"],
    ),
    here("Explorer", "\u{E8B7}", Orange, "What folders show, and how", &["Explorer"]),
    here("Mouse and keyboard", "\u{E962}", Grey, "Speed, wheel, and the special keys", &["Mouse", "Keyboard"]),
    here("Network", "\u{E968}", Blue, "Wireless, addresses and a proxy", &["Network", "Proxy"]),
    here(
        "Programs",
        "\u{E71D}",
        Teal,
        "What starts by itself, and what may speak up",
        &["Programs that start with Windows", "Notifications"],
    ),
    here("Privacy", "\u{E72E}", Green, "What apps may see, hear and tell", &["Privacy", "What apps may do"]),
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
    here("Power and games", "\u{E83F}", Green, "Sleep, buttons and full speed", &["Power", "Games"]),
    here(
        "System",
        "\u{E770}",
        Blue,
        "The PC’s name, printers, variables and services",
        &["System", "This PC", "Printers", "Environment variables", "Services"],
    ),
];

/// What stands for a group or a list, next to what was found.
pub fn kind(name: &str) -> Badge {
    if let Some(topic) = TOPICS_HERE.iter().find(|t| t.groups.contains(&name)) {
        return topic.badge;
    }
    match name {
        "Old windows with settings" => ("\u{E713}", Grey),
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
        assert_eq!(topic("Windows Update settings"), SYSTEM);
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
        for tool in crate::catalog::TOOLS {
            assert_ne!(kind(tool), ("\u{E713}", Tint::Red));
        }
    }
}
