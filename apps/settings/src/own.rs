//! The settings that are changed right here, without a window of Windows'. What is shown is always read from Windows, and
//! after a change it is read again: nothing is called changed that isn't.

use fast_common::hive::{self, Place, Value};
use fast_common::{registry, shell};
use windows::Win32::Foundation::*;
use windows::Win32::System::Power::*;
use windows::Win32::System::Registry::{HKEY_LOCAL_MACHINE, REG_DWORD};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, HSTRING};

/// Where Windows keeps it, and what Windows takes if there is nothing.
pub enum How {
    /// A number in the user's part of the registry.
    User(&'static str, &'static str, u32),
    /// The same as a text.
    Text(&'static str, &'static str, u32),
    /// For everybody on this PC: needs an administrator.
    Machine(&'static str, &'static str, u32),
    Code(fn() -> Option<u32>, fn(u32) -> bool),
}

pub enum Kind {
    /// The numbers for on and off.
    Switch(u32, u32),
    Pick(&'static [(u32, &'static str)]),
}

pub struct Own {
    /// For the process with an administrator's rights.
    pub id: &'static str,
    pub group: &'static str,
    pub name: &'static str,
    /// What people call it otherwise.
    pub words: &'static str,
    pub kind: Kind,
    pub how: How,
    pub note: &'static str,
}

use How::{Code, Machine, Text, User};
use Kind::{Pick, Switch};

pub const LOOK: &str = "Look";
const TASKBAR: &str = "Windows’ taskbar";
const EXPLORER: &str = "Explorer";
const MOUSE: &str = "Mouse";
const KEYBOARD: &str = "Keyboard";
const WINDOWS: &str = "Windows on the screen";
const POWER: &str = "Power";
const GAMES: &str = "Games";
const SYSTEM: &str = "System";
const PRIVACY: &str = "Privacy";
const SEE: &str = "Easier to see";
const HEAR: &str = "Easier to hear and to press";

const THEME: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";
const RECENT: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer";
const CONTENT: &str = r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
const OLD_MENU: &str = r"Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}";

const AGAIN: &str = "after signing in again";
const NEW: &str = "in windows opened from now on";
const ASKS: &str = "Windows asks for permission";
const RESTART: &str = "needs permission and a restart";

const MINUTES: &[(u32, &str)] = &[
    (60, "1 minute"),
    (120, "2 minutes"),
    (180, "3 minutes"),
    (300, "5 minutes"),
    (600, "10 minutes"),
    (900, "15 minutes"),
    (1200, "20 minutes"),
    (1800, "30 minutes"),
    (2700, "45 minutes"),
    (3600, "1 hour"),
    (7200, "2 hours"),
    (0, "Never"),
];
const BUTTON: &[(u32, &str)] =
    &[(0, "Do nothing"), (1, "Sleep"), (2, "Hibernate"), (3, "Shut down"), (4, "Screen off")];

const VIDEO: GUID = GUID::from_u128(0x7516b95f_f776_4464_8c53_06167f40cc99);
const VIDEO_OFF: GUID = GUID::from_u128(0x3c0bc021_c8a8_4e07_a973_6b14cbcb2b7e);
const SLEEP: GUID = GUID::from_u128(0x238c9fa8_0aad_41ed_83f4_97be242c8f20);
const SLEEP_AFTER: GUID = GUID::from_u128(0x29f6c1db_86da_48c5_9fdb_f2b67b1f44da);
const BUTTONS: GUID = GUID::from_u128(0x4f971e89_eebd_4455_a8de_9e59040e7347);
const POWER_BUTTON: GUID = GUID::from_u128(0x7648efa3_dd9c_4e3e_b566_50f929386280);
const LID: GUID = GUID::from_u128(0x5ca83367_6e45_459f_a27b_476b1d01c936);

const fn own(
    group: &'static str,
    id: &'static str,
    name: &'static str,
    words: &'static str,
    kind: Kind,
    how: How,
) -> Own {
    Own { id, group, name, words, kind, how, note: "" }
}

const fn noted(note: &'static str, own: Own) -> Own {
    let Own { id, group, name, words, kind, how, .. } = own;
    Own { id, group, name, words, kind, how, note }
}

const ON: Kind = Switch(1, 0);
/// Where the registry says what is *not* to be.
const NOT: Kind = Switch(0, 1);

