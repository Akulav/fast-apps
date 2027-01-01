//! Turns the things in `tweaks.rs` off and on again. What was there before is written down first: if that fails, nothing
//! is changed. Putting back looks first, and leaves alone what something else has changed meanwhile.
//!
//! What belongs to the whole PC is changed by a second process with an administrator's rights, `--change`. It trusts
//! nothing it is told: only names from the list, and only numbers.

use fast_common::hive::{self, Place};
use fast_common::{registry, shell};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::{REG_DWORD, REG_SZ};
use windows::Win32::System::Services::*;
use windows::Win32::System::TaskScheduler::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BSTR, HSTRING, PCWSTR};

use crate::KEY;
use crate::tweaks::{self, Data, Part, Tweak};

/// Under this key stand the values from before, one for each tweak that was made.
fn before() -> String {
    format!("{KEY}\\Before")
}

/// What a part was, or is.
#[derive(Clone, Debug, PartialEq)]
pub enum Was {
    /// The value isn't there, and Windows does what it does by itself.
    Nothing,
    Number(u32),
    Text(String),
    /// This Windows has no such service or task, or doesn't show it.
    Missing,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    /// There is nothing to change on this PC.
    Missing,
    Open,
    Done,
}

// ---- what there is ----

fn place(machine: bool, key: &str) -> Place {
    Place::new(if machine { hive::MACHINE } else { hive::USER }, key)
}

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

fn service(name: &str, access: u32) -> windows::core::Result<Handle> {
    unsafe {
        let manager = Handle(OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?);
        Ok(Handle(OpenServiceW(manager.0, &HSTRING::from(name), access)?))
    }
}

/// How a service starts: 2 by itself, 3 when it is needed, 4 never.
fn start_of(name: &str) -> Option<u32> {
    let service = service(name, SERVICE_QUERY_CONFIG).ok()?;
    // Windows never needs more than this
    let mut room = vec![0u64; 1024];
    let (config, mut needed) = (room.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>(), 0);
    unsafe { QueryServiceConfigW(service.0, Some(config), (room.len() * 8) as u32, &mut needed) }.ok()?;
    Some(unsafe { (*config).dwStartType }.0)
}

fn set_start(name: &str, start: u32) -> windows::core::Result<()> {
    let service = service(name, SERVICE_CHANGE_CONFIG | SERVICE_STOP | SERVICE_START)?;
    unsafe {
        let (kind, error) = (ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE), SERVICE_ERROR(SERVICE_NO_CHANGE));
        let (none, start) = (PCWSTR::null(), SERVICE_START_TYPE(start));
        ChangeServiceConfigW(service.0, kind, start, error, none, none, None, none, none, none, none)?;
        if start == SERVICE_DISABLED {
            let _ = ControlService(service.0, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default());
        } else if start == SERVICE_AUTO_START {
            let _ = StartServiceW(service.0, None);
        }
    }
    Ok(())
}

fn task(path: &str) -> windows::core::Result<IRegisteredTask> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let tasks: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let none = VARIANT::default();
        tasks.Connect(&none, &none, &none, &none)?;
        tasks.GetFolder(&BSTR::from("\\"))?.GetTask(&BSTR::from(path))
    }
}

fn read(part: &Part) -> Was {
    match part {
        Part::Value(machine, key, name, _) => match hive::value(&place(*machine, key), name) {
            None => Was::Nothing,
            Some(v) if v.kind == REG_DWORD.0 && v.data.len() == 4 => {
                Was::Number(u32::from_le_bytes([v.data[0], v.data[1], v.data[2], v.data[3]]))
            }
            Some(v) if v.kind == REG_SZ.0 => hive::text_in(&v.data).map_or(Was::Missing, Was::Text),
            // of a kind that Windows never writes there: not ours to change
            Some(_) => Was::Missing,
        },
        Part::Service(name) => start_of(name).map_or(Was::Missing, Was::Number),
        Part::Task(path) => match task(path).and_then(|t| unsafe { t.Enabled() }) {
            Ok(on) => Was::Number(on.as_bool() as u32),
            Err(_) => Was::Missing,
        },
    }
}

