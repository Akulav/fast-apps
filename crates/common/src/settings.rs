//! The simple settings of all apps in one list: each app shows its own, and the launcher shows all of them in one place.
//! An app that is open hears about a change with `Event::Settings`.

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, PostMessageW, RegisterWindowMessageW};
use windows::core::w;

use crate::apps::{self, App};
use crate::{registry, window};

pub struct Setting {
    key: &'static str,
    name: &'static str,
    pub title: &'static str,
    pub detail: &'static str,
    default: u32,
    /// What there is to choose from. Nothing: it is a switch.
    pub choices: &'static [(&'static str, u32)],
}

impl Setting {
    pub fn value(&self) -> u32 {
        let now = self.for_a_test().or_else(|| registry::read_number(self.key, self.name));
        now.filter(|n| self.choices.is_empty() || self.choices.iter().any(|c| c.1 == *n)).unwrap_or(self.default)
    }

    /// A window that is only looked at (`window::aside`) can be given other settings than the user's:
    /// `FAST_APPS_SETTINGS=Usage=1,UsageLook=2`.
    fn for_a_test(&self) -> Option<u32> {
        window::aside()?;
        let all = std::env::var("FAST_APPS_SETTINGS").ok()?;
        all.split(',').find_map(|one| one.split_once('=').filter(|o| o.0 == self.name)?.1.parse().ok())
    }

    pub fn on(&self) -> bool {
        self.value() != 0
    }

    pub fn write(&self, value: u32) {
        registry::write_number(self.key, self.name, value);
    }

    /// From another app: the one it belongs to is told, if it is open.
    pub fn set(&self, value: u32) {
        self.write(value);
        let _ = unsafe { PostMessageW(Some(HWND_BROADCAST), changed_message(), WPARAM(0), LPARAM(0)) };
    }
}

pub fn changed_message() -> u32 {
    static MESSAGE: std::sync::LazyLock<u32> =
        std::sync::LazyLock::new(|| unsafe { RegisterWindowMessageW(w!("Akulav Fast Apps Settings")) });
    *MESSAGE
}

const fn switch(key: &'static str, name: &'static str, on: bool, title: &'static str, detail: &'static str) -> Setting {
    Setting { key, name, title, detail, default: on as u32, choices: &[] }
}

/// Of all apps. It is no switch of one app: the launcher shows it next to light and dark.
pub const GLASS: Setting = Setting {
    choices: &[("Charcoal", 0), ("Wallpaper", 1)],
    ..switch(
        registry::SUITE,
        "Glass",
        false,
        "Behind the windows",
        "Calm colours of its own, or your wallpaper as if seen through frosted glass.",
    )
};

const FILES: &str = "Software\\Akulav\\Fast Files";
pub const VIEW: Setting = Setting {
    choices: &[("List", 0), ("Pictures", 1)],
    ..switch(FILES, "Large", false, "View", "Ctrl+1 and Ctrl+2 switch it too.")
};
pub const HIDDEN: Setting =
    switch(FILES, "Hidden", false, "Hidden files", "Show them, a little paler. Ctrl+H does the same.");
pub const FOLDER_SIZES: Setting = switch(
    FILES,
    "FolderSizes",
    true,
    "Sizes of folders",
    "Shows how much is in each folder. Needs the instant search.",
);
pub const PREVIEW: Setting = switch(
    FILES,
    "Preview",
    false,
    "Preview",
    "Shows what is selected on the right: pictures, videos, documents, text. Alt+P does the same.",
);
pub const REOPEN: Setting =
    switch(FILES, "Reopen", false, "Open where you left off", "Starts with the tabs that were open last.");

pub const DIALOGS: Setting = switch(
    FILES,
    "Dialogs",
    true,
    "Open and Save in other programs",
    "Where a browser or another program asks for a file, Fast Files opens in place of Windows’ own window. That one is \
     still a click away, at the bottom left.",
);