pub static ALL: &[Own] = &[
    own(
        LOOK,
        "dark-apps",
        "Dark mode for apps",
        "theme light night black white colour color",
        NOT,
        User(THEME, "AppsUseLightTheme", 1),
    ),
    own(
        LOOK,
        "dark-windows",
        "Dark mode for the taskbar and menus",
        "theme light night black white colour color system",
        NOT,
        User(THEME, "SystemUsesLightTheme", 1),
    ),
    own(
        LOOK,
        "transparency",
        "Transparency",
        "transparent glass blur acrylic mica effects",
        ON,
        User(THEME, "EnableTransparency", 1),
    ),
    own(
        LOOK,
        "accent-bar",
        "Accent colour on title bars",
        "color window borders",
        ON,
        User(r"Software\Microsoft\Windows\DWM", "ColorPrevalence", 0),
    ),
    own(
        LOOK,
        "animations",
        "Animations",
        "effects motion animate controls",
        ON,
        Code(|| spi(SPI_GETCLIENTAREAANIMATION), |v| spi_pointer(SPI_SETCLIENTAREAANIMATION, v)),
    ),
    own(
        LOOK,
        "drag-full",
        "Show windows while moving them",
        "contents dragging outline performance",
        ON,
        Code(|| spi(SPI_GETDRAGFULLWINDOWS), |v| spi_number(SPI_SETDRAGFULLWINDOWS, v)),
    ),
    own(
        LOOK,
        "shadows",
        "Shadows under windows",
        "drop shadow effects performance",
        ON,
        Code(|| spi(SPI_GETDROPSHADOW), |v| spi_pointer(SPI_SETDROPSHADOW, v)),
    ),
    own(
        TASKBAR,
        "align",
        "Where the taskbar’s icons are",
        "alignment left centre center middle start button",
        Pick(&[(0, "Left"), (1, "Middle")]),
        User(ADVANCED, "TaskbarAl", 1),
    ),
    own(
        TASKBAR,
        "search-box",
        "Search on the taskbar",
        "searchbox hide box icon",
        Pick(&[(0, "Hidden"), (1, "Icon"), (3, "Icon and word"), (2, "Box")]),
        User(r"Software\Microsoft\Windows\CurrentVersion\Search", "SearchboxTaskbarMode", 2),
    ),
    own(TASKBAR, "task-view", "Task view button", "virtual desktops hide", ON, User(ADVANCED, "ShowTaskViewButton", 1)),
    own(TASKBAR, "seconds", "Seconds on the clock", "time tray", ON, User(ADVANCED, "ShowSecondsInSystemClock", 0)),
    own(
        TASKBAR,
        "combine",
        "Put a program’s windows together",
        "combine grouping labels buttons never",
        Pick(&[(0, "Always"), (1, "When it is full"), (2, "Never")]),
        User(ADVANCED, "TaskbarGlomLevel", 0),
    ),
    own(
        TASKBAR,
        "all-screens",
        "Taskbar on all screens",
        "monitors displays multiple second",
        ON,
        User(ADVANCED, "MMTaskbarEnabled", 1),
    ),
    own(
        TASKBAR,
        "end-task",
        "“End task” in the right-click menu",
        "kill close program taskbar developer",
        ON,
        User(
            r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced\TaskbarDeveloperSettings",
            "TaskbarEndTask",
            0,
        ),
    ),
    noted(
        NEW,
        own(
            EXPLORER,
            "extensions",
            "Show file extensions",
            "endings names known types hide .txt .exe",
            NOT,
            User(ADVANCED, "HideFileExt", 1),
        ),
    ),
    noted(
        NEW,
        own(
            EXPLORER,
            "hidden",
            "Show hidden files",
            "folders items invisible",
            Switch(1, 2),
            User(ADVANCED, "Hidden", 2),
        ),
    ),
    noted(
        NEW,
        own(
            EXPLORER,
            "system-files",
            "Show Windows’ protected files",
            "hide operating system files superhidden",
            ON,
            User(ADVANCED, "ShowSuperHidden", 0),
        ),
    ),
    noted(
        NEW,
        own(
            EXPLORER,
            "opens",
            "Explorer begins with",
            "launch open to home quick access this pc",
            Pick(&[(1, "This PC"), (2, "Home"), (3, "Downloads")]),
            User(ADVANCED, "LaunchTo", 2),
        ),
    ),
    noted(
        NEW,
        own(
            EXPLORER,
            "compact",
            "Less room between files",
            "compact view spacing",
            ON,
            User(ADVANCED, "UseCompactMode", 0),
        ),
    ),
    noted(
        NEW,
        own(
            EXPLORER,
            "check-boxes",
            "Boxes to tick files",
            "check boxes select items",
            ON,
            User(ADVANCED, "AutoCheckSelect", 0),
        ),
    ),
    noted(
        NEW,
        own(
            EXPLORER,
            "full-path",
            "Whole path in the title",
            "address folder title bar",
            ON,
            User(r"Software\Microsoft\Windows\CurrentVersion\Explorer\CabinetState", "FullPath", 0),
        ),
    ),
    noted(
        NEW,
        own(
            EXPLORER,
            "recent-files",
            "Show files used last",
            "recent history quick access home privacy",
            ON,
            User(RECENT, "ShowRecent", 1),
        ),
    ),
    noted(
        NEW,
        own(
            EXPLORER,
            "frequent",
            "Show folders used often",
            "frequent history quick access home privacy",
            ON,
            User(RECENT, "ShowFrequent", 1),
        ),
    ),
    noted(
        NEW,
        own(
            EXPLORER,
            "processes",
            "Each folder window by itself",
            "separate process launch folder windows crash",
            ON,
            User(ADVANCED, "SeparateProcess", 0),
        ),
    ),
    noted(
        AGAIN,
        own(
            EXPLORER,
            "old-menu",
            "The old right-click menu",
            "classic context menu windows 10 show more options",
            ON,
            Code(
                || {
                    (build() >= 22000)
                        .then(|| registry::read_text(&format!("{OLD_MENU}\\InprocServer32"), "").is_some() as u32)
                },
                |on| {
                    if on == 1 {
                        registry::write_text(&format!("{OLD_MENU}\\InprocServer32"), "", "");
                    } else {
                        registry::delete_key(OLD_MENU);
                    }
                    true
                },
            ),
        ),
    ),
    own(
        MOUSE,
        "speed",
        "Speed of the mouse pointer",
        "mouse sensitivity cursor faster slower",
        Pick(&[
            (1, "1 (slowest)"),
            (2, "2"),
            (4, "3"),
            (6, "4"),
            (8, "5"),
            (10, "6 (Windows’ own)"),
            (12, "7"),
            (14, "8"),
            (16, "9"),
            (18, "10"),
            (20, "11 (fastest)"),
        ]),
        Code(|| spi(SPI_GETMOUSESPEED), |v| spi_pointer(SPI_SETMOUSESPEED, v)),
    ),
    own(
        MOUSE,
        "acceleration",
        "Mouse acceleration",
        "enhance pointer precision games aim raw",
        ON,
        Code(
            || mouse().map(|m| (m[2] != 0) as u32),
            |on| {
                // what Windows' own window sets
                let mut to = if on == 1 { [6i32, 10, 1] } else { [0, 0, 0] };
                set(SPI_SETMOUSE, 0, to.as_mut_ptr().cast())
            },
        ),
    ),
    own(
        MOUSE,
        "swap",
        "Swap the left and right button",
        "primary left-handed",
        ON,
        Code(
            || Some((unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0) as u32),
            |v| spi_number(SPI_SETMOUSEBUTTONSWAP, v),
        ),
    ),
    own(
        MOUSE,
        "lines",
        "Lines one notch of the wheel scrolls",
        "mouse wheel scrolling speed",
        Pick(&[
            (1, "1"),
            (2, "2"),
            (3, "3 (Windows’ own)"),
            (4, "4"),
            (5, "5"),
            (7, "7"),
            (10, "10"),
            (u32::MAX, "A whole page"),
        ]),
        Code(|| spi(SPI_GETWHEELSCROLLLINES), |v| spi_number(SPI_SETWHEELSCROLLLINES, v)),
    ),
    own(
        MOUSE,
        "scroll-under",
        "Scroll what is under the pointer",
        "inactive windows hover wheel",
        Switch(2, 0),
        Code(|| spi(SPI_GETMOUSEWHEELROUTING), |v| spi_pointer(SPI_SETMOUSEWHEELROUTING, v)),
    ),
    own(
        MOUSE,
        "trails",
        "Trail behind the pointer",
        "mouse trails cursor",
        Pick(&[(0, "None"), (2, "Short"), (4, "Middle"), (7, "Long")]),
        Code(|| spi(SPI_GETMOUSETRAILS).map(|v| if v < 2 { 0 } else { v }), |v| spi_number(SPI_SETMOUSETRAILS, v)),
    ),
    own(
        MOUSE,
        "vanish",
        "Hide the pointer while typing",
        "mouse cursor",
        ON,
        Code(|| spi(SPI_GETMOUSEVANISH), |v| spi_pointer(SPI_SETMOUSEVANISH, v)),
    ),
    own(
        MOUSE,
        "sonar",
        "Show where the pointer is with Ctrl",
        "find locate mouse cursor circle",
        ON,
        Code(|| spi(SPI_GETMOUSESONAR), |v| spi_pointer(SPI_SETMOUSESONAR, v)),
    ),
    own(
        MOUSE,
        "snap-button",
        "Jump to the button in a dialog",
        "snap to default pointer mouse",
        ON,
        Code(|| spi(SPI_GETSNAPTODEFBUTTON), |v| spi_number(SPI_SETSNAPTODEFBUTTON, v)),
    ),
    own(
        KEYBOARD,
        "repeat",
        "How fast a held key repeats",
        "keyboard repeat rate speed",
        Pick(&[(0, "Slowest"), (8, "Slow"), (16, "Middle"), (24, "Fast"), (31, "Fastest")]),
        Code(|| spi(SPI_GETKEYBOARDSPEED), |v| spi_number(SPI_SETKEYBOARDSPEED, v)),
    ),
    own(
        KEYBOARD,
        "delay",
        "How long until a held key repeats",
        "keyboard repeat delay wait",
        Pick(&[(0, "Shortest"), (1, "Short"), (2, "Long"), (3, "Longest")]),
        Code(|| spi(SPI_GETKEYBOARDDELAY), |v| spi_number(SPI_SETKEYBOARDDELAY, v)),
    ),
    own(
        KEYBOARD,
        "sticky",
        "Sticky keys after five times Shift",
        "stickykeys shortcut popup beep games accessibility",
        ON,
        Code(
            || sticky().map(|s| (s.dwFlags.0 & SKF_HOTKEYACTIVE.0 != 0) as u32),
            |on| {
                let Some(mut keys) = sticky() else { return false };
                keys.dwFlags.0 = keys.dwFlags.0 & !SKF_HOTKEYACTIVE.0 | if on == 1 { SKF_HOTKEYACTIVE.0 } else { 0 };
                set(SPI_SETSTICKYKEYS, size_of::<STICKYKEYS>() as u32, (&raw mut keys).cast())
            },
        ),
    ),
    own(
        KEYBOARD,
        "print-screen",
        "Print Screen opens the snipping tool",
        "screenshot prtscn key screen capture",
        ON,
        User(r"Control Panel\Keyboard", "PrintScreenKeyForSnippingEnabled", 1),
    ),
    own(
        KEYBOARD,
        "underline",
        "Underline the letters for shortcuts",
        "access keys alt menu",
        ON,
        Code(|| spi(SPI_GETKEYBOARDCUES), |v| spi_pointer(SPI_SETKEYBOARDCUES, v)),
    ),
    own(
        WINDOWS,
        "snap",
        "Windows snap to the edges",
        "snapping arrange half screen drag side",
        ON,
        Code(|| spi(SPI_GETWINARRANGING), |v| spi_number(SPI_SETWINARRANGING, v)),
    ),
    own(
        WINDOWS,
        "snap-layouts",
        "Layouts over the maximize button",
        "snap hover flyout",
        ON,
        User(ADVANCED, "EnableSnapAssistFlyout", 1),
    ),
    own(
        WINDOWS,
        "snap-assist",
        "Suggest a window for the other half",
        "snap assist fill next to",
        ON,
        User(ADVANCED, "SnapAssist", 1),
    ),
    own(
        WINDOWS,
        "shake",
        "Shake a window to minimize the others",
        "aero title bar",
        NOT,
        User(ADVANCED, "DisallowShaking", 1),
    ),
    own(
        WINDOWS,
        "alt-tab",
        "Edge’s tabs in Alt+Tab",
        "multitasking browser switch",
        Pick(&[(0, "All"), (1, "The last 5"), (2, "The last 3"), (3, "None")]),
        User(ADVANCED, "MultiTaskingAltTabFilter", 3),
    ),
    own(
        POWER,
        "screen-off",
        "Turn the screen off after",
        "display monitor timeout idle plugged in",
        Pick(MINUTES),
        Code(|| power(&VIDEO, &VIDEO_OFF, false), |v| set_power(&VIDEO, &VIDEO_OFF, false, v)),
    ),
    own(
        POWER,
        "sleep",
        "Sleep after",
        "standby timeout idle plugged in",
        Pick(MINUTES),
        Code(|| power(&SLEEP, &SLEEP_AFTER, false), |v| set_power(&SLEEP, &SLEEP_AFTER, false, v)),
    ),
    own(
        POWER,
        "power-button",
        "The power button",
        "press shut down sleep hibernate",
        Pick(BUTTON),
        Code(|| power(&BUTTONS, &POWER_BUTTON, false), |v| set_power(&BUTTONS, &POWER_BUTTON, false, v)),
    ),
    own(
        POWER,
        "screen-off-battery",
        "On battery: turn the screen off after",
        "display monitor timeout idle laptop",
        Pick(MINUTES),
        Code(|| power(&VIDEO, &VIDEO_OFF, true), |v| set_power(&VIDEO, &VIDEO_OFF, true, v)),
    ),
    own(
        POWER,
        "sleep-battery",
        "On battery: sleep after",
        "standby timeout idle laptop",
        Pick(MINUTES),
        Code(|| power(&SLEEP, &SLEEP_AFTER, true), |v| set_power(&SLEEP, &SLEEP_AFTER, true, v)),
    ),
    own(
        POWER,
        "lid-battery",
        "On battery: closing the lid",
        "laptop close sleep nothing",
        Pick(BUTTON),
        Code(|| power(&BUTTONS, &LID, true), |v| set_power(&BUTTONS, &LID, true, v)),
    ),
    noted(
        ASKS,
        own(
            POWER,
            "fast-startup",
            "Fast startup",
            "hiberboot shut down boot hybrid",
            ON,
            Machine(r"SYSTEM\CurrentControlSet\Control\Session Manager\Power", "HiberbootEnabled", 1),
        ),
    ),
    own(
        GAMES,
        "game-mode",
        "Game mode",
        "gaming performance priority",
        ON,
        User(r"Software\Microsoft\GameBar", "AutoGameModeEnabled", 1),
    ),
    own(
        GAMES,
        "game-bar-button",
        "Game Bar with the controller’s button",
        "xbox guide gamepad",
        ON,
        User(r"Software\Microsoft\GameBar", "UseNexusForGameBarEnabled", 1),
    ),
    own(
        GAMES,
        "recording",
        "Record games in the background",
        "game dvr capture clips",
        ON,
        User(r"Software\Microsoft\Windows\CurrentVersion\GameDVR", "HistoricalCaptureEnabled", 0),
    ),
    noted(
        RESTART,
        own(
            GAMES,
            "gpu-scheduling",
            "Graphics card plans its own work",
            "hardware accelerated gpu scheduling hags",
            Switch(2, 1),
            Code(
                // without the value this PC can't do it, or leaves it to the driver
                || registry::number_of(HKEY_LOCAL_MACHINE, GRAPHICS, "HwSchMode"),
                |v| set_machine(GRAPHICS, "HwSchMode", v),
            ),
        ),
    ),
    own(
        SYSTEM,
        "clipboard",
        "Clipboard history",
        "win v copy paste",
        ON,
        User(r"Software\Microsoft\Clipboard", "EnableClipboardHistory", 0),
    ),
    own(
        SYSTEM,
        "autoplay",
        "Ask what to do with a stick or card",
        "autoplay autorun usb media",
        NOT,
        User(r"Software\Microsoft\Windows\CurrentVersion\Explorer\AutoplayHandlers", "DisableAutoplay", 0),
    ),
    own(
        SYSTEM,
        "storage-sense",
        "Windows clears temporary files by itself",
        "storage sense clean disk space recycle bin",
        ON,
        User(r"Software\Microsoft\Windows\CurrentVersion\StorageSense\Parameters\StoragePolicy", "01", 0),
    ),
    own(
        SYSTEM,
        "printer",
        "Windows chooses the default printer",
        "manage my default printer last used",
        NOT,
        User(r"Software\Microsoft\Windows NT\CurrentVersion\Windows", "LegacyDefaultPrinterMode", 0),
    ),
    noted(
        AGAIN,
        own(
            SYSTEM,
            "num-lock",
            "Num Lock on after signing in",
            "numlock keypad numbers startup",
            Switch(2, 0),
            Text(r"Control Panel\Keyboard", "InitialKeyboardIndicators", 0),
        ),
    ),
    noted(
        AGAIN,
        own(
            SYSTEM,
            "reopen",
            "Open programs again after a restart",
            "restart apps sign in automatically",
            ON,
            User(r"Software\Microsoft\Windows NT\CurrentVersion\Winlogon", "RestartApps", 0),
        ),
    ),
    noted(
        ASKS,
        own(
            SYSTEM,
            "long-paths",
            "Paths longer than 260 letters",
            "long path limit max_path developer",
            ON,
            Machine(r"SYSTEM\CurrentControlSet\Control\FileSystem", "LongPathsEnabled", 0),
        ),
    ),
    noted(
        RESTART,
        own(
            SYSTEM,
            "utc",
            "The PC’s own clock runs on UTC",
            "dual boot linux time wrong bios hardware clock",
            ON,
            Machine(r"SYSTEM\CurrentControlSet\Control\TimeZoneInformation", "RealTimeIsUniversal", 0),
        ),
    ),
    own(
        PRIVACY,
        "ad-number",
        "A number for advertisements",
        "advertising id personalised ads tracking",
        ON,
        User(r"Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo", "Enabled", 1),
    ),
    own(
        PRIVACY,
        "language-list",
        "Websites see your languages",
        "language list accept locally relevant content",
        NOT,
        User(r"Control Panel\International\User Profile", "HttpAcceptLanguageOptOut", 0),
    ),
    own(
        PRIVACY,
        "start-tracking",
        "Windows remembers which programs you start",
        "track app launches most used search",
        ON,
        User(ADVANCED, "Start_TrackProgs", 1),
    ),
    own(
        PRIVACY,
        "settings-suggestions",
        "Suggestions in Windows’ settings",
        "ads suggested content tips",
        ON,
        User(CONTENT, "SubscribedContent-338393Enabled", 1),
    ),
    own(
        PRIVACY,
        "tailored",
        "Tips that use your diagnostic data",
        "tailored experiences personalised offers",
        ON,
        User(r"Software\Microsoft\Windows\CurrentVersion\Privacy", "TailoredExperiencesWithDiagnosticDataEnabled", 1),
    ),
    own(
        PRIVACY,
        "typing-data",
        "Microsoft learns how you write",
        "inking typing personalization diagnostics",
        ON,
        User(r"Software\Microsoft\Input\TIPC", "Enabled", 0),
    ),
    own(
        PRIVACY,
        "speech-online",
        "Speech is understood online",
        "voice speech recognition microphone cloud",
        ON,
        User(r"Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy", "HasAccepted", 0),
    ),
    own(
        PRIVACY,
        "web-search",
        "Results from the internet in Windows’ search",
        "bing web search start menu",
        ON,
        User(r"Software\Microsoft\Windows\CurrentVersion\Search", "BingSearchEnabled", 1),
    ),
    noted(
        AGAIN,
        own(
            SEE,
            "text-size",
            "Size of texts",
            "larger text scale font bigger accessibility",
            Pick(&[
                (100, "As usual"),
                (110, "110 %"),
                (120, "120 %"),
                (130, "130 %"),
                (150, "150 %"),
                (175, "175 %"),
                (200, "200 %"),
                (225, "225 %"),
            ]),
            User(r"Software\Microsoft\Accessibility", "TextScaleFactor", 100),
        ),
    ),
    noted(
        AGAIN,
        own(
            SEE,
            "colour-filter",
            "Colour filter",
            "color blind filter greyscale invert accessibility",
            ON,
            User(r"Software\Microsoft\ColorFiltering", "Active", 0),
        ),
    ),
    noted(
        AGAIN,
        own(
            SEE,
            "colour-filter-kind",
            "What the colour filter does",
            "color blind greyscale invert deuteranopia protanopia tritanopia",
            Pick(&[
                (0, "Only greys"),
                (1, "Turned around"),
                (2, "Greys, turned around"),
                (3, "For weak green"),
                (4, "For weak red"),
                (5, "For weak blue and yellow"),
            ]),
            User(r"Software\Microsoft\ColorFiltering", "FilterType", 0),
        ),
    ),
    own(
        SEE,
        "cursor-width",
        "Width of the line where you write",
        "text cursor caret thickness accessibility",
        Pick(&[(1, "As usual"), (2, "2"), (3, "3"), (5, "5"), (10, "10"), (20, "20")]),
        Code(|| spi(SPI_GETCARETWIDTH), |v| spi_pointer(SPI_SETCARETWIDTH, v)),
    ),
    own(
        SEE,
        "message-time",
        "How long notifications stay",
        "toast duration seconds dismiss accessibility",
        Pick(&[
            (5, "5 seconds"),
            (7, "7 seconds"),
            (15, "15 seconds"),
            (30, "30 seconds"),
            (60, "1 minute"),
            (300, "5 minutes"),
        ]),
        Code(|| spi(SPI_GETMESSAGEDURATION), |v| spi_pointer(SPI_SETMESSAGEDURATION, v)),
    ),
    own(
        SEE,
        "scroll-bars",
        "Scroll bars stay as wide as they are",
        "always show scrollbars hide dynamic accessibility",
        NOT,
        User(r"Control Panel\Accessibility", "DynamicScrollbars", 1),
    ),
    own(
        HEAR,
        "one-ear",
        "The same sound in both ears",
        "mono audio stereo hearing accessibility",
        ON,
        User(r"Software\Microsoft\Multimedia\Audio", "AccessibilityMonoMixState", 0),
    ),
    own(
        HEAR,
        "flash",
        "Flash when Windows makes a sound",
        "visual alert sound sentry deaf hearing accessibility",
        ON,
        Code(|| spi(SPI_GETSHOWSOUNDS), |v| spi_number(SPI_SETSHOWSOUNDS, v)),
    ),
    own(
        HEAR,
        "click-lock",
        "Drag without holding the button",
        "clicklock mouse hold accessibility",
        ON,
        Code(|| spi(SPI_GETMOUSECLICKLOCK), |v| spi_pointer(SPI_SETMOUSECLICKLOCK, v)),
    ),
    own(
        HEAR,
        "double-click",
        "Time for a double click",
        "mouse double click speed slower faster",
        Pick(&[(250, "Short"), (400, "A little shorter"), (500, "As usual"), (700, "Longer"), (900, "Longest")]),
        Code(|| Some(unsafe { GetDoubleClickTime() }), |v| spi_number(SPI_SETDOUBLECLICKTIME, v)),
    ),
    own(
        HEAR,
        "key-sound",
        "A sound for Caps Lock, Num Lock and Scroll Lock",
        "toggle keys beep accessibility",
        ON,
        Code(
            || toggle_keys().map(|k| (k.dwFlags & 1 != 0) as u32),
            |on| {
                let Some(mut keys) = toggle_keys() else { return false };
                keys.dwFlags = keys.dwFlags & !1 | on;
                set(SPI_SETTOGGLEKEYS, size_of::<TOGGLEKEYS>() as u32, (&raw mut keys).cast())
            },
        ),
    ),
];

