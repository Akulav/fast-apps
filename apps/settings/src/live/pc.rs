//! The desktop's picture, the PC's name, its power plan, the printer, the environment variables and Windows' services.

use fast_common::hive::{self, MACHINE, Place, USER, Value};
use fast_common::services::{self, Job, When};
use fast_common::shell;
use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LPARAM, LocalFree, WPARAM};
use windows::Win32::Graphics::Printing::{GetDefaultPrinterW, SetDefaultPrinterW};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::System::Power::*;
use windows::Win32::System::Registry::{REG_EXPAND_SZ, REG_SZ};
use windows::Win32::System::SystemInformation::*;
use windows::Win32::UI::Shell::{DESKTOP_WALLPAPER_POSITION, DesktopWallpaper, IDesktopWallpaper};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR, w};

use super::{Done, Kind, Live, RESTART, choices, is_ok, plain, wide, with_now};

const DESKTOP: &str = "Desktop";
const NAME: &str = "This PC";
const POWER: &str = "Power";
const PRINTERS: &str = "Printers";
const VARIABLES: &str = "Environment variables";
const YOURS: &str = "Your environment variables";
const EVERYBODY: &str = "Environment variables of everybody";
const SERVICES: &str = "Services";
const PRINTER: &str = r"Software\Microsoft\Windows NT\CurrentVersion\Devices";
const ALL_VARIABLES: &str = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";

/// Services that are not shown. They can still be seen in Fast Task Manager.
const LEFT_ALONE: [&str; 33] = [
    "WinDefend",
    "WdNisSvc",
    "MDCoreSvc",
    "Sense",
    "SecurityHealthService",
    "webthreatdefsvc",
    "webthreatdefusersvc",
    "wscsvc",
    "MpsSvc",
    "BFE",
    "SgrmBroker",
    "VaultSvc",
    "SamSs",
    "Netlogon",
    "KeyIso",
    "CryptSvc",
    "EventLog",
    "wuauserv",
    "UsoSvc",
    "WaaSMedicSvc",
    "TrustedInstaller",
    "RpcSs",
    "RpcEptMapper",
    "DcomLaunch",
    "LSM",
    "PlugPlay",
    "Power",
    "ProfSvc",
    "gpsvc",
    "BrokerInfrastructure",
    "SystemEventsBroker",
    "CoreMessagingRegistrar",
    "StateRepository",
];

/// What takes it back, if that is not the same setting with the old value: a variable that is new has to go again, and
/// one that is gone is made again.
pub fn back(id: &str, value: &str, was: &str) -> Option<(String, String)> {
    for all in ["-all", ""] {
        if id == format!("pc:variable-new{all}") {
            return Some((format!("pc:variable{all} {}", value.split_once('=')?.0.trim()), String::new()));
        }
        if let Some(name) = id.strip_prefix(&format!("pc:variable{all} "))
            && value.is_empty()
        {
            return Some((format!("pc:variable-new{all}"), format!("{name}={was}")));
        }
    }
    None
}

fn wallpaper() -> windows::core::Result<IDesktopWallpaper> {
    unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL) }
}

fn plans() -> Vec<(String, String)> {
    let one = |at| unsafe {
        let (mut plan, mut size) = (GUID::zeroed(), size_of::<GUID>() as u32);
        let into = Some((&raw mut plan).cast());
        (PowerEnumerate(None, None, None, ACCESS_SCHEME, at, into, &mut size) == ERROR_SUCCESS).then_some(())?;
        let (mut name, mut size) = ([0u16; 200], 400);
        let _ = PowerReadFriendlyName(None, Some(&plan), None, None, Some(name.as_mut_ptr().cast()), &mut size);
        Some((format!("{plan:?}"), wide(&name)))
    };
    (0..50).map_while(one).filter(|p| !p.1.is_empty()).collect()
}

fn plan() -> Option<String> {
    let mut plan: *mut GUID = std::ptr::null_mut();
    unsafe {
        PowerGetActiveScheme(None, &mut plan).ok().ok()?;
        let text = format!("{:?}", *plan);
        let _ = LocalFree(Some(HLOCAL(plan.cast())));
        Some(text)
    }
}

fn name() -> String {
    let (mut text, mut long) = ([0u16; 300], 300);
    let _ = unsafe { GetComputerNameExW(ComputerNamePhysicalDnsHostname, Some(PWSTR(text.as_mut_ptr())), &mut long) };
    wide(&text)
}

fn printer() -> String {
    let (mut text, mut long) = ([0u16; 500], 500);
    let _ = unsafe { GetDefaultPrinterW(Some(PWSTR(text.as_mut_ptr())), &mut long) };
    wide(&text)
}

fn variables(machine: bool) -> Place {
    if machine { Place::new(MACHINE, ALL_VARIABLES) } else { Place::new(USER, "Environment") }
}