const PHOTOS: &str = "Software\\Akulav\\Fast Photo Viewer";
pub const HDR: Setting = switch(PHOTOS, "Hdr", true, "HDR pictures", "Brighter than white, on a screen that can.");
pub const WHEEL_ZOOMS: Setting = Setting {
    choices: &[("Zoom", 1), ("Next", 0)],
    ..switch(PHOTOS, "WheelZooms", true, "Mouse wheel", "With Ctrl it does the other one.")
};
pub const FULL_SCREEN: Setting =
    switch(PHOTOS, "FullScreen", false, "Start in full screen", "Esc closes the app then.");
pub const BLACK: Setting = Setting {
    choices: &[("Theme", 0), ("Black", 1)],
    ..switch(PHOTOS, "Black", false, "Background", "What is around the picture.")
};

const VIDEOS: &str = "Software\\Akulav\\Fast Video Viewer";
pub const GO_ON: Setting =
    switch(VIDEOS, "GoOn", true, "Go on with the next video", "When a video ends, the next one in its folder starts.");
pub const LOOP: Setting =
    switch(VIDEOS, "Loop", false, "Again and again", "A video starts from the beginning when it ends.");

const TASKS: &str = "Software\\Akulav\\Fast Task Manager";
pub const PAUSE: Setting = Setting {
    default: 1000,
    choices: &[("Often", 500), ("Normal", 1000), ("Seldom", 4000)],
    ..switch(
        TASKS,
        "Pause",
        false,
        "How often it looks",
        "Twice a second, every second, or every four. While its window is minimized, it looks less often.",
    )
};
pub const GROUPED: Setting =
    switch(TASKS, "Grouped", true, "Group by app", "All processes of an app stand together, as one line.");
pub const EVERY_THREAD: Setting =
    switch(TASKS, "EveryThread", false, "Every thread", "A graph for each part of the processor, not one for all.");
pub const STAY_ON_TOP: Setting =
    switch(TASKS, "StayOnTop", false, "Always on top", "The window stays above all others.");

const START: &str = "Software\\Akulav\\Fast Start";
pub const START_ON: Setting = switch(
    START,
    "On",
    false,
    "The Windows key opens Fast Start",
    "And so does the Start button. Nothing in Windows is changed: turn this off and everything is as before.",
);
pub const START_REPLACES: Setting = switch(
    START,
    "Replace",
    true,
    "Do without Windows’ own Start menu and search",
    "Ends both, so that they take no memory, and Fast Start opens with Ctrl, Shift and Ctrl+Esc too. When this is off, \
     Shift with the key or the button, or Ctrl+Esc, opens Windows’ own menu.",
);
pub const START_FILES: Setting =
    switch(START, "Files", true, "Files in the search", "Below apps and settings. Needs the Fast Search service.");
pub const START_TASKS: Setting = switch(
    START,
    "Tasks",
    false,
    "Ctrl+Shift+Esc opens Fast Task Manager",
    "Instead of Windows’ own, for as long as Fast Start is on.",
);

const TASKBAR: &str = "Software\\Akulav\\Fast Taskbar";
pub const TASKBAR_ON: Setting = switch(
    TASKBAR,
    "On",
    false,
    "Use Fast Taskbar",
    "It lies where Windows’ own taskbar is, which is only hidden: turn this off and it is there again.",
);
pub const TASKBAR_PLACE: Setting = Setting {
    choices: &[("Left", 0), ("Middle", 1)],
    ..switch(TASKBAR, "Middle", true, "Where the apps are", "At the left edge, or in the middle.")
};
pub const TASKBAR_NAMES: Setting = switch(
    TASKBAR,
    "Names",
    false,
    "Names next to the icons",
    "The title of each open app’s window, while there is room.",
);
pub const TASKBAR_APART: Setting = Setting {
    choices: &[("One", 0), ("Each its own", 1)],
    ..switch(
        TASKBAR,
        "Apart",
        false,
        "Windows of the same app",
        "All behind one button, or a button for each window. Tabs inside a window stay with it: browsers don’t tell \
         Windows about them.",
    )
};
pub const TASKBAR_SCREENS: Setting = Setting {
    choices: &[("Main", 0), ("All", 1), ("Own", 2)],
    ..switch(
        TASKBAR,
        "Screens",
        false,
        "Apps on several screens",
        "Main: the taskbar of the main screen shows all open apps, the others those on their screen. All: each shows all. \
         Own: each only those on its screen.",
    )
};
pub const TASKBAR_SECONDS: Setting =
    switch(TASKBAR, "Seconds", false, "Seconds in the clock", "It is drawn once a second then.");