const GRAPHICS: &str = r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers";

impl Own {
    /// What it is set to. None if this PC has no such thing.
    pub fn read(&self) -> Option<u32> {
        match self.how {
            User(key, name, default) => Some(registry::read_number(key, name).unwrap_or(default)),
            // Windows puts a large number before it for the screen where one signs in
            Text(key, name, default) => {
                Some(registry::read_text(key, name).and_then(|t| t.parse::<u32>().ok()).map_or(default, |v| v & 0xFFFF))
            }
            Machine(key, name, default) => Some(registry::number_of(HKEY_LOCAL_MACHINE, key, name).unwrap_or(default)),
            Code(read, _) => read(),
        }
    }

    fn allowed(&self, value: u32) -> bool {
        match self.kind {
            Switch(on, off) => value == on || value == off,
            Pick(all) => all.iter().any(|c| c.0 == value),
        }
    }

    /// Needs an administrator.
    fn machine(&self) -> bool {
        matches!(self.how, Machine(..)) || self.id == "gpu-scheduling"
    }

    /// Returns when it is done; Windows may ask the user meanwhile. False if it is not as wanted afterwards.
    pub fn write(&self, value: u32) -> bool {
        if !self.allowed(value) {
            return false;
        }
        if self.machine() && !shell::elevated() {
            let Ok(program) = std::env::current_exe() else { return false };
            shell::run_elevated(&program, &format!("--set {} {value}", self.id));
        } else {
            match self.how {
                User(key, name, _) => registry::write_number(key, name, value),
                Text(key, name, _) => registry::write_text(key, name, &value.to_string()),
                Machine(key, name, _) => drop(set_machine(key, name, value)),
                Code(_, write) => drop(write(value)),
            }
        }
        if let User(key, ..) = self.how {
            tell_windows(key == THEME || key.ends_with("DWM"));
        }
        self.read() == Some(value)
    }

