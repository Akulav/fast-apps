//! Apps from the store: which there are, which of them nobody asked for, and taking them away for this user. What is
//! removed is written down, and the store has it again.

use std::path::Path;
use std::time::{Duration, SystemTime};

use fast_common::{hive, registry, shell};
use windows::ApplicationModel::{Package, PackageSignatureKind};
use windows::Management::Deployment::PackageManager;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{HSTRING, Result};

use crate::KEY;

pub const MICROSOFT: &str = "Apps that came with Windows";
pub const OTHERS: &str = "Other apps from the store";

#[derive(Clone, Debug, PartialEq)]
pub struct App {
    /// This very version, for Windows.
    full: String,
    /// The app, whatever its version.
    pub family: String,
    pub name: String,
    pub group: &'static str,
    pub why: String,
    pub advised: bool,
}

/// What comes with Windows, and what it is. True: hardly anybody misses it.
const KNOWN: &[(&str, &str, bool)] = &[
    ("Microsoft.3DBuilder", "For 3D printers. No longer developed.", true),
    ("Microsoft.Microsoft3DViewer", "Shows 3D models. No longer developed.", true),
    ("Microsoft.Print3D", "For 3D printers. No longer developed.", true),
    ("Microsoft.MixedReality.Portal", "For headsets that Windows no longer supports.", true),
    ("Microsoft.BingNews", "News and ads.", true),
    ("Microsoft.BingWeather", "The weather, with ads.", false),
    ("Microsoft.BingFinance", "Share prices, with ads.", true),
    ("Microsoft.BingSports", "Sports results, with ads.", true),
    ("Microsoft.BingSearch", "Brings results from Bing into Windows’ search.", false),
    ("Microsoft.GetHelp", "Microsoft’s support. Some troubleshooters of Windows open in it.", false),
    ("Microsoft.Getstarted", "Tips for Windows.", true),
    (
        "Microsoft.MicrosoftOfficeHub",
        "Opens Office in the browser and offers a subscription. Installed Office stays.",
        true,
    ),
    ("Microsoft.Office.OneNote", "The old OneNote, which Microsoft has ended.", true),
    ("Microsoft.MicrosoftSolitaireCollection", "Card games, with ads.", false),
    ("Microsoft.People", "The old address book.", true),
    ("Microsoft.Wallet", "No longer developed.", true),
    ("Microsoft.Messaging", "No longer developed.", true),
    ("Microsoft.OneConnect", "Sells mobile data.", true),
    ("Microsoft.SkypeApp", "Skype was shut down.", true),
    ("Microsoft.WindowsFeedbackHub", "Sends your opinion about Windows to Microsoft.", true),
    ("Microsoft.WindowsMaps", "Maps. Microsoft has ended it.", true),
    ("Microsoft.ZuneVideo", "Films from Microsoft’s shop, which has closed.", true),
    ("Microsoft.ZuneMusic", "Windows’ media player.", false),
    ("Microsoft.Todos", "Lists of things to do, in your Microsoft account.", false),
    ("Microsoft.PowerAutomateDesktop", "Makes Windows do things by itself, for companies.", true),
    ("Microsoft.549981C3F5F10", "Cortana. Microsoft has ended it.", true),
    ("Microsoft.Copilot", "Microsoft’s AI assistant.", true),
    ("Microsoft.Windows.Ai.Copilot.Provider", "Microsoft’s AI assistant.", true),
    ("Microsoft.Windows.DevHome", "For programmers. Microsoft has ended it.", true),
    ("Microsoft.OutlookForWindows", "The new Outlook: mail and calendar.", false),
    ("microsoft.windowscommunicationsapps", "The old mail and calendar, which Microsoft has ended.", true),
    ("MSTeams", "Teams: meetings and chats.", false),
    ("MicrosoftTeams", "The old Teams for families.", true),
    ("Microsoft.YourPhone", "Connects a phone to this PC.", false),
    ("MicrosoftWindows.CrossDevice", "Lets phones and this PC work together.", false),
    ("MicrosoftCorporationII.QuickAssist", "Help over the internet: others see or control this PC.", false),
    ("MicrosoftCorporationII.MicrosoftFamily", "Rules for children’s accounts.", false),
    ("MicrosoftWindows.Client.WebExperience", "The widgets with news.", false),
    ("Microsoft.WidgetsPlatformRuntime", "Belongs to the widgets.", false),
    ("Clipchamp.Clipchamp", "Cuts videos, in your Microsoft account.", false),
    ("Microsoft.XboxApp", "The old Xbox app.", true),
    ("Microsoft.GamingApp", "The Xbox app: Game Pass and games from the store.", false),
    ("Microsoft.XboxGameOverlay", "Belongs to the Game Bar.", false),
    ("Microsoft.XboxGamingOverlay", "The Game Bar (Win+G). It also tells Windows which program is a game.", false),
    ("Microsoft.XboxSpeechToTextOverlay", "Turns speech into text in Xbox games.", false),
    ("Microsoft.Xbox.TCUI", "Friends and invitations in Xbox games.", false),
    ("Microsoft.WindowsAlarms", "Alarms and timers.", false),
    ("Microsoft.WindowsSoundRecorder", "Records from the microphone.", false),
    ("Microsoft.MicrosoftStickyNotes", "Notes on the desktop. Look first if some are in there.", false),
    ("Microsoft.Paint", "Paint.", false),
    ("Microsoft.WindowsCamera", "Pictures from the camera.", false),
    ("Microsoft.ScreenSketch", "Takes pictures of the screen (Win+Shift+S).", false),
    ("Microsoft.Windows.Photos", "Windows’ app for pictures.", false),
    ("Microsoft.WindowsCalculator", "The calculator.", false),
    ("Microsoft.WindowsNotepad", "The editor for plain text.", false),
];

