//! Fast Files in Explorer's place: folders that other programs open, and Win+E. For this user only, through the same
//! keys of the registry Windows itself looks at, and taken back completely. No file of Windows is touched.

use std::path::Path;

use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};

use crate::apps;
use crate::registry::{SUITE, delete_key, delete_value, read_text, write_text};

const VERB: &str = "fastfiles";
/// Real folders and drives. Others, like the Control Panel, only Explorer can show.
const KINDS: [&str; 2] = ["Directory", "Drive"];
/// What Win+E and Explorer's button in the taskbar open.
const NEW_WINDOW: &str =
    "Software\\Classes\\CLSID\\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\\shell\\opennewwindow\\command";
/// Where what was set before is kept meanwhile.
const BEFORE: &str = "BeforeFastFiles";

fn shell(kind: &str) -> String {
    format!("Software\\Classes\\{kind}\\shell")
}

fn is_ours(command: &str) -> bool {
    command.to_ascii_lowercase().contains(apps::FILES.exe)
}

/// Is Fast Files in Explorer's place?
pub fn replaced() -> bool {
    KINDS.iter().all(|k| read_text(&shell(k), "").as_deref() == Some(VERB))
        && read_text(NEW_WINDOW, "").is_some_and(|c| is_ours(&c))
}

/// Sets a value and remembers what was there.
fn take(key: &str, name: &str, value: &str, memory: &str) {
    if let Some(before) = read_text(key, name).filter(|b| b != value) {
        write_text(SUITE, memory, &before);
    }
    write_text(key, name, value);
}

/// Puts back what was there. Only over our own: the user may have chosen another program since.
fn give(key: &str, name: &str, ours: bool, memory: &str) {
    if ours {
        match read_text(SUITE, memory) {
            Some(before) => write_text(key, name, &before),
            None => delete_value(key, name),
        }
    }
    delete_value(SUITE, memory);
}

pub fn replace(program: &Path) {
    let program = program.display();
    for kind in KINDS {
        let key = shell(kind);
        write_text(&format!("{key}\\{VERB}"), "", "Open in Fast Files");
        write_text(&format!("{key}\\{VERB}\\command"), "", &format!("\"{program}\" \"%1\""));
        take(&key, "", VERB, &format!("{BEFORE}{kind}"));
    }
    take(NEW_WINDOW, "", &format!("\"{program}\""), &format!("{BEFORE}Window"));
    // an empty one hides Explorer's own, which would be asked first
    write_text(NEW_WINDOW, "DelegateExecute", "");
    announce();
}

pub fn give_back() {
    for kind in KINDS {
        let key = shell(kind);
        let ours = read_text(&key, "").as_deref() == Some(VERB);
        give(&key, "", ours, &format!("{BEFORE}{kind}"));
        delete_key(&format!("{key}\\{VERB}"));
    }
    let ours = read_text(NEW_WINDOW, "").is_some_and(|c| is_ours(&c));
    give(NEW_WINDOW, "", ours, &format!("{BEFORE}Window"));
    if ours && read_text(NEW_WINDOW, "").is_none() {
        // the user's copy of this key was all ours
        let up = |key: &str, levels: usize| key.rsplitn(levels + 1, '\\').last().unwrap_or(key).to_string();
        delete_key(&up(NEW_WINDOW, 1));
    }
    announce();
}

fn announce() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}