    /// The words for a value.
    pub fn words_for(&self, value: u32) -> String {
        match self.kind {
            Switch(on, _) => if value == on { "On" } else { "Off" }.into(),
            Pick(all) => match all.iter().find(|c| c.0 == value) {
                Some((_, words)) => words.to_string(),
                None if self.group == POWER => format!("{} minutes", value.div_ceil(60)),
                None => value.to_string(),
            },
        }
    }
}

/// The process with an administrator's rights: one setting from the list, and only what it can be set to.
pub fn obey(id: &str, value: &str) -> i32 {
    let own = ALL.iter().find(|o| o.id == id && o.machine());
    match (own, value.parse()) {
        (Some(own), Ok(value)) if shell::elevated() && own.write(value) => 0,
        _ => 1,
    }
}

// ---- Windows ----

fn build() -> u32 {
    let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    registry::text_of(HKEY_LOCAL_MACHINE, key, "CurrentBuildNumber").and_then(|t| t.parse().ok()).unwrap_or(0)
}

fn set_machine(key: &str, name: &str, value: u32) -> bool {
    let value = Value { name: name.into(), kind: REG_DWORD.0, data: value.to_le_bytes().to_vec() };
    hive::set(&Place::new(hive::MACHINE, key), &value).is_ok()
}

