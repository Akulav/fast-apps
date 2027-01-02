//! Which app opens a kind of file. Windows signs what the user chose (`UserChoice`) and undoes any other way to change
//! that, so it is never touched: here only types are taken that nobody chose an app for, through the same key of this
//! user that a program's setup writes. For all others Windows' own page opens, where the user chooses. What was there is
//! written down and comes back.

use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;
use windows::core::HSTRING;

use crate::apps::{self, App};
use crate::registry::{delete_if_empty, delete_key, delete_value, names, read_text, write_text};
use crate::{hive, shell};

const CLASSES: &str = "Software\\Classes";

/// The types that matter: an app that opens these is the one people call the default.
pub fn everyday(app: &App) -> &'static [&'static str] {
    match app.exe {
        e if e == apps::PHOTOS.exe => &["jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "heic", "avif"],
        e if e == apps::VIDEOS.exe => &["mp4", "mkv", "webm", "avi", "mov", "m4v", "wmv"],
        e if e == apps::NOTEPAD.exe => &["txt", "log", "ini"],
        _ => &[],
    }
}

fn types(app: &App) -> String {
    format!("Software\\Akulav\\{}\\Capabilities\\FileAssociations", app.name)
}

fn before(app: &App) -> String {
    format!("Software\\Akulav\\{}\\Before", app.name)
}

/// What opens a type now, as Windows sees it with everything the user chose.
fn current(apps: &IApplicationAssociationRegistration, extension: &str) -> Option<String> {
    unsafe {
        let name = apps.QueryCurrentDefault(&HSTRING::from(extension), AT_FILEEXTENSION, AL_EFFECTIVE).ok()?;
        let text = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as _));
        text.filter(|t| !t.is_empty())
    }
}

fn registration() -> Option<IApplicationAssociationRegistration> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        CoCreateInstance(&ApplicationAssociationRegistration, None, CLSCTX_INPROC_SERVER).ok()
    }
}

/// Is there still something behind this name, or was its program removed?
fn is_known(kind: &str) -> bool {
    hive::exists(&hive::Place::new(hive::CLASSES, kind))
}

/// A type can keep its name and open in ours all the same, as text files do once Fast Notepad is in Notepad's place.
fn leads_to(kind: &str, app: &App) -> bool {
    let command = hive::value(&hive::Place::new(hive::CLASSES, &format!("{kind}\\shell\\open\\command")), "");
    command.and_then(|v| hive::text_in(&v.data)).is_some_and(|c| c.to_ascii_lowercase().contains(app.exe))
}

/// The everyday types that open in another app.
pub fn elsewhere(app: &App) -> Vec<&'static str> {
    let Some(asked) = registration() else { return everyday(app).to_vec() };
    let ours = |extension: &&str| {
        let now = current(&asked, &format!(".{extension}"));
        now.is_some_and(|kind| leads_to(&kind, app))
    };
    everyday(app).iter().copied().filter(|e| !ours(e)).collect()
}

/// Takes every type of the app's that nothing opens by now. Returns how many.
pub fn take(app: &App) -> usize {
    let Some(asked) = registration() else { return 0 };
    let free = |extension: &str| current(&asked, extension).is_none_or(|kind| !is_known(&kind));
    let count = take_in(&types(app), &before(app), CLASSES, free);
    announce(count);
    count
}

pub fn give(app: &App) {
    announce(give_in(&types(app), &before(app), CLASSES));
}

fn take_in(types: &str, before: &str, classes: &str, free: impl Fn(&str) -> bool) -> usize {
    let mut count = 0;
    for extension in names(types) {
        let (place, Some(kind)) = (format!("{classes}\\{extension}"), read_text(types, &extension)) else { continue };
        let now = read_text(&place, "").unwrap_or_default();
        if extension.starts_with('.') && now != kind && free(&extension) {
            write_text(before, &extension, &now);
            write_text(&place, "", &kind);
            count += 1;
        }
    }
    count
}

fn give_in(types: &str, before: &str, classes: &str) -> usize {
    let mut count = 0;
    for extension in names(before) {
        let place = format!("{classes}\\{extension}");
        // only over our own: another program may have been chosen since
        if read_text(&place, "").is_some_and(|now| Some(now) == read_text(types, &extension)) {
            match read_text(before, &extension).filter(|b| !b.is_empty()) {
                Some(was) => write_text(&place, "", &was),
                None => delete_value(&place, ""),
            }
            delete_if_empty(&place);
            count += 1;
        }
    }
    delete_key(before);
    count
}

fn announce(count: usize) {
    if count > 0 {
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }
}

/// The app's page in Windows' settings, where the user chooses it type by type.
pub fn open_page(app: &App) {
    shell::open(&format!("ms-settings:defaultapps?registeredAppUser={}", app.name.replace(' ', "%20")));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In a key of the test's own.
    #[test]
    fn there_and_back() {
        let root = "Software\\Akulav\\Fast Apps Test Defaults";
        let [types, before, classes] = ["Types", "Before", "Classes"].map(|k| format!("{root}\\{k}"));
        delete_key(root);
        for extension in [".new", ".old", ".chosen"] {
            write_text(&types, extension, "Ours");
        }
        write_text(&format!("{classes}\\.old"), "", "Gone");
        write_text(&format!("{classes}\\.chosen"), "", "Theirs");
        let now = |extension: &str| read_text(&format!("{classes}\\{extension}"), "");
        let free = |extension: &str| extension != ".chosen";
        assert_eq!(take_in(&types, &before, &classes, free), 2);
        assert_eq!(take_in(&types, &before, &classes, free), 0, "what is ours already is not written down again");
        assert_eq!([now(".new"), now(".old"), now(".chosen")], ["Ours", "Ours", "Theirs"].map(|k| Some(k.into())));
        // something else took one of them meanwhile
        write_text(&types, ".later", "Ours");
        assert_eq!(take_in(&types, &before, &classes, free), 1);
        write_text(&format!("{classes}\\.later"), "", "Another");
        assert_eq!(give_in(&types, &before, &classes), 2);
        assert_eq!(
            (now(".new"), now(".old").as_deref(), now(".later").as_deref()),
            (None, Some("Gone"), Some("Another"))
        );
        assert!(names(&before).is_empty());
        delete_key(root);
        delete_if_empty(root);
    }

    /// Only looks.
    #[test]
    fn of_this_pc() {
        for app in [&apps::PHOTOS, &apps::VIDEOS, &apps::NOTEPAD] {
            println!("{}: elsewhere {:?}", app.name, elsewhere(app));
        }
        assert!(elsewhere(&apps::TASKS).is_empty());
    }
}
