//! What can be turned off in Windows, and what that costs. Only switches that are known to do something: nothing that
//! protects the PC (Defender, updates, the firewall, questions for permission) is in here, and nothing that only
//! promises to make it faster.

/// What a registry value is to hold.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Data {
    Number(u32),
    Text(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    /// A value in the registry: for the whole PC or for this user, the key, its name, and what it is to be.
    Value(bool, &'static str, &'static str, Data),
    /// A service that no longer starts.
    Service(&'static str),
    /// A task of Windows' that no longer runs.
    Task(&'static str),
}

impl Part {
    /// Only an administrator changes it.
    pub fn machine(&self) -> bool {
        !matches!(self, Part::Value(false, ..))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Advice {
    /// Nobody misses it.
    Yes,
    /// Some use it: the words say what for.
    Yours,
}

/// When it can be seen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seen {
    Now,
    SignIn,
}

#[derive(Debug)]
pub struct Tweak {
    /// Under this name the values from before are kept: never change it.
    pub id: &'static str,
    pub group: &'static str,
    pub title: &'static str,
    pub what: &'static str,
    pub advice: Advice,
    pub seen: Seen,
    pub parts: &'static [Part],
}

pub const ADS: &str = "Ads and suggestions";
pub const PRIVACY: &str = "What Windows sends and remembers";
pub const AI: &str = "Copilot and AI";
pub const SPEED: &str = "Running in the background";
pub const GROUPS: [&str; 4] = [ADS, PRIVACY, AI, SPEED];

const CONTENT: &str = r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";

const fn user(key: &'static str, name: &'static str, number: u32) -> Part {
    Part::Value(false, key, name, Data::Number(number))
}
const fn machine(key: &'static str, name: &'static str, number: u32) -> Part {
    Part::Value(true, key, name, Data::Number(number))
}

use Advice::{Yes, Yours};
use Seen::{Now, SignIn};

pub const ALL: &[Tweak] = &[
    Tweak {
        id: "apps-by-themselves",
        group: ADS,
        title: "Apps that install themselves",
        what: "Windows puts games and partners’ apps into the Start menu without asking. This stops it.",
        advice: Yes,
        seen: Now,
        parts: &[
            user(CONTENT, "SilentInstalledAppsEnabled", 0),
            user(CONTENT, "PreInstalledAppsEnabled", 0),
            user(CONTENT, "OemPreInstalledAppsEnabled", 0),
        ],
    },
    Tweak {
        id: "start-suggestions",
        group: ADS,
        title: "Suggestions in the Start menu",
        what: "Recommended apps, tips and websites between your own ones.",
        advice: Yes,
        seen: SignIn,
        parts: &[
            user(CONTENT, "SubscribedContent-338388Enabled", 0),
            user(CONTENT, "SystemPaneSuggestionsEnabled", 0),
            user(ADVANCED, "Start_IrisRecommendations", 0),
            user(ADVANCED, "Start_AccountNotifications", 0),
        ],
    },
    Tweak {
        id: "tips",
        group: ADS,
        title: "Tips and tricks as notifications",
        what: "“Get even more out of Windows”, and the like.",
        advice: Yes,
        seen: Now,
        parts: &[user(CONTENT, "SubscribedContent-338389Enabled", 0), user(CONTENT, "SoftLandingEnabled", 0)],
    },
    Tweak {
        id: "settings-suggestions",
        group: ADS,
        title: "Suggestions in Windows’ settings",
        what: "Offers for Microsoft 365, OneDrive and others on the pages of the settings.",
        advice: Yes,
        seen: Now,
        parts: &[
            user(CONTENT, "SubscribedContent-338393Enabled", 0),
            user(CONTENT, "SubscribedContent-353694Enabled", 0),
            user(CONTENT, "SubscribedContent-353696Enabled", 0),
        ],
    },
    Tweak {
        id: "finish-setup",
        group: ADS,
        title: "“Let’s finish setting up your PC”",
        what: "The full screen after an update that wants you to use more of Microsoft’s services.",
        advice: Yes,
        seen: Now,
        parts: &[
            user(r"Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement", "ScoobeSystemSettingEnabled", 0),
            user(CONTENT, "SubscribedContent-310093Enabled", 0),
        ],
    },
    Tweak {
        id: "lock-screen-facts",
        group: ADS,
        title: "Fun facts on the lock screen",
        what: "Texts and links over the picture. The picture itself stays.",
        advice: Yes,
        seen: Now,
        parts: &[
            user(CONTENT, "RotatingLockScreenOverlayEnabled", 0),
            user(CONTENT, "SubscribedContent-338387Enabled", 0),
        ],
    },
    Tweak {
        id: "explorer-ads",
        group: ADS,
        title: "Offers in Explorer",
        what: "Explorer shows messages from OneDrive and other services above your files.",
        advice: Yes,
        seen: Now,
        parts: &[user(ADVANCED, "ShowSyncProviderNotifications", 0)],
    },
    Tweak {
        id: "web-in-search",
        group: ADS,
        title: "The web in Windows’ search",
        what: "What you type into Windows’ own search goes to Bing. Without this it only looks on your PC.",
        advice: Yes,
        seen: SignIn,
        parts: &[
            user(r"Software\Microsoft\Windows\CurrentVersion\Search", "BingSearchEnabled", 0),
            user(r"Software\Microsoft\Windows\CurrentVersion\SearchSettings", "IsDynamicSearchBoxEnabled", 0),
        ],
    },
    Tweak {
        id: "widgets",
        group: ADS,
        title: "Widgets with news",
        what: "The board with weather, news and ads, and what runs for it. Weather on the taskbar goes too.",
        advice: Yours,
        seen: SignIn,
        parts: &[machine(r"SOFTWARE\Policies\Microsoft\Dsh", "AllowNewsAndInterests", 0)],
    },
    // ---- privacy ----
    Tweak {
        id: "advertising-id",
        group: PRIVACY,
        title: "The advertising ID",
        what: "A number by which apps recognise you, to show ads that fit.",
        advice: Yes,
        seen: Now,
        parts: &[user(r"Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo", "Enabled", 0)],
    },
    Tweak {
        id: "tailored",
        group: PRIVACY,
        title: "Offers made from diagnostic data",
        what: "Microsoft uses what it learns about your PC for tips and ads.",
        advice: Yes,
        seen: Now,
        parts: &[user(
            r"Software\Microsoft\Windows\CurrentVersion\Privacy",
            "TailoredExperiencesWithDiagnosticDataEnabled",
            0,
        )],
    },
    Tweak {
        id: "typing",
        group: PRIVACY,
        title: "Collecting what you type and write",
        what: "Words you type or write by hand are kept to improve the suggestions, and samples go to Microsoft.",
        advice: Yes,
        seen: Now,
        parts: &[
            user(r"Software\Microsoft\Input\TIPC", "Enabled", 0),
            user(r"Software\Microsoft\InputPersonalization", "RestrictImplicitTextCollection", 1),
            user(r"Software\Microsoft\InputPersonalization", "RestrictImplicitInkCollection", 1),
            user(r"Software\Microsoft\InputPersonalization\TrainedDataStore", "HarvestContacts", 0),
        ],
    },
    Tweak {
        id: "languages",
        group: PRIVACY,
        title: "Telling websites your languages",
        what: "Websites can read the list of languages set up in Windows.",
        advice: Yes,
        seen: Now,
        parts: &[user(r"Control Panel\International\User Profile", "HttpAcceptLanguageOptOut", 1)],
    },
    Tweak {
        id: "feedback",
        group: PRIVACY,
        title: "“How likely are you to recommend Windows?”",
        what: "Windows no longer asks for your opinion.",
        advice: Yes,
        seen: Now,
        parts: &[user(r"Software\Microsoft\Siuf\Rules", "NumberOfSIUFInPeriod", 0)],
    },
    Tweak {
        id: "diagnostics",
        group: PRIVACY,
        title: "Optional diagnostic data",
        what: "Only what Windows needs for updates is sent, not which apps and websites you use. The settings then say that \
               your organization manages this.",
        advice: Yes,
        seen: Now,
        parts: &[
            machine(r"SOFTWARE\Policies\Microsoft\Windows\DataCollection", "AllowTelemetry", 1),
            machine(r"SOFTWARE\Policies\Microsoft\Windows\DataCollection", "DoNotShowFeedbackNotifications", 1),
        ],
    },
    Tweak {
        id: "activity",
        group: PRIVACY,
        title: "The history of what you did",
        what: "Windows keeps which files and apps you opened, and can send that to your account.",
        advice: Yes,
        seen: Now,
        parts: &[
            machine(r"SOFTWARE\Policies\Microsoft\Windows\System", "PublishUserActivities", 0),
            machine(r"SOFTWARE\Policies\Microsoft\Windows\System", "UploadUserActivities", 0),
        ],
    },
    Tweak {
        id: "programme-tasks",
        group: PRIVACY,
        title: "Reports on how Windows is used",
        what: "Tasks that gather how you use Windows and its disks, and send it.",
        advice: Yes,
        seen: Now,
        parts: &[
            Part::Task(r"\Microsoft\Windows\Customer Experience Improvement Program\Consolidator"),
            Part::Task(r"\Microsoft\Windows\Customer Experience Improvement Program\UsbCeip"),
            Part::Task(r"\Microsoft\Windows\DiskDiagnostic\Microsoft-Windows-DiskDiagnosticDataCollector"),
            Part::Task(r"\Microsoft\Windows\Feedback\Siuf\DmClient"),
            Part::Task(r"\Microsoft\Windows\Feedback\Siuf\DmClientOnScenarioDownload"),
        ],
    },
    Tweak {
        id: "launches",
        group: PRIVACY,
        title: "Counting which apps you start",
        what: "Windows’ own Start menu then can’t show the ones you use most. Fast Start counts for itself.",
        advice: Yours,
        seen: Now,
        parts: &[user(ADVANCED, "Start_TrackProgs", 0)],
    },
    Tweak {
        id: "speech",
        group: PRIVACY,
        title: "Speech recognition over the internet",
        what: "What you say is sent to Microsoft to be understood. Without it, typing by voice (Win+H) doesn’t work.",
        advice: Yours,
        seen: Now,
        parts: &[user(r"Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy", "HasAccepted", 0)],
    },
    Tweak {
        id: "error-reports",
        group: PRIVACY,
        title: "Reports about crashed programs",
        what: "Nothing about crashes is written down or sent any more. That also makes it harder to find out why.",
        advice: Yours,
        seen: Now,
        parts: &[machine(r"SOFTWARE\Microsoft\Windows\Windows Error Reporting", "Disabled", 1)],
    },
    // ---- AI ----
    Tweak {
        id: "copilot-button",
        group: AI,
        title: "The Copilot button",
        what: "On Windows’ own taskbar. The app itself is on the page “Apps”.",
        advice: Yes,
        seen: Now,
        parts: &[user(ADVANCED, "ShowCopilotButton", 0)],
    },
    Tweak {
        id: "recall",
        group: AI,
        title: "Recall",
        what: "On some PCs, Windows takes pictures of the screen again and again, to search in them later.",
        advice: Yes,
        seen: SignIn,
        parts: &[
            machine(r"SOFTWARE\Policies\Microsoft\Windows\WindowsAI", "DisableAIDataAnalysis", 1),
            machine(r"SOFTWARE\Policies\Microsoft\Windows\WindowsAI", "AllowRecallEnablement", 0),
        ],
    },
    Tweak {
        id: "click-to-do",
        group: AI,
        title: "Click to Do",
        what: "Windows key and a click offers what AI can do with the text or picture there.",
        advice: Yours,
        seen: SignIn,
        parts: &[machine(r"SOFTWARE\Policies\Microsoft\Windows\WindowsAI", "DisableClickToDo", 1)],
    },
    Tweak {
        id: "edge-sidebar",
        group: AI,
        title: "The sidebar in Edge",
        what: "With Copilot and shopping tips. Edge then says that your organization manages it.",
        advice: Yours,
        seen: Now,
        parts: &[machine(r"SOFTWARE\Policies\Microsoft\Edge", "HubsSidebarEnabled", 0)],
    },
    // ---- background ----
    Tweak {
        id: "telemetry-service",
        group: SPEED,
        title: "The service for diagnostic data",
        what: "“Connected User Experiences and Telemetry”: runs all the time, gathers and sends.",
        advice: Yes,
        seen: Now,
        parts: &[Part::Service("DiagTrack")],
    },
    Tweak {
        id: "sharing-updates",
        group: SPEED,
        title: "Sending updates to other PCs",
        what: "Your internet connection is used to give strangers the updates you downloaded. Yours still arrive.",
        advice: Yes,
        seen: Now,
        parts: &[machine(r"SOFTWARE\Policies\Microsoft\Windows\DeliveryOptimization", "DODownloadMode", 0)],
    },
    Tweak {
        id: "shop-demo",
        group: SPEED,
        title: "Demo mode for shops",
        what: "For PCs on display in a store.",
        advice: Yes,
        seen: Now,
        parts: &[Part::Service("RetailDemo")],
    },
    Tweak {
        id: "offline-maps",
        group: SPEED,
        title: "Updating offline maps",
        what: "Starts with Windows, even if no map was ever downloaded. Only for apps that use such maps.",
        advice: Yes,
        seen: Now,
        parts: &[Part::Service("MapsBroker")],
    },
    Tweak {
        id: "recording",
        group: SPEED,
        title: "Recording games in the background",
        what: "Takes graphics power while you play. Without it, the last minutes of a game can’t be saved afterwards.",
        advice: Yes,
        seen: Now,
        parts: &[
            user(r"Software\Microsoft\Windows\CurrentVersion\GameDVR", "AppCaptureEnabled", 0),
            user(r"Software\Microsoft\Windows\CurrentVersion\GameDVR", "HistoricalCaptureEnabled", 0),
            user(r"System\GameConfigStore", "GameDVR_Enabled", 0),
        ],
    },
    Tweak {
        id: "edge-background",
        group: SPEED,
        title: "Edge while it is closed",
        what: "Edge starts with Windows and stays after you close it, to open faster. Edge then says that your organization \
               manages it.",
        advice: Yours,
        seen: SignIn,
        parts: &[
            machine(r"SOFTWARE\Policies\Microsoft\Edge", "StartupBoostEnabled", 0),
            machine(r"SOFTWARE\Policies\Microsoft\Edge", "BackgroundModeEnabled", 0),
        ],
    },
    Tweak {
        id: "media-sharing",
        group: SPEED,
        title: "Windows Media Player in the network",
        what: "Offers your music and films to televisions at home. Other programs for that don’t need it.",
        advice: Yours,
        seen: Now,
        parts: &[Part::Service("WMPNetworkSvc")],
    },
    Tweak {
        id: "fax",
        group: SPEED,
        title: "Fax",
        what: "Only needed to send faxes from this PC.",
        advice: Yours,
        seen: Now,
        parts: &[Part::Service("Fax")],
    },
    Tweak {
        id: "fast-startup",
        group: SPEED,
        title: "Shutting down only halfway",
        what: "“Fast startup” keeps a part of Windows on the disk instead of ending it. Without it, shutting down helps \
               against problems as a restart does; starting takes some seconds longer.",
        advice: Yours,
        seen: Now,
        parts: &[machine(r"SYSTEM\CurrentControlSet\Control\Session Manager\Power", "HiberbootEnabled", 0)],
    },
    Tweak {
        id: "menu-delay",
        group: SPEED,
        title: "Waiting before a menu opens",
        what: "Menus inside of menus open after a tenth of a second instead of nearly half a second.",
        advice: Yours,
        seen: SignIn,
        parts: &[Part::Value(false, r"Control Panel\Desktop", "MenuShowDelay", Data::Text("100"))],
    },
];

pub fn find(id: &str) -> Option<&'static Tweak> {
    ALL.iter().find(|t| t.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list() {
        for (i, tweak) in ALL.iter().enumerate() {
            assert!(!ALL[..i].iter().any(|t| t.id == tweak.id), "{} is there twice", tweak.id);
            assert!(tweak.id.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'), "{}", tweak.id);
            assert!(GROUPS.contains(&tweak.group) && !tweak.parts.is_empty());
            for part in tweak.parts {
                let Part::Value(whole, key, _, data) = part else { continue };
                // the process with an administrator's rights is only ever given numbers
                assert!(!whole || matches!(data, Data::Number(_)), "{}", tweak.id);
                // there a user may not write without an administrator
                assert!(*whole || !key.to_lowercase().contains("policies"), "{}", tweak.id);
            }
        }
        // one value belongs to one line only, or putting one back would change the other
        let all: Vec<&Part> = ALL.iter().flat_map(|t| t.parts).collect();
        for (i, part) in all.iter().enumerate() {
            let same = |other: &&&Part| match (part, other) {
                (Part::Value(a, b, c, _), Part::Value(x, y, z, _)) => {
                    a == x && b.eq_ignore_ascii_case(y) && c.eq_ignore_ascii_case(z)
                }
                (a, b) => a == *b,
            };
            assert!(!all[..i].iter().any(|o| same(&o)), "{part:?} is there twice");
        }
    }

    #[test]
    fn nothing_that_protects() {
        for part in ALL.iter().flat_map(|t| t.parts) {
            let words = format!("{part:?}").to_lowercase();
            for never in
                ["defender", "wuauserv", "windowsupdate", "enablelua", "smartscreen", "firewall", "mpssvc", "bits\""]
            {
                assert!(!words.contains(never), "{words}");
            }
        }
    }
}