/// What a part is to be.
fn wanted(part: &Part) -> Was {
    match part {
        Part::Value(.., Data::Number(number)) => Was::Number(*number),
        Part::Value(.., Data::Text(text)) => Was::Text(text.to_string()),
        Part::Service(_) => Was::Number(SERVICE_DISABLED.0),
        Part::Task(_) => Was::Number(0),
    }
}

/// Is it as it is to be, or even stricter? What somebody set stricter must never be loosened.
fn fits(part: &Part, now: &Was) -> bool {
    let stricter = match (part, now) {
        (Part::Value(_, _, "AllowTelemetry", _), Was::Number(0)) => true,
        // without other PCs, and without the service for it
        (Part::Value(_, _, "DODownloadMode", _), Was::Number(99 | 100)) => true,
        (Part::Value(_, _, "MenuShowDelay", _), Was::Text(text)) => text.parse::<u32>().is_ok_and(|t| t < 100),
        _ => false,
    };
    stricter || *now == wanted(part)
}

pub fn state(tweak: &Tweak) -> State {
    state_of(tweak.parts.iter().map(|p| {
        let now = read(p);
        let fits = fits(p, &now);
        (now, fits)
    }))
}

/// For each part what it is, and if that fits.
fn state_of(parts: impl Iterator<Item = (Was, bool)>) -> State {
    let parts: Vec<(Was, bool)> = parts.filter(|(now, _)| *now != Was::Missing).collect();
    match parts.iter().all(|(_, fits)| *fits) {
        _ if parts.is_empty() => State::Missing,
        true => State::Done,
        false => State::Open,
    }
}

// ---- changing ----

fn write(part: &Part, what: &Was) -> Result<(), String> {
    let failed = |e: windows::core::Error| e.message().trim().to_string();
    match (part, what) {
        (_, Was::Missing) => Ok(()),
        (Part::Value(machine, key, name, _), what) => {
            let place = place(*machine, key);
            let (kind, data) = match what {
                Was::Number(number) => (REG_DWORD.0, number.to_le_bytes().to_vec()),
                Was::Text(text) => (REG_SZ.0, hive::text_data(text)),
                _ => {
                    if hive::value(&place, name).is_some() {
                        hive::delete_value(&place, name).map_err(|e| e.to_string())?;
                    }
                    // a key for rules that says nothing any more was made for ours. One that stands for a part of Windows
                    // would replace that part even when it is empty, and so would the one around it.
                    let small = key.to_lowercase();
                    let empty = |place: &Place| {
                        hive::read(place).is_ok_and(|(keys, values)| keys.is_empty() && values.is_empty())
                    };
                    let part = small.contains("\\clsid\\");
                    if (part || small.contains("\\policies\\")) && empty(&place) {
                        let _ = hive::delete_key(&place);
                        if let Some(around) = place.parent().filter(|p| part && empty(p)) {
                            let _ = hive::delete_key(&around);
                        }
                    }
                    return Ok(());
                }
            };
            if !hive::exists(&place) {
                hive::create(&place).map_err(|e| e.to_string())?;
            }
            hive::set(&place, &hive::Value { name: name.to_string(), kind, data }).map_err(|e| e.to_string())
        }
        (Part::Service(name), Was::Number(start @ 2..=4)) => set_start(name, *start).map_err(failed),
        (Part::Task(path), Was::Number(on)) => {
            let on = VARIANT_BOOL::from(*on != 0);
            task(path).and_then(|t| unsafe { t.SetEnabled(on) }).map_err(failed)
        }
        _ => Err("That can’t be written there.".into()),
    }
}

