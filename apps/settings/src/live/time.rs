//! The time zone, where the time comes from, and how dates and numbers are written.

use fast_common::hive::{self, MACHINE, Place, Value};
use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, LPARAM, WPARAM};
use windows::Win32::Globalization::*;
use windows::Win32::Security::*;
use windows::Win32::System::Registry::{REG_DWORD, REG_SZ};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::System::Time::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use super::{Done, Kind, Live, is_ok, plain, wide, with_now};

const TIME: &str = "Date and time";
const FORMATS: &str = "How dates and numbers look";
const CLOCK: &str = r"SYSTEM\CurrentControlSet\Services\W32Time\Parameters";
const ZONE_BY_ITSELF: &str = r"SYSTEM\CurrentControlSet\Services\tzautoupdate";

fn zones() -> Vec<DYNAMIC_TIME_ZONE_INFORMATION> {
    let one = |at| {
        let mut zone = DYNAMIC_TIME_ZONE_INFORMATION::default();
        (unsafe { EnumDynamicTimeZoneInformation(at, &mut zone) } == ERROR_SUCCESS.0).then_some(zone)
    };
    (0..1000).map_while(one).collect()
}

fn clock(name: &str) -> String {
    let value = hive::value(&Place::new(MACHINE, CLOCK), name).and_then(|v| hive::text_in(&v.data));
    value.unwrap_or_default()
}

fn by_itself() -> Option<u32> {
    let data = hive::value(&Place::new(MACHINE, ZONE_BY_ITSELF), "Start")?.data;
    Some(u32::from_le_bytes(data.try_into().ok()?))
}

/// What it is called, its words, which number Windows has for it, and what one may choose.
type Format = (&'static str, &'static str, &'static str, u32, &'static [(&'static str, &'static str)]);
const ALL: [Format; 6] = [
    (
        "date",
        "Short date",
        "format day month year",
        LOCALE_SSHORTDATE,
        &[
            ("dd.MM.yyyy", "31.12.2026"),
            ("dd/MM/yyyy", "31/12/2026"),
            ("dd-MM-yyyy", "31-12-2026"),
            ("yyyy-MM-dd", "2026-12-31"),
            ("M/d/yyyy", "12/31/2026"),
            ("d MMM yyyy", "31 Dec 2026"),
        ],
    ),
    (
        "time",
        "Time",
        "format 24 12 hours am pm clock",
        LOCALE_SSHORTTIME,
        &[("HH:mm", "18:05"), ("h:mm tt", "6:05 PM")],
    ),
    (
        "week",
        "The week begins on",
        "first day monday sunday calendar",
        LOCALE_IFIRSTDAYOFWEEK,
        &[("0", "Monday"), ("5", "Saturday"), ("6", "Sunday")],
    ),
    (
        "units",
        "Units",
        "metric imperial measurement inches miles",
        LOCALE_IMEASURE,
        &[("0", "Metres"), ("1", "Inches")],
    ),
    (
        "decimal",
        "Before the decimals",
        "decimal point comma separator numbers",
        LOCALE_SDECIMAL,
        &[(".", "A point: 1.5"), (",", "A comma: 1,5")],
    ),
    (
        "thousands",
        "Between the thousands",
        "thousand separator grouping numbers",
        LOCALE_STHOUSAND,
        &[
            (",", "A comma: 1,000"),
            (".", "A point: 1.000"),
            ("\u{a0}", "A space: 1 000"),
            ("'", "An apostrophe: 1'000"),
        ],
    ),
];

fn format(number: u32) -> String {
    let mut text = [0u16; 100];
    unsafe { GetLocaleInfoW(LOCALE_USER_DEFAULT, number, Some(&mut text)) };
    wide(&text)
}

