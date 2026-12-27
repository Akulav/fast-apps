//! Fast Files in Explorer's place: folders that other programs open, the recycle bin and Win+E. For this user only, through the same
//! keys of the registry Windows itself looks at, and taken back completely. No file of Windows is touched.

use std::path::Path;

use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};

use crate::apps;
use crate::registry::{SUITE, delete_if_empty, delete_key, delete_value, read_text, write_text};

const VERB: &str = "fastfiles";
/// Real folders and drives. Others, like the Control Panel, only Explorer can show.
const KINDS: [&str; 2] = ["Directory", "Drive"];
/// What Win+E and Explorer's button in the taskbar open.
const NEW_WINDOW: &str =
    "Software\\Classes\\CLSID\\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}\\shell\\opennewwindow\\command";
/// The recycle bin on the desktop, and what Fast Files is told to open for it.
const BIN: &str = "CLSID\\{645FF040-5081-101B-9F08-00AA002F954E}";
pub const BIN_ADDRESS: &str = "shell:RecycleBinFolder";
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
    // not Fast Files itself from where it was installed earlier: giving that back would lead nowhere
    if let Some(before) = read_text(key, name).filter(|b| b != value && !is_ours(b)) {
        write_text(SUITE, memory, &before);
    }
    write_text(key, name, value);
}

/// Puts back what was there. Only over our own: the user may have chosen another program since.
fn give(key: &str, name: &str, ours: bool, memory: &str) {
    if ours {
        match read_text(SUITE, memory) {
            // (2.4 and before could remember such an address)
            Some(before) if !is_ours(&before) => write_text(key, name, &before),
            _ => delete_value(key, name),
        }
    }
    delete_value(SUITE, memory);
}

/// Opens a kind of thing with Fast Files.
fn take_kind(kind: &str, program: &Path, what: &str, memory: &str) {
    let key = shell(kind);
    write_text(&format!("{key}\\{VERB}"), "", "Open in Fast Files");
    write_text(&format!("{key}\\{VERB}\\command"), "", &format!("\"{}\" \"{what}\"", program.display()));
    take(&key, "", VERB, memory);
}

fn give_kind(kind: &str, memory: &str) {
    let key = shell(kind);
    let ours = read_text(&key, "").as_deref() == Some(VERB);
    give(&key, "", ours, memory);
    delete_key(&format!("{key}\\{VERB}"));
}

/// The program in a command like `"C:\\…\\fast-files.exe" "%1"`.
fn program_in(command: &str) -> Option<&Path> {
    command.strip_prefix('"')?.split('"').next().map(Path::new)
}

/// Up to 2.1 the recycle bin still opened in Explorer: adds it for those who had replaced Explorer before. It opens with
/// the same program as folders do, also after that moved.
pub fn catch_up() {
    let command = |kind| read_text(&format!("{}\\{VERB}\\command", shell(kind)), "");
    let (Some(folders), true) = (command(KINDS[0]), replaced()) else { return };
    let Some(program) = program_in(&folders) else { return };
    let bin = command(BIN);
    if bin.as_deref().and_then(program_in) != Some(program) {
        take_kind(BIN, program, BIN_ADDRESS, &format!("{BEFORE}Bin"));
        announce();
    }
}

pub fn replace(program: &Path) {
    for kind in KINDS {
        take_kind(kind, program, "%1", &format!("{BEFORE}{kind}"));
    }
    take_kind(BIN, program, BIN_ADDRESS, &format!("{BEFORE}Bin"));
    let program = program.display();
    take(NEW_WINDOW, "", &format!("\"{program}\""), &format!("{BEFORE}Window"));
    // an empty one hides Explorer's own, which would be asked first
    write_text(NEW_WINDOW, "DelegateExecute", "");
    announce();
}

pub fn give_back() {
    for kind in KINDS {
        give_kind(kind, &format!("{BEFORE}{kind}"));
    }
    give_kind(BIN, &format!("{BEFORE}Bin"));
    delete_if_empty(&shell(BIN));
    delete_if_empty(&format!("Software\\Classes\\{BIN}"));
    let ours = read_text(NEW_WINDOW, "").is_some_and(|c| is_ours(&c));
    give(NEW_WINDOW, "", ours, &format!("{BEFORE}Window"));
    if ours && read_text(NEW_WINDOW, "").is_none() {
        // the user's copy of this key was all ours
        let up = |key: &str, levels: usize| key.rsplitn(levels + 1, '\\').last().unwrap_or(key).to_string();
        delete_key(&up(NEW_WINDOW, 1));
        delete_if_empty(&up(NEW_WINDOW, 2));
        delete_if_empty(&up(NEW_WINDOW, 3));
    }
    announce();
}

fn announce() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs() {
        let program = Path::new("C:\\My Apps\\fast-files.exe");
        assert_eq!(program_in("\"C:\\My Apps\\fast-files.exe\" \"%1\""), Some(program));
        assert_eq!(program_in("explorer.exe"), None);
    }
}