fn to_text(was: &[Was]) -> String {
    let one = |was: &Was| match was {
        Was::Nothing => "-".to_string(),
        Was::Number(number) => format!("n{number}"),
        Was::Text(text) => format!("t{}", text.replace('\n', " ")),
        Was::Missing => "x".into(),
    };
    was.iter().map(one).collect::<Vec<_>>().join("\n")
}

fn from_text(text: &str, count: usize) -> Option<Vec<Was>> {
    let one = |line: &str| match (line.chars().next()?, line.get(1..)?) {
        ('-', "") => Some(Was::Nothing),
        ('x', "") => Some(Was::Missing),
        ('n', number) => number.parse().ok().map(Was::Number),
        ('t', text) => Some(Was::Text(text.into())),
        _ => None,
    };
    let was: Vec<Was> = text.split('\n').map(one).collect::<Option<_>>()?;
    (was.len() == count).then_some(was)
}

/// What a tweak was before, if it was made here.
fn kept(tweak: &Tweak) -> Option<Vec<Was>> {
    from_text(&registry::read_text(&before(), tweak.id)?, tweak.parts.len())
}

/// The tweaks that were made here.
pub fn made() -> Vec<&'static Tweak> {
    tweaks::ALL.iter().filter(|t| kept(t).is_some()).collect()
}

/// For one part: what is there, what is to come, and whether that is to be written. Something else may have changed it
/// since: then it is not ours any more.
fn back(now: &Was, wanted: &Was, was: &Was) -> Was {
    if now == wanted && *was != Was::Missing { was.clone() } else { Was::Missing }
}

/// What the other process is told: a name alone turns it off, with values it is put back.
fn order(tweak: &Tweak, back: Option<&[Was]>) -> String {
    let Some(was) = back else { return tweak.id.into() };
    format!("{}={}", tweak.id, to_text(was).replace('\n', ","))
}

/// Carries out one such order. Only parts that belong to the whole PC, and only as `tweaks.rs` has them.
fn obey(order: &str) -> Result<(), String> {
    let wrong = || format!("Not understood: {order}");
    let (id, values) = order.split_once('=').map_or((order, None), |(id, v)| (id, Some(v)));
    let tweak = tweaks::find(id).ok_or_else(wrong)?;
    let turn_off = values.is_none();
    let values = match values {
        Some(values) => from_text(&values.replace(',', "\n"), tweak.parts.len()).ok_or_else(wrong)?,
        None => tweak.parts.iter().map(wanted).collect(),
    };
    if tweak.parts.iter().zip(&values).any(|(p, v)| p.machine() && matches!(v, Was::Text(_))) {
        return Err(wrong());
    }
    let mut result = Ok(());
    for (part, value) in tweak.parts.iter().zip(&values).filter(|(p, _)| p.machine()) {
        // a service or a task may be missing here, and what is stricter stays
        let now = read(part);
        if now != Was::Missing && !(turn_off && fits(part, &now)) {
            result = result.and(write(part, value));
        }
    }
    result
}

/// The process with an administrator's rights.
pub fn obey_all(orders: impl Iterator<Item = String>) -> i32 {
    orders.map(|order| obey(&order)).filter(|r| r.is_err()).count() as i32
}

/// What became of it.
#[derive(Debug, Default, PartialEq)]
pub struct Done {
    pub changed: usize,
    /// Those that didn't change, by their titles.
    pub stayed: Vec<&'static str>,
    /// Windows asked for permission and didn't get it.
    pub refused: bool,
    /// Some of it is seen only after signing in again.
    pub sign_in: bool,
}