/// Put on new PCs for money. Only the beginning of the name after the publisher's.
const PAID: &[&str] = &[
    "CandyCrush",
    "BubbleWitch",
    "FarmHeroes",
    "Disney",
    "LinkedIn",
    "TikTok",
    "Facebook",
    "Instagram",
    "Netflix",
    "PrimeVideo",
    "Hulu",
    "HiddenCity",
    "MarchofEmpires",
    "RoyalRevolt",
    "Asphalt",
    "Booking",
    "Duolingo",
    "EclipseManager",
    "ActiproSoftware",
    "AdobePhotoshopExpress",
    "PicsArt",
    "Flipboard",
    "Twitter",
    "McAfee",
    "ExpressVPN",
];

/// Windows or other apps don't work well without these: they are not shown at all.
const NEEDED: &[&str] = &[
    "Microsoft.WindowsStore",
    "Microsoft.StorePurchaseApp",
    "Microsoft.DesktopAppInstaller",
    "Microsoft.Winget",
    "Microsoft.SecHealthUI",
    "Microsoft.GamingServices",
    "Microsoft.XboxIdentityProvider",
    "Microsoft.WinAppRuntime",
    "MicrosoftCorporationII.WinAppRuntime",
    "Microsoft.WindowsAppRuntime",
    "Microsoft.NET",
    "Microsoft.VCLibs",
    "Microsoft.UI.Xaml",
    "Microsoft.Ink.Handwriting",
    "Microsoft.LanguageExperiencePack",
    "Microsoft.Services.Store",
    "Microsoft.MicrosoftEdge",
    "Microsoft.Win32WebViewHost",
    "Microsoft.ApplicationCompatibilityEnhancements",
    "Microsoft.ECApp",
    "Microsoft.AAD",
    "Microsoft.Windows.CloudExperienceHost",
    "Microsoft.StartExperiencesApp",
];

/// What looks like a part of something: pictures and films that need them no longer open.
fn is_part(name: &str) -> bool {
    NEEDED.iter().any(|n| name.starts_with(n))
        || ["VideoExtension", "ImageExtension", "MediaExtensions", "VideoExtensions", "ContextMenu", "Runtime"]
            .iter()
            .any(|end| name.ends_with(end))
}

/// When the app last wrote something down, which it hardly does without being used.
fn used(family: &str) -> Option<Duration> {
    let folder = Path::new(&std::env::var_os("LOCALAPPDATA")?).join("Packages").join(family);
    let newest = |folder: &Path| {
        let files = std::fs::read_dir(folder).into_iter().flatten().flatten().take(500);
        files.filter_map(|f| f.metadata().ok()?.modified().ok()).max()
    };
    let last = ["Settings", "LocalState", "RoamingState"].iter().filter_map(|f| newest(&folder.join(f))).max()?;
    Some(SystemTime::now().duration_since(last).unwrap_or_default())
}

/// What to say about an app, and if it should go.
fn judge(name: &str, used: Option<Duration>) -> (&'static str, String, bool) {
    const MONTH: Duration = Duration::from_secs(30 * 24 * 3600);
    let recent = used.is_some_and(|u| u < MONTH);
    let paid = name.split('.').skip(1).any(|own| PAID.iter().any(|p| own.starts_with(p)));
    let (group, words, advised) = match KNOWN.iter().find(|k| k.0.eq_ignore_ascii_case(name)) {
        Some((_, words, advised)) => (MICROSOFT, *words, *advised),
        None if paid => (OTHERS, "Often put on new PCs as an advertisement.", true),
        None => (OTHERS, "You or another program installed it.", false),
    };
    let words = if recent { format!("Used in the last month. {words}") } else { words.to_string() };
    (group, words, advised && !recent)
}

fn look_at(package: &Package) -> Result<Option<App>> {
    let id = package.Id()?;
    let name = id.Name()?.to_string_lossy();
    if package.IsFramework()?
        || package.IsResourcePackage()?
        || package.SignatureKind()? == PackageSignatureKind::System
        || is_part(&name)
    {
        return Ok(None);
    }
    let family = id.FamilyName()?.to_string_lossy();
    let shown = package.DisplayName().map(|n| n.to_string_lossy()).unwrap_or_default();
    // without a name people know it is a part of another app
    if shown.is_empty() || shown.starts_with("ms-resource:") {
        return Ok(None);
    }
    let (group, why, advised) = judge(&name, used(&family));
    Ok(Some(App { full: id.FullName()?.to_string_lossy(), family, name: shown, group, why, advised }))
}

