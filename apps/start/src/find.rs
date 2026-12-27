//! What a few letters mean: an app first, then a page of Windows' settings, then files.

use fast_common::query;

use crate::programs::Program;

/// Windows' own pages: their name, other words for them, and where they are.
pub const SETTINGS: &[(&str, &str, &str)] = &[
    ("Display", "screen resolution scale brightness hdr monitor refresh rate", "ms-settings:display"),
    ("Night light", "blue light screen", "ms-settings:nightlight"),
    ("Sound", "audio volume speaker microphone output input", "ms-settings:sound"),
    ("Volume of each app", "sound mixer audio", "ms-settings:apps-volume"),
    ("Notifications", "do not disturb focus", "ms-settings:notifications"),
    ("Power and battery", "sleep energy screen off", "ms-settings:powersleep"),
    ("Storage", "disk space cleanup drive", "ms-settings:storagesense"),
    ("Multitasking", "snap windows desktops alt tab", "ms-settings:multitasking"),
    ("About this PC", "system version name specs edition rename", "ms-settings:about"),
    ("Remote desktop settings", "rdp", "ms-settings:remotedesktop"),
    ("Clipboard", "history copy paste", "ms-settings:clipboard"),
    ("Bluetooth and devices", "pair headphones", "ms-settings:bluetooth"),
    ("Printers and scanners", "print", "ms-settings:printers"),
    ("Mouse", "pointer speed buttons", "ms-settings:mousetouchpad"),
    ("Touchpad", "gestures scroll", "ms-settings:devices-touchpad"),
    ("Keyboard and typing", "text suggestions autocorrect", "ms-settings:typing"),
    ("AutoPlay", "usb stick card", "ms-settings:autoplay"),
    ("USB", "devices", "ms-settings:usb"),
    ("Network and internet", "status connection", "ms-settings:network-status"),
    ("Wi-Fi", "wifi wlan wireless network", "ms-settings:network-wifi"),
    ("Ethernet", "lan cable ip address dns", "ms-settings:network-ethernet"),
    ("VPN", "network tunnel", "ms-settings:network-vpn"),
    ("Proxy", "network", "ms-settings:network-proxy"),
    ("Mobile hotspot", "share internet", "ms-settings:network-mobilehotspot"),
    ("Aeroplane mode", "airplane flight", "ms-settings:network-airplanemode"),
    ("Personalisation", "personalization look", "ms-settings:personalization"),
    ("Background", "wallpaper desktop picture", "ms-settings:personalization-background"),
    ("Colours", "colors dark mode light mode accent", "ms-settings:colors"),
    ("Themes", "desktop icons cursor sounds", "ms-settings:themes"),
    ("Lock screen", "picture", "ms-settings:lockscreen"),
    ("Taskbar", "icons tray", "ms-settings:taskbar"),
    ("Fonts", "typeface", "ms-settings:fonts"),
    ("Installed apps", "uninstall remove programs features", "ms-settings:appsfeatures"),
    ("Default apps", "browser open with file type", "ms-settings:defaultapps"),
    ("Startup apps", "autostart boot", "ms-settings:startupapps"),
    ("Optional features", "windows components", "ms-settings:optionalfeatures"),
    ("Your account", "user picture microsoft", "ms-settings:yourinfo"),
    ("Sign-in options", "password pin fingerprint hello", "ms-settings:signinoptions"),
    ("Other users", "family accounts", "ms-settings:otherusers"),
    ("Date and time", "clock time zone", "ms-settings:dateandtime"),
    ("Language and region", "keyboard layout country format", "ms-settings:regionlanguage"),
    ("Game mode", "gaming performance", "ms-settings:gaming-gamemode"),
    ("Game captures", "record screen gaming", "ms-settings:gaming-gamedvr"),
    ("Graphics settings", "gpu performance hardware acceleration", "ms-settings:display-advancedgraphics"),
    ("Accessibility", "ease of access", "ms-settings:easeofaccess"),
    ("Text size", "larger font accessibility", "ms-settings:easeofaccess-display"),
    ("Privacy and security", "permissions", "ms-settings:privacy"),
    ("Camera permissions", "webcam privacy", "ms-settings:privacy-webcam"),
    ("Microphone permissions", "privacy", "ms-settings:privacy-microphone"),
    ("Windows Security", "defender virus antivirus firewall", "windowsdefender:"),
    ("Windows Update", "updates check version", "ms-settings:windowsupdate"),
    ("Recovery options", "reset pc go back advanced startup", "ms-settings:recovery"),
    ("Troubleshoot", "fix problems", "ms-settings:troubleshoot"),
    ("Activation", "licence license product key", "ms-settings:activation"),
    ("For developers", "developer mode", "ms-settings:developers"),
];

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty())
}

