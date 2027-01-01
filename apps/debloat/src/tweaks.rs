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
pub const DEVICES: &str = "Devices you may not have";
pub const NETWORK: &str = "Network, and ways in from outside";
pub const GAMES: &str = "Games";
pub const DESKTOP: &str = "Desktop and Explorer";
pub const SPEED: &str = "Running in the background";
pub const COMPANIES: &str = "Only for companies";
pub const GROUPS: [&str; 9] = [ADS, PRIVACY, AI, DEVICES, NETWORK, GAMES, DESKTOP, SPEED, COMPANIES];

const CONTENT: &str = r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
const ADVANCED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";

const EXPLORER: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer";

const fn user(key: &'static str, name: &'static str, number: u32) -> Part {
    Part::Value(false, key, name, Data::Number(number))
}
const fn words(key: &'static str, name: &'static str, text: &'static str) -> Part {
    Part::Value(false, key, name, Data::Text(text))
}
const fn machine(key: &'static str, name: &'static str, number: u32) -> Part {
    Part::Value(true, key, name, Data::Number(number))
}

use Advice::{Yes, Yours};
use Part::{Service, Task};
use Seen::{Now, SignIn};

/// What is made here was written down with as many values as it has parts: a tweak that was released never gets more or
/// fewer of them, only a new one.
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
        group: GAMES,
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
        group: NETWORK,
        title: "Windows Media Player in the network",
        what: "Offers your music and films to televisions at home. Other programs for that don’t need it.",
        advice: Yours,
        seen: Now,
        parts: &[Part::Service("WMPNetworkSvc")],
    },
    Tweak {
        id: "fax",
        group: DEVICES,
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
        group: DESKTOP,
        title: "Waiting before a menu opens",
        what: "Menus inside of menus open after a tenth of a second instead of nearly half a second.",
        advice: Yours,
        seen: SignIn,
        parts: &[Part::Value(false, r"Control Panel\Desktop", "MenuShowDelay", Data::Text("100"))],
    },
    // ---- more on privacy ----
    Tweak {
        id: "inventory",
        group: PRIVACY,
        title: "A list of your programs for Microsoft",
        what: "Windows looks through your programs again and again, to tell if the next version would run on this PC. Updates arrive without it, but a new version may be offered later.",
        advice: Yours,
        seen: Now,
        parts: &[
            machine(r"SOFTWARE\Policies\Microsoft\Windows\AppCompat", "DisableInventory", 1),
            Task(r"\Microsoft\Windows\Application Experience\Microsoft Compatibility Appraiser"),
            Task(r"\Microsoft\Windows\Application Experience\Microsoft Compatibility Appraiser Exp"),
            Task(r"\Microsoft\Windows\Application Experience\ProgramDataUpdater"),
            Task(r"\Microsoft\Windows\Application Experience\MareBackup"),
        ],
    },
    Tweak {
        id: "more-reports",
        group: PRIVACY,
        title: "More tasks that gather reports",
        what: "About checks of the disks and about the security chip.",
        advice: Yes,
        seen: Now,
        parts: &[Task(r"\Microsoft\Windows\Autochk\Proxy"), Task(r"\Microsoft\Windows\PI\Sqm-Tasks")],
    },
    Tweak {
        id: "error-service",
        group: PRIVACY,
        title: "The service for crash reports",
        what: "Runs after a crash and sends what was gathered. Programs still say that they have crashed.",
        advice: Yours,
        seen: Now,
        parts: &[Service("WerSvc"), Task(r"\Microsoft\Windows\Windows Error Reporting\QueueReporting")],
    },
    Tweak {
        id: "push-messages",
        group: PRIVACY,
        title: "Messages from companies and operators",
        what: "“WAP Push”: takes orders from those who manage a PC from far away, and passes diagnostic data on.",
        advice: Yes,
        seen: Now,
        parts: &[Service("dmwappushservice")],
    },
    Tweak {
        id: "shared-clipboard",
        group: PRIVACY,
        title: "The clipboard on your other devices",
        what: "What you copy is sent to your account, so that you can paste it elsewhere. The history with Win+V stays.",
        advice: Yours,
        seen: Now,
        parts: &[user(r"Software\Microsoft\Clipboard", "CloudClipboardAutomaticUpload", 0)],
    },
    Tweak {
        id: "recent-files",
        group: PRIVACY,
        title: "Recent files in Explorer",
        what: "Explorer’s first page lists the files and folders you opened last, for everyone who looks over your shoulder.",
        advice: Yours,
        seen: Now,
        parts: &[user(EXPLORER, "ShowRecent", 0), user(EXPLORER, "ShowFrequent", 0)],
    },
    // ---- devices ----
    Tweak {
        id: "printing",
        group: DEVICES,
        title: "Printing",
        what: "All of it, in every program: on paper, into PDF files with “Microsoft Print to PDF”, and on printers in the network.",
        advice: Yours,
        seen: Now,
        parts: &[
            Service("Spooler"),
            Service("PrintNotify"),
            Service("PrintDeviceConfigurationService"),
            Service("PrintScanBrokerService"),
            Task(r"\Microsoft\Windows\Printing\EduPrintProv"),
            Task(r"\Microsoft\Windows\Printing\PrinterCleanupTask"),
            Task(r"\Microsoft\Windows\Printing\PrintJobCleanupTask"),
        ],
    },
    Tweak {
        id: "wifi",
        group: DEVICES,
        title: "Wi-Fi",
        what: "Finds wireless networks and joins them. A PC on a cable doesn’t need it. Turn it on again before you pull the cable.",
        advice: Yours,
        seen: Now,
        parts: &[Service("WlanSvc")],
    },
    Tweak {
        id: "wireless-screens",
        group: DEVICES,
        title: "Wireless screens",
        what: "Shows this PC’s picture on a television without a cable (Miracast).",
        advice: Yours,
        seen: Now,
        parts: &[Service("WFDSConMgrSvc")],
    },
    Tweak {
        id: "mobile-data",
        group: DEVICES,
        title: "Mobile data",
        what: "For a SIM card in the PC, and text messages that come with it.",
        advice: Yours,
        seen: Now,
        parts: &[Service("WwanSvc"), Service("SmsRouter")],
    },
    Tweak {
        id: "hotspot",
        group: DEVICES,
        title: "This PC as a hotspot",
        what: "Gives its connection to phones and other devices.",
        advice: Yours,
        seen: Now,
        parts: &[Service("icssvc")],
    },
    Tweak {
        id: "bluetooth",
        group: DEVICES,
        title: "Bluetooth",
        what: "Headphones, mice, keyboards and controllers without a cable or a receiver of their own.",
        advice: Yours,
        seen: Now,
        parts: &[Service("bthserv"), Service("BTAGService"), Service("BthAvctpSvc")],
    },
    Tweak {
        id: "scanners",
        group: DEVICES,
        title: "Scanners and old cameras",
        what: "Scanners, and cameras that are read over a cable. Webcams don’t need it.",
        advice: Yours,
        seen: Now,
        parts: &[Service("stisvc"), Service("WiaRpc")],
    },
    Tweak {
        id: "smart-cards",
        group: DEVICES,
        title: "Smart cards",
        what: "Cards with a chip to sign in or to sign with, such as ID cards.",
        advice: Yours,
        seen: Now,
        parts: &[Service("SCardSvr"), Service("ScDeviceEnum"), Service("SCPolicySvc"), Service("CertPropSvc")],
    },
    Tweak {
        id: "fingerprint",
        group: DEVICES,
        title: "Fingerprint and face",
        what: "Signing in with them. The PIN and the password stay.",
        advice: Yours,
        seen: Now,
        parts: &[Service("WbioSrvc")],
    },
    Tweak {
        id: "sensors",
        group: DEVICES,
        title: "Sensors",
        what: "Turn the picture with a tablet, and make the screen brighter or darker with the light in the room.",
        advice: Yours,
        seen: Now,
        parts: &[Service("SensorService"), Service("SensrSvc"), Service("SensorDataService")],
    },
    Tweak {
        id: "location",
        group: DEVICES,
        title: "Location",
        what: "Where this PC is: for maps, the weather and the time zone. “Find my device” doesn’t work without it.",
        advice: Yours,
        seen: Now,
        parts: &[
            Service("lfsvc"),
            words(
                r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location",
                "Value",
                "Deny",
            ),
        ],
    },
    Tweak {
        id: "touch-payment",
        group: DEVICES,
        title: "Paying by touch",
        what: "Cards and payments over NFC, which hardly any PC has.",
        advice: Yes,
        seen: Now,
        parts: &[Service("SEMgrSvc")],
    },
    Tweak {
        id: "phone-calls",
        group: DEVICES,
        title: "Phone calls",
        what: "Calls over the PC, for apps that can make them. “Phone Link” uses it.",
        advice: Yours,
        seen: Now,
        parts: &[Service("PhoneSvc")],
    },
    Tweak {
        id: "headsets",
        group: DEVICES,
        title: "Mixed reality headsets",
        what: "For headsets that Windows no longer supports. Others, such as those for Steam, don’t need it.",
        advice: Yes,
        seen: Now,
        parts: &[
            Service("spectrum"),
            Service("perceptionsimulation"),
            Service("SharedRealitySvc"),
            Service("MixedRealityOpenXRSvc"),
            Service("VacSvc"),
        ],
    },
    // ---- network ----
    Tweak {
        id: "remote-registry",
        group: NETWORK,
        title: "The registry for others",
        what: "Other PCs in the network can read and change this PC’s registry, with a password.",
        advice: Yes,
        seen: Now,
        parts: &[Service("RemoteRegistry")],
    },
    Tweak {
        id: "remote-help",
        group: NETWORK,
        title: "Remote assistance",
        what: "The old way to let somebody help you over the internet. “Quick Assist” is another app and stays.",
        advice: Yes,
        seen: Now,
        parts: &[
            machine(r"SYSTEM\CurrentControlSet\Control\Remote Assistance", "fAllowToGetHelp", 0),
            Task(r"\Microsoft\Windows\RemoteAssistance\RemoteAssistanceTask"),
        ],
    },
    Tweak {
        id: "remote-desktop",
        group: NETWORK,
        title: "Remote Desktop to this PC",
        what: "Working on this PC from another one. Going from here to others still works.",
        advice: Yours,
        seen: Now,
        parts: &[machine(r"SYSTEM\CurrentControlSet\Control\Terminal Server", "fDenyTSConnections", 1)],
    },
    Tweak {
        id: "remote-commands",
        group: NETWORK,
        title: "Commands from other PCs",
        what: "“Windows Remote Management”, for administrators who look after many PCs.",
        advice: Yours,
        seen: Now,
        parts: &[Service("WinRM")],
    },
    Tweak {
        id: "sharing",
        group: NETWORK,
        title: "Giving others your folders",
        what: "Shared folders and printers of this PC. You can still open those of others.",
        advice: Yours,
        seen: Now,
        parts: &[Service("LanmanServer")],
    },
    Tweak {
        id: "discovery",
        group: NETWORK,
        title: "Seeing and being seen in the network",
        what: "PCs, televisions and media boxes find each other. Without it, a folder of another PC opens only by its name.",
        advice: Yours,
        seen: Now,
        parts: &[Service("FDResPub"), Service("fdPHost"), Service("SSDPSRV"), Service("upnphost")],
    },
    Tweak {
        id: "asking-names",
        group: NETWORK,
        title: "Asking the whole network for a name",
        what: "When a name is unknown, every PC around is asked, and any of them can answer wrongly (LLMNR).",
        advice: Yours,
        seen: Now,
        parts: &[machine(r"SOFTWARE\Policies\Microsoft\Windows NT\DNSClient", "EnableMulticast", 0)],
    },
    Tweak {
        id: "network-map",
        group: NETWORK,
        title: "The map of the network",
        what: "Drew a picture of your network in older versions of Windows.",
        advice: Yes,
        seen: Now,
        parts: &[Service("lltdsvc")],
    },
    Tweak {
        id: "wifi-button",
        group: NETWORK,
        title: "Joining with the router’s button",
        what: "Wi-Fi with a press on the router (WPS) instead of a password.",
        advice: Yours,
        seen: Now,
        parts: &[Service("wcncsvc")],
    },
    Tweak {
        id: "windows-vpn",
        group: NETWORK,
        title: "Windows’ own VPN",
        what: "Connections set up in Windows’ settings. Apps of VPN providers often use it too.",
        advice: Yours,
        seen: Now,
        parts: &[Service("RasMan"), Service("RasAuto"), Service("SstpSvc")],
    },
    Tweak {
        id: "network-disks",
        group: NETWORK,
        title: "Disks over the network",
        what: "iSCSI, for servers with disks. Folders in the network and a NAS don’t need it.",
        advice: Yours,
        seen: Now,
        parts: &[Service("MSiSCSI")],
    },
    // ---- games ----
    Tweak {
        id: "xbox",
        group: GAMES,
        title: "Xbox sign-in and saved games",
        what: "For games from the store and Game Pass, and for playing together with Xbox players. Steam and others don’t need it.",
        advice: Yours,
        seen: Now,
        parts: &[
            Service("XblAuthManager"),
            Service("XblGameSave"),
            Service("XboxNetApiSvc"),
            Task(r"\Microsoft\XblGameSave\XblGameSaveTask"),
        ],
    },
    Tweak {
        id: "xbox-devices",
        group: GAMES,
        title: "Xbox accessories",
        what: "Updates and special buttons of Xbox controllers and headsets. Controllers work without it.",
        advice: Yours,
        seen: Now,
        parts: &[Service("XboxGipSvc")],
    },
    Tweak {
        id: "xbox-button",
        group: GAMES,
        title: "The Xbox button opens the Game Bar",
        what: "On a controller. Steam uses this button too.",
        advice: Yours,
        seen: Now,
        parts: &[user(r"Software\Microsoft\GameBar", "UseNexusForGameBarEnabled", 0)],
    },
    Tweak {
        id: "mouse-acceleration",
        group: GAMES,
        title: "The mouse goes further when it is faster",
        what: "“Enhance pointer precision”. Without it, the same way of the hand is always the same way on the screen.",
        advice: Yours,
        seen: SignIn,
        parts: &[
            words(r"Control Panel\Mouse", "MouseSpeed", "0"),
            words(r"Control Panel\Mouse", "MouseThreshold1", "0"),
            words(r"Control Panel\Mouse", "MouseThreshold2", "0"),
        ],
    },
    // ---- desktop ----
    Tweak {
        id: "short-menu",
        group: DESKTOP,
        title: "The short right-click menu",
        what: "Windows 11 hides most of the menu behind “Show more options”. Without that, all of it is there at once.",
        advice: Yours,
        seen: SignIn,
        parts: &[words(r"Software\Classes\CLSID\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\InprocServer32", "", "")],
    },
    Tweak {
        id: "hidden-endings",
        group: DESKTOP,
        title: "Hiding how files end",
        what: "Shows .exe, .pdf and the like, so that a program can’t pass for a document.",
        advice: Yours,
        seen: Now,
        parts: &[user(ADVANCED, "HideFileExt", 0)],
    },
    Tweak {
        id: "search-box",
        group: DESKTOP,
        title: "The search box on the taskbar",
        what: "On Windows’ own. The Windows key and typing still search.",
        advice: Yours,
        seen: Now,
        parts: &[user(r"Software\Microsoft\Windows\CurrentVersion\Search", "SearchboxTaskbarMode", 0)],
    },
    Tweak {
        id: "task-view",
        group: DESKTOP,
        title: "The button for all windows",
        what: "“Task view”, on Windows’ own taskbar. Win+Tab does the same.",
        advice: Yours,
        seen: Now,
        parts: &[user(ADVANCED, "ShowTaskViewButton", 0)],
    },
    Tweak {
        id: "shake",
        group: DESKTOP,
        title: "Shaking a window",
        what: "Shaking one by its title minimizes all others, mostly by accident.",
        advice: Yours,
        seen: Now,
        parts: &[user(ADVANCED, "DisallowShaking", 1)],
    },
    Tweak {
        id: "snap-box",
        group: DESKTOP,
        title: "The box over the maximize button",
        what: "Offers to put windows next to each other. Dragging them to an edge still does.",
        advice: Yours,
        seen: SignIn,
        parts: &[user(ADVANCED, "EnableSnapAssistFlyout", 0)],
    },
    Tweak {
        id: "sticky-keys",
        group: DESKTOP,
        title: "The question after five times Shift",
        what: "About sticky keys, and the same for Num Lock and for the right Shift key. If you use these helps, leave it.",
        advice: Yours,
        seen: SignIn,
        parts: &[
            words(r"Control Panel\Accessibility\StickyKeys", "Flags", "506"),
            words(r"Control Panel\Accessibility\Keyboard Response", "Flags", "122"),
            words(r"Control Panel\Accessibility\ToggleKeys", "Flags", "58"),
        ],
    },
    Tweak {
        id: "see-through",
        group: DESKTOP,
        title: "See-through menus and bars",
        what: "Windows’ own glass. Without it, they are one plain colour and take less graphics power.",
        advice: Yours,
        seen: Now,
        parts: &[user(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "EnableTransparency", 0)],
    },
    Tweak {
        id: "start-delay",
        group: DESKTOP,
        title: "Waiting before programs start",
        what: "Windows waits some seconds after you sign in before it starts yours. Without that, they come at once, all together.",
        advice: Yours,
        seen: SignIn,
        parts: &[user(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Serialize", "StartupDelayInMSec", 0)],
    },
    // ---- more in the background ----
    Tweak {
        id: "loading-ahead",
        group: SPEED,
        title: "Loading programs ahead",
        what: "“SysMain” keeps in memory what you often use. On a hard disk it helps a lot, on an SSD hardly.",
        advice: Yours,
        seen: Now,
        parts: &[Service("SysMain")],
    },
    Tweak {
        id: "old-programs",
        group: SPEED,
        title: "Hints about old programs",
        what: "Watches programs that start, and offers settings for those made for an older Windows.",
        advice: Yours,
        seen: Now,
        parts: &[Service("PcaSvc")],
    },
    Tweak {
        id: "moved-files",
        group: SPEED,
        title: "Shortcuts to files that were moved",
        what: "Finds the file again when it was moved on the same disk.",
        advice: Yours,
        seen: Now,
        parts: &[Service("TrkWks")],
    },
    Tweak {
        id: "test-versions",
        group: SPEED,
        title: "Test versions of Windows",
        what: "For those who try new versions early (the Insider Program).",
        advice: Yours,
        seen: Now,
        parts: &[Service("wisvc")],
    },
    Tweak {
        id: "wallet",
        group: SPEED,
        title: "Wallet",
        what: "Belongs to an app that no longer exists.",
        advice: Yes,
        seen: Now,
        parts: &[Service("WalletService")],
    },
    Tweak {
        id: "maps-tasks",
        group: SPEED,
        title: "Tasks for offline maps",
        what: "Look for newer maps, even if there are none.",
        advice: Yes,
        seen: Now,
        parts: &[Task(r"\Microsoft\Windows\Maps\MapsUpdateTask"), Task(r"\Microsoft\Windows\Maps\MapsToastTask")],
    },
    Tweak {
        id: "speech-models",
        group: SPEED,
        title: "Downloading voices and words",
        what: "New data for speech recognition, whether or not it is used.",
        advice: Yours,
        seen: Now,
        parts: &[Task(r"\Microsoft\Windows\Speech\SpeechModelDownloadTask")],
    },
    Tweak {
        id: "hyper-v-guest",
        group: SPEED,
        title: "Parts for running inside Hyper-V",
        what: "Only needed when this Windows itself is a virtual machine. Machines you run here don’t need it.",
        advice: Yours,
        seen: Now,
        parts: &[
            Service("vmicguestinterface"),
            Service("vmicheartbeat"),
            Service("vmickvpexchange"),
            Service("vmicrdv"),
            Service("vmicshutdown"),
            Service("vmictimesync"),
            Service("vmicvmsession"),
            Service("vmicvss"),
        ],
    },
    // ---- companies ----
    Tweak {
        id: "virtual-apps",
        group: COMPANIES,
        title: "Apps that a server sends",
        what: "“App-V”, in large companies.",
        advice: Yes,
        seen: Now,
        parts: &[Service("AppVClient")],
    },
    Tweak {
        id: "roaming-settings",
        group: COMPANIES,
        title: "Settings that follow a user",
        what: "“UE-V”, in large companies.",
        advice: Yes,
        seen: Now,
        parts: &[Service("UevAgentService")],
    },
    Tweak {
        id: "work-folders",
        group: COMPANIES,
        title: "Work Folders",
        what: "Files that a company’s server keeps the same on several PCs.",
        advice: Yes,
        seen: Now,
        parts: &[Service("workfolderssvc")],
    },
    Tweak {
        id: "shared-downloads",
        group: COMPANIES,
        title: "Sharing downloads in an office",
        what: "“BranchCache”: PCs of an office give each other what one has loaded.",
        advice: Yes,
        seen: Now,
        parts: &[Service("PeerDistSvc")],
    },
    Tweak {
        id: "offline-files",
        group: COMPANIES,
        title: "Offline files",
        what: "Copies of folders in the network, for when the network is gone.",
        advice: Yours,
        seen: Now,
        parts: &[Service("CscService")],
    },
    Tweak {
        id: "single-app",
        group: COMPANIES,
        title: "PCs that show only one app",
        what: "Such as at a ticket counter.",
        advice: Yours,
        seen: Now,
        parts: &[Service("AssignedAccessManagerSvc")],
    },
];

impl Tweak {
    /// What is changed, for those who want to know it exactly.
    pub fn exactly(&self) -> String {
        let (mut services, mut tasks, mut values) = (Vec::new(), Vec::new(), Vec::new());
        for part in self.parts {
            match part {
                Service(name) => services.push(*name),
                Task(path) => tasks.push(path.rsplit('\\').next().unwrap_or(path)),
                Part::Value(machine, key, name, data) => {
                    let name = if name.is_empty() { "(Default)" } else { name };
                    let data = match data {
                        Data::Number(number) => number.to_string(),
                        Data::Text(text) => format!("“{text}”"),
                    };
                    values.push(format!("{}\\{key}  ›  {name} = {data}", if *machine { "HKLM" } else { "HKCU" }));
                }
            }
        }
        let list = |what: &str, all: &[&str]| match all {
            [] => None,
            [one] => Some(format!("{what} {one}")),
            all => Some(format!("{what}s {}", all.join(", "))),
        };
        let values = match &values[..] {
            [] => None,
            [one] => Some(one.clone()),
            [first, rest @ ..] => Some(format!("{first}, and {} more", rest.len())),
        };
        let parts = [list("Service", &services), list("Task", &tasks), values];
        parts.into_iter().flatten().collect::<Vec<_>>().join("  ·  ")
    }
}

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
    fn all_of_it_can_be_read() {
        for tweak in ALL {
            assert!(!tweak.exactly().is_empty() && tweak.what.ends_with('.') && !tweak.title.ends_with('.'));
        }
        assert_eq!(find("fax").unwrap().exactly(), "Service Fax");
        let exactly = find("more-reports").unwrap().exactly();
        assert_eq!(exactly, "Tasks Proxy, Sqm-Tasks");
    }

    #[test]
    fn nothing_that_protects() {
        for part in ALL.iter().flat_map(|t| t.parts) {
            let words = format!("{part:?}").to_lowercase();
            for never in [
                "defender",
                "wuauserv",
                "windowsupdate",
                "enablelua",
                "smartscreen",
                "firewall",
                "mpssvc",
                "bits\"",
                "wscsvc",
                "securityhealth",
                "\"bfe\"",
                "cryptsvc",
                "trustedinstaller",
                "usosvc",
                "waasmedic",
                "\"vss\"",
                "eventlog",
                "keyiso",
                "wpcmonsvc",
            ] {
                assert!(!words.contains(never), "{words}");
            }
        }
    }
}