/// Turns these off, or puts them back. Returns when it is done; Windows may ask the user meanwhile.
pub fn change(all: &[&'static Tweak], on: bool) -> Done {
    let mut done = Done::default();
    let (mut orders, mut tried) = (Vec::new(), Vec::new());
    for tweak in all {
        let now: Vec<Was> = tweak.parts.iter().map(read).collect();
        let plan: Vec<Was> = if on {
            // written down and read again before anything changes. What is kept already is from before all of this.
            if kept(tweak).is_none() {
                registry::write_text(&before(), tweak.id, &to_text(&now));
            }
            if kept(tweak).is_none() {
                done.stayed.push(tweak.title);
                continue;
            }
            let plan = |(now, part): (&Was, &Part)| {
                if *now == Was::Missing || fits(part, now) { Was::Missing } else { wanted(part) }
            };
            now.iter().zip(tweak.parts).map(plan).collect()
        } else {
            let Some(was) = kept(tweak) else { continue };
            let parts = now.iter().zip(tweak.parts).zip(&was);
            parts.map(|((now, part), was)| back(now, &wanted(part), was)).collect()
        };
        for (part, value) in tweak.parts.iter().zip(&plan).filter(|(p, _)| !p.machine()) {
            let _ = write(part, value); // it is read again below
        }
        let open = |(part, value): (&Part, &Was)| part.machine() && *value != Was::Missing && read(part) != *value;
        if tweak.parts.iter().zip(&plan).any(open) {
            orders.push(order(tweak, (!on).then_some(&plan)));
        }
        tried.push((*tweak, plan));
    }
    if !orders.is_empty() {
        if shell::elevated() {
            obey_all(orders.into_iter());
        } else if let Ok(program) = std::env::current_exe() {
            // only names from the list, numbers and signs: nothing that needs quotes
            done.refused = shell::run_elevated(&program, &format!("--change {}", orders.join(" "))).is_none();
        }
    }
    for (tweak, plan) in tried {
        let fits = tweak.parts.iter().zip(&plan).all(|(p, v)| *v == Was::Missing || read(p) == *v);
        if fits {
            done.changed += 1;
            done.sign_in |= tweak.seen == tweaks::Seen::SignIn;
        } else {
            done.stayed.push(tweak.title);
        }
        // nothing to put back: it is as it was
        let untouched = || {
            let was = kept(tweak);
            was.is_some_and(|w| tweak.parts.iter().zip(&w).all(|(p, w)| *w == Was::Missing || read(p) == *w))
        };
        if (!on && fits) || (on && !fits && untouched()) {
            registry::delete_value(&before(), tweak.id);
        }
    }
    registry::delete_if_empty(&before());
    tell_windows();
    done
}

/// The desktop and the taskbar look again at what changed.
fn tell_windows() {
    for what in ["TraySettings", "Policy"] {
        let what = HSTRING::from(what);
        let (words, flags) = (LPARAM(what.as_ptr() as isize), SMTO_ABORTIFHUNG);
        unsafe { SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), words, flags, 200, None) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tweaks::{Advice, Seen};

    #[test]
    fn kept_as_text() {
        let all = vec![Was::Nothing, Was::Number(4_000_000_000), Was::Text("400".into()), Was::Missing];
        assert_eq!(to_text(&all), "-\nn4000000000\nt400\nx");
        assert_eq!(from_text(&to_text(&all), 4), Some(all.clone()));
        assert_eq!(from_text(&to_text(&all), 3), None);
        for broken in ["", "n", "n-1", "nfoo", "-1", "x2", "ü"] {
            assert_eq!(from_text(broken, 1), None, "{broken}");
        }
    }

    #[test]
    fn orders_that_are_refused() {
        for order in ["", "no-such-thing", "widgets=", "widgets=t1", "widgets=-,-", "widgets=n1;n2", "recall=-"] {
            assert!(obey(order).is_err(), "{order}");
        }
    }

    #[test]
    fn what_is_done() {
        let (one, zero, no) = (Was::Number(1), Was::Number(0), Was::Missing);
        assert_eq!(state_of([(no.clone(), false)].into_iter()), State::Missing);
        assert_eq!(state_of([(no, false), (zero.clone(), true)].into_iter()), State::Done);
        assert_eq!(state_of([(Was::Nothing, false), (zero.clone(), true)].into_iter()), State::Open);
        // changed by something else since: it stays
        assert_eq!(back(&one, &zero, &Was::Nothing), Was::Missing);
        assert_eq!(back(&zero, &zero, &Was::Nothing), Was::Nothing);
    }

    #[test]
    fn stricter_is_fine() {
        let part = |id: &str| &tweaks::find(id).unwrap().parts[0];
        for (id, fine, open) in [("diagnostics", 0, 3), ("sharing-updates", 99, 1)] {
            assert!(fits(part(id), &Was::Number(fine)) && !fits(part(id), &Was::Number(open)), "{id}");
            assert!(fits(part(id), &wanted(part(id))) && !fits(part(id), &Was::Nothing), "{id}");
        }
        assert!(
            fits(part("menu-delay"), &Was::Text("0".into())) && !fits(part("menu-delay"), &Was::Text("400".into()))
        );
    }

    /// Only with values of its own, in a key of its own.
    #[test]
    fn there_and_back() {
        const PLACE: &str = "Software\\Akulav\\Test debloat";
        static TEST: Tweak = Tweak {
            id: "test-only",
            group: tweaks::ADS,
            title: "Test",
            what: "",
            advice: Advice::Yes,
            seen: Seen::SignIn,
            parts: &[
                Part::Value(false, PLACE, "number", Data::Number(0)),
                Part::Value(false, PLACE, "text", Data::Text("100")),
                Part::Value(false, PLACE, "new", Data::Number(7)),
                Part::Service("AkulavNoSuchService"),
                Part::Task("\\Akulav\\No such task"),
            ],
        };
        let key = place(false, PLACE);
        let _ = hive::delete_key(&key);
        registry::write_number(PLACE, "number", 5);
        registry::write_text(PLACE, "text", "400");
        assert_eq!(state(&TEST), State::Open);

        let done = change(&[&TEST], true);
        assert_eq!((done.changed, done.stayed.len(), done.refused, done.sign_in), (1, 0, false, true));
        assert_eq!(state(&TEST), State::Done);
        // once more: what was kept is still from before
        change(&[&TEST], true);
        assert_eq!(kept(&TEST).unwrap()[0], Was::Number(5));
        // something else changes one of them, and that stays
        registry::write_text(PLACE, "text", "250");

        assert_eq!(change(&[&TEST], false).changed, 1);
        assert_eq!(registry::read_number(PLACE, "number"), Some(5));
        assert_eq!(registry::read_text(PLACE, "text").as_deref(), Some("250"));
        assert_eq!(registry::read_number(PLACE, "new"), None);
        assert_eq!(kept(&TEST), None);
        hive::delete_key(&key).unwrap();
    }

    /// What stands for a part of Windows leaves no empty key behind: that would count as well.
    #[test]
    fn no_empty_key_stays() {
        const PLACE: &str = "Software\\Akulav\\Test debloat parts\\CLSID\\{1}\\Server";
        let part = Part::Value(false, PLACE, "", Data::Text(""));
        let around = place(false, "Software\\Akulav\\Test debloat parts\\CLSID");
        assert_eq!(read(&part), Was::Nothing);
        write(&part, &wanted(&part)).unwrap();
        assert!(read(&part) == Was::Text(String::new()) && fits(&part, &read(&part)));
        write(&part, &Was::Nothing).unwrap();
        assert!(!hive::exists(&place(false, PLACE)) && !hive::exists(&around.join("{1}")) && hive::exists(&around));
        hive::delete_key(&around.parent().unwrap()).unwrap();
    }

    /// By hand, with a task made for it: `schtasks /create /tn "Akulav test" /tr cmd.exe /sc once /st 00:00`.
    #[test]
    #[ignore = "needs a task of its own"]
    fn a_task() {
        let part = Part::Task("\\Akulav test");
        assert_eq!(read(&part), Was::Number(1));
        write(&part, &wanted(&part)).unwrap();
        assert_eq!(read(&part), Was::Number(0));
        write(&part, &Was::Number(1)).unwrap();
        assert_eq!(read(&part), Was::Number(1));
    }
}