/// The apps of this user, those that came with Windows first.
pub fn list() -> Vec<App> {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let all = || -> Result<Vec<App>> {
        let packages = PackageManager::new()?.FindPackagesByUserSecurityId(&HSTRING::new())?;
        Ok(packages.into_iter().filter_map(|p| look_at(&p).ok()?).collect())
    };
    let mut apps = all().unwrap_or_default();
    apps.sort_by_key(|a| (a.group != MICROSOFT, !a.advised, a.name.to_lowercase()));
    apps.dedup_by(|a, b| a.family == b.family);
    apps
}

fn removed_key() -> String {
    format!("{KEY}\\Removed")
}

/// What was removed here: the app's family and its name.
pub fn removed() -> Vec<(String, String)> {
    let values = hive::values(&hive::Place::new(hive::USER, &removed_key())).unwrap_or_default();
    values.into_iter().filter_map(|v| Some((v.name, hive::text_in(&v.data)?))).collect()
}

pub fn write_down(id: &str, name: &str) {
    registry::write_text(&removed_key(), id, name);
}

/// The full name of a package of this user, if it is there.
pub fn package(family: &str) -> Option<String> {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let all = PackageManager::new()
        .and_then(|m| m.FindPackagesByUserSecurityIdPackageFamilyName(&HSTRING::new(), &HSTRING::from(family)));
    Some(all.ok()?.into_iter().next()?.Id().ok()?.FullName().ok()?.to_string_lossy())
}

pub fn remove_package(family: &str) -> std::result::Result<(), String> {
    package(family).map_or(Ok(()), |full| take_away(&full))
}

/// Takes the app away for this user. Its own data goes with it, as with any way to remove it.
pub fn remove(app: &App) -> std::result::Result<(), String> {
    take_away(&app.full)?;
    write_down(&app.family, &app.name);
    Ok(())
}

fn take_away(full: &str) -> std::result::Result<(), String> {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let words = |e: windows::core::Error| e.message().trim().to_string();
    let result = PackageManager::new()
        .and_then(|m| m.RemovePackageAsync(&HSTRING::from(full)))
        .and_then(|o| o.join())
        .map_err(words)?;
    if let Ok(code) = result.ExtendedErrorCode()
        && code.is_err()
    {
        return Err(code.message().trim().to_string());
    }
    Ok(())
}

/// Gives this user an app that Windows still has. False if it doesn't.
pub fn register(family: &str) -> bool {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let options = windows::Management::Deployment::DeploymentOptions::None;
    let name = HSTRING::from(family);
    PackageManager::new()
        .and_then(|m| m.RegisterPackageByFamilyNameAndOptionalPackagesAsync(&name, None, options, None, None))
        .and_then(|o| o.join())
        .and_then(|r| r.ExtendedErrorCode())
        .is_ok_and(|code| code.is_ok())
}

/// Brings one back: Windows often still has it, otherwise its page in the store is opened. True if it is here already.
pub fn bring_back(family: &str) -> bool {
    if let Some(program) = crate::whole::Program::find(family) {
        shell::open(program.page());
        forget(family);
        return false;
    }
    let here = register(family);
    if !here {
        shell::open(&format!("ms-windows-store://pdp/?PFN={family}"));
    }
    forget(family);
    here
}

pub fn forget(family: &str) {
    registry::delete_value(&removed_key(), family);
    registry::delete_if_empty(&removed_key());
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Duration = Duration::from_secs(24 * 3600);

    #[test]
    fn what_is_advised() {
        assert!(judge("Microsoft.BingNews", None).2);
        assert!(judge("Microsoft.BingNews", Some(90 * DAY)).2);
        let (_, words, advised) = judge("Microsoft.BingNews", Some(3 * DAY));
        assert!(!advised && words.starts_with("Used in the last month."));
        assert!(judge("king.com.CandyCrushSaga", None).2);
        assert!(!judge("SomeBody.TheirOwnApp", None).2);
        assert_eq!(judge("SomeBody.TheirOwnApp", None).0, OTHERS);
    }

    #[test]
    fn what_is_never_shown() {
        for name in [
            "Microsoft.WindowsStore",
            "Microsoft.SecHealthUI",
            "Microsoft.HEIFImageExtension",
            "Microsoft.WinAppRuntime.DDLM.8000.675.1142.0-x6",
            "Microsoft.MicrosoftEdge.Stable",
            "Microsoft.GamingServices",
        ] {
            assert!(is_part(name), "{name}");
        }
        for known in KNOWN.iter().filter(|k| k.0 != "Microsoft.WidgetsPlatformRuntime") {
            assert!(!is_part(known.0), "{}", known.0);
        }
    }

    /// Only looks.
    #[test]
    fn apps_of_this_user() {
        for app in list() {
            assert!(!app.name.is_empty() && app.full.starts_with(app.family.split('_').next().unwrap()));
        }
    }
}