fn spi(what: SYSTEM_PARAMETERS_INFO_ACTION) -> Option<u32> {
    let mut value = 0u32;
    let none = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    unsafe { SystemParametersInfoW(what, 0, Some((&raw mut value).cast()), none) }.ok()?;
    Some(value)
}

/// Writes it down for the next time as well, and tells the other programs.
fn set(what: SYSTEM_PARAMETERS_INFO_ACTION, number: u32, pointer: *mut core::ffi::c_void) -> bool {
    unsafe { SystemParametersInfoW(what, number, Some(pointer), SPIF_UPDATEINIFILE | SPIF_SENDCHANGE) }.is_ok()
}

fn spi_number(what: SYSTEM_PARAMETERS_INFO_ACTION, value: u32) -> bool {
    set(what, value, std::ptr::null_mut())
}

/// Some take the number in the place of the pointer.
fn spi_pointer(what: SYSTEM_PARAMETERS_INFO_ACTION, value: u32) -> bool {
    set(what, 0, std::ptr::without_provenance_mut(value as usize))
}

fn mouse() -> Option<[i32; 3]> {
    let mut all = [0i32; 3];
    let none = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    unsafe { SystemParametersInfoW(SPI_GETMOUSE, 0, Some(all.as_mut_ptr().cast()), none) }.ok()?;
    Some(all)
}