/// Is one letter wrong, missing, too many, or are two swapped, at the beginning of `word`?
fn nearly(word: &str, typed: &str) -> bool {
    let (word, typed): (Vec<char>, Vec<char>) = (word.chars().collect(), typed.chars().collect());
    if typed.len() < 4 {
        return false;
    }
    let Some(at) = (0..typed.len()).find(|i| word.get(*i) != Some(&typed[*i])) else { return true };
    // the first letter is nearly always right
    let rest = |w: usize, t: usize| word.get(w..).is_some_and(|w| w.starts_with(&typed[t..]));
    let swapped = at + 1 < typed.len()
        && word.get(at) == Some(&typed[at + 1])
        && word.get(at + 1) == Some(&typed[at])
        && rest(at + 2, at + 2);
    at > 0 && (rest(at + 1, at + 1) || rest(at + 1, at) || rest(at, at + 1) || swapped)
}

/// How well a name fits what was typed, both folded. 0: not at all.
fn fits(name: &str, typed: &str) -> u32 {
    if name == typed {
        return 1200;
    }
    if name.starts_with(typed) {
        return 1000;
    }
    let initials: String = words(name).filter_map(|w| w.chars().next()).collect();
    if typed.chars().count() > 1 && initials.starts_with(typed) {
        return 850;
    }
    // every word that was typed begins a word of the name
    if words(typed).count() > 0 && words(typed).all(|t| words(name).any(|w| w.starts_with(t))) {
        return 800;
    }
    if typed.chars().count() > 1 && name.contains(typed) {
        return 500;
    }
    if words(name).any(|w| nearly(w, typed)) {
        return 300;
    }
    0
}

/// The apps for what was typed, the best first.
pub fn programs<'a>(all: &'a [Program], typed: &str, now: u64, most: usize) -> Vec<&'a Program> {
    let typed = query::fold(typed.trim());
    if typed.is_empty() {
        return Vec::new();
    }
    let score = |p: &Program| {
        let name = fits(&p.folded, &typed);
        // "winword" and "mspaint" are what some people type
        let file = if !p.file.is_empty() && p.file.starts_with(&typed) { 700 } else { 0 };
        let best = name.max(file);
        if best == 0 {
            return 0.0;
        }
        let known = (p.used.weight(now) * 40.0).min(250.0);
        // a page of help never comes before an app
        (best as f32 + known) * if p.minor { 0.2 } else { 1.0 }
    };
    let mut found: Vec<_> = all.iter().map(|p| (score(p), p)).filter(|f| f.0 > 0.0).collect();
    // short names are the closer match
    found.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.name.len().cmp(&b.1.name.len())));
    // guesses only where nothing else fits
    if found.first().is_some_and(|f| f.0 >= 500.0) {
        found.retain(|f| f.0 >= 500.0 || f.1.minor);
    }
    found.truncate(most);
    found.into_iter().map(|f| f.1).collect()
}

pub fn settings(typed: &str, most: usize) -> Vec<&'static (&'static str, &'static str, &'static str)> {
    let typed = query::fold(typed.trim());
    if typed.chars().count() < 2 {
        return Vec::new();
    }
    let score = |s: &(&str, &str, &str)| {
        let other = words(&typed).all(|t| words(s.1).any(|w| w.starts_with(t)));
        fits(&query::fold(s.0), &typed).max(if other { 600 } else { 0 })
    };
    let mut found: Vec<_> = SETTINGS.iter().map(|s| (score(s), s)).filter(|f| f.0 >= 500).collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found.truncate(most);
    found.into_iter().map(|f| f.1).collect()
}