pub fn list() -> Vec<Live> {
    let mut found = Vec::new();
    if let Ok(paper) = wallpaper() {
        let now = unsafe { paper.GetWallpaper(PCWSTR::null()) }.map(|t| unsafe { shell::take_text(t) });
        let now = now.map(|t| t.to_string_lossy().into_owned()).unwrap_or_default();
        let words = "wallpaper background image picture photo";
        found.push(Live::new("wallpaper", DESKTOP, "Picture on the desktop", words, Kind::Picture(now)));
        if let Ok(now) = unsafe { paper.GetPosition() } {
            let ways = choices([
                ("4", "Fill the screen"),
                ("3", "Fit into it"),
                ("2", "Stretch it"),
                ("0", "In the middle"),
                ("1", "Side by side"),
                ("5", "Over all screens"),
            ]);
            let kind = with_now(ways, &now.0.to_string(), || "Something else".into());
            found.push(Live::new(
                "position",
                DESKTOP,
                "How the picture lies there",
                "wallpaper fit fill stretch tile span",
                kind,
            ));
        }
    }
    let words = "computer name rename hostname network";
    found.push(Live::new("name", NAME, "Name of this PC", words, Kind::Words(name())).note(RESTART).machine());
    if let (plans, Some(now)) = (plans(), plan())
        && plans.len() > 1
    {
        let kind = with_now(plans, &now, || "Something else".into());
        found.push(Live::new("plan", POWER, "Power plan", "high performance balanced power saver scheme", kind));
    }
    let hibernate = hive::value(&Place::new(MACHINE, r"SYSTEM\CurrentControlSet\Control\Power"), "HibernateEnabled");
    if let Some(now) = hibernate {
        let kind = Kind::Switch(now.data.first() == Some(&1));
        let words = "hibernation hiberfil.sys sleep disk space";
        found.push(Live::new("hibernate", POWER, "Hibernate, and the large file for it", words, kind).machine());
    }
    let printers: Vec<(String, String)> = hive::values(&Place::new(USER, PRINTER))
        .unwrap_or_default()
        .into_iter()
        .map(|v| (v.name.clone(), v.name))
        .collect();
    if let (now, false) = (printer(), printers.is_empty()) {
        let kind = with_now(printers, &now, || "None".into());
        found.push(Live::new("printer", PRINTERS, "Programs print on", "default printer paper pdf", kind));
    }
    for machine in [false, true] {
        let mut all = hive::values(&variables(machine)).unwrap_or_default();
        all.sort_by_key(|v| v.name.to_lowercase());
        for value in all {
            let Some(text) = hive::text_in(&value.data).filter(|_| !value.name.is_empty()) else { continue };
            let id = format!("variable{} {}", if machine { "-all" } else { "" }, value.name);
            let one = Live::new(id, VARIABLES, value.name, &format!("env path {text}"), Kind::Words(text.clone()));
            found.push(if machine { one.machine().head(EVERYBODY) } else { one.head(YOURS) });
        }
        let id = if machine { "variable-new-all" } else { "variable-new" };
        let one = Live::new(id, VARIABLES, "Add one", "new environment variable path env", Kind::Words(String::new()));
        found.push(if machine { one.machine().head(EVERYBODY) } else { one.head(YOURS) });
    }
    let mut all = services::list(false);
    all.sort_by_key(|s| s.title.to_lowercase());
    for service in all {
        // nothing that protects the PC, nothing without which it doesn't start, and no copies for one user, which end
        // with another number each time
        let copy = service.name.rsplit_once('_').is_some_and(|n| n.1.len() > 3 && u32::from_str_radix(n.1, 16).is_ok());
        if copy || LEFT_ALONE.iter().any(|l| l.eq_ignore_ascii_case(&service.name)) {
            continue;
        }
        let Some((when, _)) = services::asked(&service.name) else { continue };
        let ways = When::ALL.iter().enumerate().map(|(at, w)| (at.to_string(), w.1.to_string())).collect();
        let now = When::ALL.iter().position(|w| w.0 == when).unwrap_or(0);
        let kind = Kind::Pick(ways, now.to_string());
        let words = format!("service background {}", service.name);
        let head = if service.running { "Services that run now" } else { "Services that do not run now" };
        found.push(
            Live::new(format!("service {}", service.name), SERVICES, service.title, &words, kind).head(head).machine(),
        );
    }
    // one card after the other
    let (services, mut rest): (Vec<Live>, Vec<Live>) = found.into_iter().partition(|l| l.group == SERVICES);
    let (run, stand): (Vec<Live>, Vec<Live>) = services.into_iter().partition(|l| l.head.ends_with("that run now"));
    rest.extend(run);
    rest.extend(stand);
    rest
}

/// Programs that start from now on have the new ones.
fn tell_variables() {
    let (what, flags) = (LPARAM(w!("Environment").as_ptr() as isize), SMTO_ABORTIFHUNG);
    unsafe { SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), what, flags, 200, None) };
}