fn sticky() -> Option<STICKYKEYS> {
    let size = size_of::<STICKYKEYS>() as u32;
    let mut keys = STICKYKEYS { cbSize: size, ..Default::default() };
    let none = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    unsafe { SystemParametersInfoW(SPI_GETSTICKYKEYS, size, Some((&raw mut keys).cast()), none) }.ok()?;
    Some(keys)
}

fn toggle_keys() -> Option<TOGGLEKEYS> {
    let size = size_of::<TOGGLEKEYS>() as u32;
    let mut keys = TOGGLEKEYS { cbSize: size, ..Default::default() };
    let none = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
    unsafe { SystemParametersInfoW(SPI_GETTOGGLEKEYS, size, Some((&raw mut keys).cast()), none) }.ok()?;
    Some(keys)
}

/// The power plan in use.
fn plan() -> Option<GUID> {
    let mut plan: *mut GUID = std::ptr::null_mut();
    unsafe {
        PowerGetActiveScheme(None, &mut plan).ok().ok()?;
        let copy = *plan;
        let _ = LocalFree(Some(HLOCAL(plan.cast())));
        Some(copy)
    }
}

fn has_battery() -> bool {
    let mut power = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut power) }.is_ok() && power.BatteryFlag & 128 == 0
}

fn power(group: &GUID, what: &GUID, battery: bool) -> Option<u32> {
    if battery && !has_battery() {
        return None;
    }
    let (plan, mut value) = (plan()?, 0u32);
    let (plan, group, what) = (Some(&raw const plan), Some(&raw const *group), Some(&raw const *what));
    let read = match battery {
        true => WIN32_ERROR(unsafe { PowerReadDCValueIndex(None, plan, group, what, &mut value) }),
        false => unsafe { PowerReadACValueIndex(None, plan, group, what, &mut value) },
    };
    read.is_ok().then_some(value)
}

