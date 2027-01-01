//! Which programs start with Windows, which ones may say something, and which ones may look and listen.

use std::collections::HashMap;

use fast_common::hive::{self, Place, USER, Value};
use fast_common::{registry, shell, startup};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ};

use super::{Done, Kind, Live, is_ok};

const START: &str = "Programs that start with Windows";
const WORDS: &str = "Notifications";
const PRIVACY: &str = "What apps may do";
const NOTES: &str = r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";
const PUSH: &str = r"Software\Microsoft\Windows\CurrentVersion\PushNotifications";
const CONSENT: &str = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore";

/// What Windows calls it, what people call it, other words, and if each app is shown as well.
const RIGHTS: [(&str, &str, &str, bool); 20] = [
    ("webcam", "See through the camera", "camera webcam video privacy", true),
    ("microphone", "Listen with the microphone", "microphone record audio privacy", true),
    ("location", "Know where you are", "location gps position privacy", true),
    ("userNotificationListener", "Read your notifications", "notifications privacy", false),
    ("userAccountInformation", "Know your name and picture", "account info privacy", false),
    ("contacts", "See your contacts", "contacts people privacy", false),
    ("appointments", "See your calendar", "calendar appointments privacy", false),
    ("phoneCall", "Make phone calls", "phone calls privacy", false),
    ("phoneCallHistory", "See whom you called", "call history privacy", false),
    ("email", "Read your mail", "email mail privacy", false),
    ("userDataTasks", "See your tasks", "tasks privacy", false),
    ("chat", "Read text messages", "messaging sms chat privacy", false),
    ("radios", "Switch Bluetooth and Wi-Fi", "radios bluetooth wifi privacy", false),
    ("bluetoothSync", "Talk to devices without pairing", "other devices sync beacons privacy", false),
    ("appDiagnostics", "See which other apps run", "diagnostics privacy", false),
    ("documentsLibrary", "Open your documents", "documents library files privacy", false),
    ("picturesLibrary", "Open your pictures", "pictures library photos privacy", false),
    ("videosLibrary", "Open your videos", "videos library films privacy", false),
    ("musicLibrary", "Open your music", "music library privacy", false),
    ("broadFileSystemAccess", "Open all your files", "file system access privacy", false),
];

fn allowed(key: &str) -> Option<bool> {
    registry::read_text(key, "Value").map(|v| v.eq_ignore_ascii_case("Allow"))
}

pub fn list() -> Vec<Live> {
    let mut found = Vec::new();
    for (at, entry) in startup::list().into_iter().enumerate() {
        // two can have the same name: which one it is says the place
        let id = format!("start {} {} {}", entry.place, entry.everyone as u32, entry.title);
        let id = if found.iter().any(|f: &Live| f.id == id) { format!("{id} {at}") } else { id };
        let words = format!("startup autostart boot {}", entry.command);
        let one = Live::new(id, START, entry.title, &words, Kind::Switch(entry.on));
        found.push(if entry.everyone { one.machine() } else { one });
    }

    // what Windows knows an app by, and its name
    let apps: HashMap<String, String> = shell::installed_apps(|_| true).into_iter().collect();
    let on = registry::read_number(PUSH, "ToastEnabled") != Some(0);
    let all = "toast banner popup quiet messages action center";
    found.push(Live::new("notes", WORDS, "Programs may show notifications", all, Kind::Switch(on)));
    let sound = registry::read_number(NOTES, "NOC_GLOBAL_SETTING_ALLOW_NOTIFICATION_SOUND") != Some(0);
    found.push(Live::new("notes-sound", WORDS, "With a sound", "notifications quiet mute", Kind::Switch(sound)));
    let lock = registry::read_number(NOTES, "NOC_GLOBAL_SETTING_ALLOW_TOASTS_ABOVE_LOCK") != Some(0);
    found.push(Live::new("notes-lock", WORDS, "On the lock screen too", "notifications privacy", Kind::Switch(lock)));
    let mut each: Vec<Live> = Vec::new();
    for id in registry::names_of(HKEY_CURRENT_USER, NOTES, true) {
        // Windows' own parts have names that say nothing to anybody
        let Some(name) = apps.get(&id) else { continue };
        let on = registry::read_number(&format!("{NOTES}\\{id}"), "Enabled") != Some(0);
        let one = Live::new(format!("note {id}"), WORDS, name, "notifications toast messages", Kind::Switch(on));
        each.push(one.head("Who may show some"));
    }
    each.sort_by_key(|e| e.name.to_lowercase());
    found.extend(each);

    let mut each: Vec<Live> = Vec::new();
    for (right, name, words, apart) in RIGHTS {
        let key = format!("{CONSENT}\\{right}");
        let Some(on) = allowed(&key) else { continue };
        found.push(Live::new(format!("may {right}"), PRIVACY, name, words, Kind::Switch(on)));
        if !apart {
            continue;
        }
        let here = each.len();
        if let Some(on) = allowed(&format!("{key}\\NonPackaged")) {
            let id = format!("may {right}\\NonPackaged");
            let words = format!("{words} desktop apps");
            each.push(
                Live::new(id, PRIVACY, "Programs that are not from the store", &words, Kind::Switch(on)).head(name),
            );
        }
        for family in registry::names_of(HKEY_CURRENT_USER, &key, true) {
            let Some(on) = allowed(&format!("{key}\\{family}")).filter(|_| family != "NonPackaged") else { continue };
            let app = apps.iter().find(|a| a.0.strip_prefix(&*family).is_some_and(|r| r.starts_with('!')));
            let Some((_, app)) = app else { continue };
            each.push(Live::new(format!("may {right}\\{family}"), PRIVACY, app, words, Kind::Switch(on)).head(name));
        }
        each[here..].sort_by_key(|e| (!e.id.ends_with("NonPackaged"), e.name.to_lowercase()));
    }
    found.extend(each);
    found
}

pub fn set(id: &str, value: &str) -> Done {
    let (what, rest) = id.split_once(' ').unwrap_or((id, ""));
    let on = value == "1";
    let number = |key: &str, name: &str| {
        registry::write_number(key, name, on as u32);
        is_ok(registry::read_number(key, name) == Some(on as u32))
    };
    match what {
        "start" => {
            let place = list().iter().filter(|l| l.group == START).position(|l| l.id == id).ok_or("It is gone.")?;
            let all = startup::list();
            is_ok(all.get(place).is_some_and(|entry| startup::set(entry, on)))
        }
        "notes" => number(PUSH, "ToastEnabled"),
        "notes-sound" => number(NOTES, "NOC_GLOBAL_SETTING_ALLOW_NOTIFICATION_SOUND"),
        "notes-lock" => number(NOTES, "NOC_GLOBAL_SETTING_ALLOW_TOASTS_ABOVE_LOCK"),
        "note" => number(&format!("{NOTES}\\{rest}"), "Enabled"),
        "may" => {
            let data = hive::text_data(if on { "Allow" } else { "Deny" });
            let place = Place::new(USER, &format!("{CONSENT}\\{rest}"));
            hive::set(&place, &Value { name: "Value".into(), kind: REG_SZ.0, data }).map_err(|e| e.to_string())
        }
        _ => Err("There is no such setting.".into()),
    }
}