/// Files nobody means when they look for their own: they come last.
pub fn is_inner(path: &str) -> bool {
    let path = path.to_lowercase();
    let inner = [
        ":\\windows\\",
        ":\\program files",
        ":\\programdata\\",
        "\\appdata\\",
        "\\$recycle.bin\\",
        "\\node_modules\\",
        "\\site-packages\\",
        "\\steamapps\\",
        "\\.git\\",
        "\\target\\",
        "\\.cargo\\",
        "\\system volume information\\",
    ];
    inner.iter().any(|i| path.contains(i))
}

/// Splits "notepad C:\a b.txt" into the program and the rest; quotation marks keep a path together.
pub fn split_command(text: &str) -> (&str, &str) {
    let text = text.trim();
    if let Some(quoted) = text.strip_prefix('"')
        && let Some((program, rest)) = quoted.split_once('"')
    {
        return (program, rest.trim());
    }
    text.split_once(' ').map_or((text, ""), |(p, r)| (p, r.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::programs::Used;

    fn program(name: &str, file: &str, times: u32) -> Program {
        let used = Used { times, last: if times > 0 { 1_000 } else { 0 } };
        let minor = name.starts_with("Uninstall");
        Program { name: name.into(), folded: query::fold(name), file: file.into(), used, minor, ..Default::default() }
    }

    #[test]
    fn apps() {
        let all = [
            program("Uninstall Discord", "", 0),
            program("Discord", "", 50),
            program("Disk Cleanup", "cleanmgr", 0),
            program("Visual Studio Code", "", 30),
            program("Visual Studio Installer", "", 0),
            program("Paint", "mspaint", 1),
            program("Fast Disk Space", "", 2),
            program("Command Prompt", "cmd", 0),
        ];
        let find = |t: &str| programs(&all, t, 2_000, 9).iter().map(|p| p.name.as_str()).collect::<Vec<_>>();
        // what is used comes first, what removes it comes last
        assert_eq!(find("dis"), ["Discord", "Disk Cleanup", "Fast Disk Space", "Uninstall Discord"]);
        assert_eq!(find("vsc")[0], "Visual Studio Code");
        assert_eq!(find("studio code"), ["Visual Studio Code"]);
        assert_eq!(find("CMD"), ["Command Prompt"]);
        assert_eq!(find("mspa"), ["Paint"]);
        // a slip of the finger
        assert_eq!(find("discrod")[0], "Discord");
        assert_eq!(find("viusal")[0], "Visual Studio Code");
        assert!(find("zzz").is_empty() && find("  ").is_empty());
    }

    #[test]
    fn slips() {
        for typed in ["paint", "pant", "paaint", "piant", "paibt", "pain"] {
            assert!(nearly("paint", typed), "{typed}");
        }
        assert!(!nearly("paint", "point office") && !nearly("paint", "saint") && !nearly("paint", "pt"));
    }

    #[test]
    fn pages() {
        assert_eq!(settings("dark mode", 3)[0].0, "Colours");
        assert_eq!((settings("wi-fi", 3)[0].0, settings("wifi", 3)[0].0), ("Wi-Fi", "Wi-Fi"));
        assert_eq!(settings("uninstall", 3)[0].0, "Installed apps");
        assert!(settings("d", 3).is_empty());
    }

    #[test]
    fn commands() {
        assert_eq!(split_command("ping 1.1.1.1 -t"), ("ping", "1.1.1.1 -t"));
        assert_eq!(split_command("\"C:\\a b\\c.exe\" /x"), ("C:\\a b\\c.exe", "/x"));
        assert!(is_inner("C:\\Users\\a\\AppData\\Local\\x") && !is_inner("D:\\Photos\\x.jpg"));
    }
}