fn set_power(group: &GUID, what: &GUID, battery: bool, value: u32) -> bool {
    let Some(plan) = plan() else { return false };
    let (plan, group, what) = (&raw const plan, Some(&raw const *group), Some(&raw const *what));
    unsafe {
        let written = match battery {
            true => WIN32_ERROR(PowerWriteDCValueIndex(None, plan, group, what, value)),
            false => PowerWriteACValueIndex(None, plan, group, what, value),
        };
        // it counts once the plan is chosen again
        written.is_ok() && PowerSetActiveScheme(None, Some(plan)).is_ok()
    }
}

/// Explorer, the taskbar and other programs look again at what changed.
fn tell_windows(colours: bool) {
    for what in if colours { &["ImmersiveColorSet"][..] } else { &["TraySettings", "Policy"] } {
        let what = HSTRING::from(*what);
        let (words, flags) = (LPARAM(what.as_ptr() as isize), SMTO_ABORTIFHUNG);
        unsafe { SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), words, flags, 200, None) };
    }
    if !colours {
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list() {
        for (i, own) in ALL.iter().enumerate() {
            assert!(!ALL[..i].iter().any(|o| o.id == own.id || o.name == own.name), "{} is there twice", own.id);
            assert!(own.id.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'));
            if let Pick(all) = own.kind {
                assert!(all.len() > 1);
            }
            assert_eq!(own.machine(), own.note == ASKS || own.note == RESTART, "{}", own.id);
        }
        // one group after the other
        let mut groups: Vec<&str> = ALL.iter().map(|o| o.group).collect();
        groups.dedup();
        let all = groups.len();
        groups.sort();
        groups.dedup();
        assert_eq!(groups.len(), all);
    }

    /// Only looks: most of them are on any PC.
    #[test]
    fn they_can_be_read() {
        let missing: Vec<&str> = ALL.iter().filter(|o| o.read().is_none()).map(|o| o.id).collect();
        assert!(
            missing.iter().all(|m| m.ends_with("battery") || ["old-menu", "gpu-scheduling"].contains(m)),
            "{missing:?}"
        );
    }

    #[test]
    fn what_is_refused() {
        assert_eq!(obey("dark-apps", "0"), 1); // needs no administrator
        assert_eq!(obey("long-paths", "7"), 1);
        assert_eq!(obey("long-paths", "x"), 1);
        assert_eq!(obey("nothing", "1"), 1);
        assert!(!ALL[0].write(5));
    }

    /// With a value of its own.
    #[test]
    fn there_and_back() {
        const PLACE: &str = "Software\\Akulav\\Test settings";
        let own = own(LOOK, "test", "Test", "", NOT, User(PLACE, "value", 1));
        assert_eq!(own.read(), Some(1));
        assert!(own.write(0));
        assert_eq!((own.read(), own.words_for(0), own.words_for(1)), (Some(0), "On".into(), "Off".into()));
        registry::delete_key(PLACE);
        assert_eq!(own.read(), Some(1));
    }
}