pub const TASKBAR_USAGE: Setting = switch(
    TASKBAR,
    "Usage",
    false,
    "How busy the PC is",
    "On the right: processor, graphics card and memory. A click opens Fast Task Manager.",
);
pub const TASKBAR_USAGE_LOOK: Setting = Setting {
    choices: &[("Rings", 0), ("Bars", 1), ("Graphs", 2)],
    ..switch(
        TASKBAR,
        "UsageLook",
        false,
        "How it shows that",
        "A ring for each, bars one above the other, or what it was in the last minute.",
    )
};

const NOTEPAD: &str = "Software\\Akulav\\Fast Notepad";
pub const WRAP: Setting =
    switch(NOTEPAD, "Wrap", true, "Long lines go on below", "As wide as the window. Alt+Z switches it too.");
pub const NUMBERS: Setting = switch(NOTEPAD, "Numbers", true, "Line numbers", "At the left of the text.");
pub const SPACES: Setting = switch(NOTEPAD, "Spaces", false, "Show spaces and tabs", "As small dots and arrows.");
pub const TAB: Setting = Setting {
    choices: &[("Tab", 0), ("2 spaces", 2), ("4 spaces", 4)],
    ..switch(NOTEPAD, "Tab", false, "The Tab key writes", "A file that is indented already goes on as it is.")
};
pub const KEEP: Setting = switch(
    NOTEPAD,
    "Keep",
    true,
    "Keep what isn’t saved",
    "Closed without a question, and everything is there again the next time. Otherwise it asks.",
);

pub const SETTINGS_INSTEAD: Setting = switch(
    "Software\\Akulav\\Fast Settings",
    "Instead",
    false,
    "Use it in place of Windows’ settings",
    "Win+I, the entries of the desktop’s menu and Fast Start open Fast Settings. Pages that are only in Windows still open \
     there. Nothing is removed: turn this off and everything is as before.",
);

/// The apps that have settings of this kind, each with a short name for its tab.
pub const ALL: &[(App, &str, &[Setting])] = &[
    (apps::FILES, "Files", &[VIEW, HIDDEN, FOLDER_SIZES, PREVIEW, REOPEN, DIALOGS]),
    (apps::PHOTOS, "Photos", &[HDR, WHEEL_ZOOMS, FULL_SCREEN, BLACK]),
    (apps::VIDEOS, "Videos", &[GO_ON, LOOP]),
    (apps::NOTEPAD, "Notepad", &[WRAP, NUMBERS, SPACES, TAB, KEEP]),
    (apps::TASKS, "Tasks", &[PAUSE, GROUPED, EVERY_THREAD, STAY_ON_TOP]),
    (apps::START, "Start", &[START_ON, START_REPLACES, START_FILES, START_TASKS]),
    (
        apps::TASKBAR,
        "Taskbar",
        &[
            TASKBAR_ON,
            TASKBAR_PLACE,
            TASKBAR_SCREENS,
            TASKBAR_APART,
            TASKBAR_NAMES,
            TASKBAR_SECONDS,
            TASKBAR_USAGE,
            TASKBAR_USAGE_LOOK,
        ],
    ),
    (apps::SETTINGS, "Settings", &[SETTINGS_INSTEAD]),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_belongs_to_its_app() {
        let mut seen = std::collections::HashSet::new();
        for (app, _, settings) in ALL {
            for s in *settings {
                assert_eq!(s.key, format!("Software\\Akulav\\{}", app.name));
                assert!(seen.insert((s.key, s.name)), "{} twice", s.name);
                assert!(s.choices.is_empty() || s.choices.iter().any(|c| c.1 == s.default), "{}", s.title);
            }
        }
    }
}