pub fn list() -> Vec<Live> {
    let mut found = Vec::new();
    let mut now = DYNAMIC_TIME_ZONE_INFORMATION::default();
    unsafe { GetDynamicTimeZoneInformation(&mut now) };
    let mut zones = zones();
    zones.sort_by_key(|z| std::cmp::Reverse(z.Bias));
    let words = |z: &DYNAMIC_TIME_ZONE_INFORMATION| {
        let (ahead, name) = (-z.Bias, wide(&z.StandardName));
        let sign = if ahead < 0 { '−' } else { '+' };
        (wide(&z.TimeZoneKeyName), format!("UTC{sign}{}:{:02}  {name}", ahead.abs() / 60, ahead.abs() % 60))
    };
    let kind = with_now(zones.iter().map(words).collect(), &wide(&now.TimeZoneKeyName), || wide(&now.StandardName));
    found.push(Live::new("zone", TIME, "Time zone", "timezone region country utc gmt", kind));
    if let Some(start) = by_itself() {
        let kind = Kind::Switch(start == 3);
        found
            .push(Live::new("zone-itself", TIME, "Find the time zone by itself", "automatic location", kind).machine());
    }
    let kind = Kind::Switch(!clock("Type").eq_ignore_ascii_case("NoSync"));
    found.push(
        Live::new("sync", TIME, "Set the clock by the internet", "automatic ntp sync time server", kind).machine(),
    );
    let server = clock("NtpServer").split([',', ' ']).next().unwrap_or_default().to_string();
    let kind = Kind::Words(server);
    found.push(Live::new("server", TIME, "Where the time comes from", "ntp time server internet", kind).machine());
    for (id, name, words, number, all) in ALL {
        let now = format(number);
        let all = all.iter().map(|(value, words)| (value.to_string(), words.to_string())).collect();
        found
            .push(Live::new(id, FORMATS, name, &format!("{words} region"), with_now(all, &now, || now.clone())).free());
    }
    found
}

/// Users may change the time zone, but have to say so first.
fn may_change_zone() -> Done {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &mut token).map_err(plain)?;
        let mut right = TOKEN_PRIVILEGES { PrivilegeCount: 1, ..Default::default() };
        right.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
        let done = LookupPrivilegeValueW(None, w!("SeTimeZonePrivilege"), &mut right.Privileges[0].Luid)
            .and_then(|()| AdjustTokenPrivileges(token, false, Some(&right), 0, None, None));
        let _ = windows::Win32::Foundation::CloseHandle(token);
        done.map_err(plain)
    }
}

/// The clocks of other programs look again.
fn tell(words: PCWSTR, message: u32) {
    let (words, flags) = (LPARAM(words.as_ptr() as isize), SMTO_ABORTIFHUNG);
    unsafe { SendMessageTimeoutW(HWND_BROADCAST, message, WPARAM(0), words, flags, 200, None) };
}

pub fn set(id: &str, value: &str) -> Done {
    let machine = |key: &str, name: &str, kind: u32, data: Vec<u8>| {
        hive::set(&Place::new(MACHINE, key), &Value { name: name.into(), kind, data }).map_err(|e| e.to_string())
    };
    match id {
        "zone" => {
            let zone = zones().into_iter().find(|z| wide(&z.TimeZoneKeyName) == value);
            may_change_zone()?;
            unsafe { SetDynamicTimeZoneInformation(&zone.ok_or("There is no such time zone.")?) }.map_err(plain)?;
            tell(PCWSTR::null(), WM_TIMECHANGE);
            Ok(())
        }
        "zone-itself" => {
            let start: u32 = if value == "1" { 3 } else { 4 };
            machine(ZONE_BY_ITSELF, "Start", REG_DWORD.0, start.to_le_bytes().into())
        }
        "sync" => {
            let kind = if value == "1" { "NTP" } else { "NoSync" };
            machine(CLOCK, "Type", REG_SZ.0, hive::text_data(kind))?;
            again()
        }
        "server" => {
            let fine = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':');
            if value.is_empty() || !value.chars().all(fine) {
                return Err("That is no address of a server. One is time.windows.com.".into());
            }
            machine(CLOCK, "NtpServer", REG_SZ.0, hive::text_data(&format!("{value},0x9")))?;
            again()
        }
        _ => {
            let one = ALL.iter().find(|a| a.0 == id).ok_or("There is no such setting.")?;
            let write =
                |number, text: &str| unsafe { SetLocaleInfoW(LOCALE_USER_DEFAULT, number, &HSTRING::from(text)) };
            write(one.3, value).map_err(plain)?;
            if id == "time" {
                // the long one, with the seconds, goes with it
                let long = value.replacen("mm", "mm:ss", 1);
                write(LOCALE_STIMEFORMAT, &long).map_err(plain)?;
            }
            tell(w!("intl"), WM_SETTINGCHANGE);
            is_ok(format(one.3) == value)
        }
    }
}

/// The service reads its settings when it starts. If it doesn't run now, that is fine too.
fn again() -> Done {
    use fast_common::services::{self, Job, When};
    if services::asked("W32Time").is_some_and(|a| a.0 == When::Never) {
        services::run("W32Time", Job::Set(When::Needed))?;
    }
    let _ = services::run("W32Time", Job::Restart).or_else(|_| services::run("W32Time", Job::Start));
    Ok(())
}