pub fn set(id: &str, value: &str) -> Done {
    let (what, rest) = id.split_once(' ').unwrap_or((id, ""));
    match what {
        "wallpaper" => {
            let set = |p: IDesktopWallpaper| unsafe { p.SetWallpaper(PCWSTR::null(), &HSTRING::from(value)) };
            wallpaper().and_then(set).map_err(plain)
        }
        "position" => {
            let way = DESKTOP_WALLPAPER_POSITION(value.parse().map_err(|_| "It can’t be set to this.")?);
            wallpaper().and_then(|p| unsafe { p.SetPosition(way) }).map_err(plain)
        }
        "name" => {
            let fine = |c: char| c.is_ascii_alphanumeric() || c == '-';
            let only_digits = value.chars().all(|c| c.is_ascii_digit());
            if !(1..=15).contains(&value.len())
                || !value.chars().all(fine)
                || only_digits
                || value.starts_with('-')
                || value.ends_with('-')
            {
                return Err("A name has up to 15 letters, digits and dashes.".into());
            }
            unsafe { SetComputerNameExW(ComputerNamePhysicalDnsHostname, &HSTRING::from(value)) }.map_err(plain)
        }
        "plan" => {
            let plan = GUID::try_from(value).map_err(|_| "There is no such plan.")?;
            unsafe { PowerSetActiveScheme(None, Some(&plan)) }.ok().map_err(plain)
        }
        "hibernate" => {
            // more than one value: a file is made or deleted with it
            let program = std::env::var("SystemRoot").map_err(|e| e.to_string())? + r"\System32\powercfg.exe";
            let mut command = std::process::Command::new(program);
            std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000); // no window
            let done = command.args(["/hibernate", if value == "1" { "on" } else { "off" }]).status();
            is_ok(done.is_ok_and(|d| d.success()))
        }
        "printer" => is_ok(unsafe { SetDefaultPrinterW(&HSTRING::from(value)) }.as_bool()),
        "variable-new" | "variable-new-all" => {
            let (name, value) = value.split_once('=').ok_or("Write it as NAME=value.")?;
            let (name, all) = (name.trim(), what.ends_with("all"));
            if name.is_empty() || value.is_empty() {
                return Err("Write it as NAME=value.".into());
            }
            if hive::value(&variables(all), name).is_some() {
                return Err(format!("{name} is there already."));
            }
            set(&format!("variable{} {name}", if all { "-all" } else { "" }), value)
        }
        "variable" | "variable-all" => {
            let place = variables(what == "variable-all");
            if value.is_empty() {
                hive::delete_value(&place, rest).map_err(|e| e.to_string())?;
            } else {
                let kind = match hive::value(&place, rest) {
                    Some(now) => now.kind,
                    None if value.contains('%') => REG_EXPAND_SZ.0,
                    None => REG_SZ.0,
                };
                let new = Value { name: rest.into(), kind, data: hive::text_data(value) };
                hive::set(&place, &new).map_err(|e| e.to_string())?;
            }
            tell_variables();
            Ok(())
        }
        "service" => {
            let when = value.parse::<usize>().ok().and_then(|v| When::ALL.get(v)).ok_or("It can’t be set to this.")?;
            services::run(rest, Job::Set(when.0))
        }
        _ => Err("There is no such setting.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::set as change;
    use super::*;

    /// With a variable of its own.
    #[test]
    fn a_variable_there_and_back() {
        let name = format!("FAST_APPS_TEST_{}", std::process::id());
        let now = || hive::value(&variables(false), &name).and_then(|v| hive::text_in(&v.data));
        let gone = change("pc:variable-new", &format!("{name}=a=b")).unwrap().unwrap();
        assert_eq!(now().as_deref(), Some("a=b"));
        assert!(change("pc:variable-new", &format!("{name}=c")).is_err(), "it is there");
        let id = format!("pc:variable {name}");
        assert_eq!(change(&id, "%TEMP%"), Ok(Some((id.clone(), "a=b".into()))));
        assert_eq!(change(&id, "%TEMP%"), Ok(None), "it is like that already");
        let again = change(&gone.0, &gone.1).unwrap().unwrap();
        assert_eq!(now(), None);
        change(&again.0, &again.1).unwrap();
        assert_eq!(now().as_deref(), Some("%TEMP%"));
        change(&id, "").unwrap();
        assert_eq!(now(), None);
        for wrong in ["x", "=x", "x="] {
            assert!(change("pc:variable-new", wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn what_protects_the_pc_is_not_shown() {
        for one in list().iter().filter(|l| l.group == SERVICES) {
            let name = one.id.strip_prefix("service ").unwrap();
            assert!(!["WinDefend", "MpsSvc", "RpcSs", "wuauserv"].iter().any(|n| n.eq_ignore_ascii_case(name)));
        }
    }

    #[test]
    fn names_that_are_refused() {
        for wrong in ["", "a b", "-a", "a-", "123", "sixteen-letters-x", "ü"] {
            assert!(set("name", wrong).is_err(), "{wrong}");
        }
    }
}
