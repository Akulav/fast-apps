//! Fast Notepad in the place of Windows' own: what opens or is edited with that, and the word `notepad` in the Start menu
//! and in Win+R. For this user only, in the same keys Windows itself looks at, and taken back completely. Nothing for the
//! whole PC: a program with an administrator's rights must never start one from a folder that everybody can write to.

use std::path::Path;

use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};

use crate::apps;
use crate::registry::{delete_if_empty, delete_key, read_text, text_of, write_text};

/// What Windows gives to Notepad, and for what.
const KINDS: [(&str, &str); 10] = [
    ("txtfile", "open"),
    ("inffile", "open"),
    ("inifile", "open"),
    ("batfile", "edit"),
    ("cmdfile", "edit"),
    ("regfile", "edit"),
    ("VBSFile", "edit"),
    ("JSFile", "edit"),
    ("WSFFile", "edit"),
    ("Microsoft.PowerShellScript.1", "open"),
];
const CLASSES: &str = "Software\\Classes";
const WORD: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\notepad.exe";

fn is_ours(command: &str) -> bool {
    command.to_ascii_lowercase().contains(apps::NOTEPAD.exe)
}

/// Is Fast Notepad in Notepad's place?
pub fn replaced() -> bool {
    read_text(WORD, "").is_some_and(|c| is_ours(&c))
}

pub fn replace(program: &Path) {
    let theirs = |kind: &str| text_of(HKEY_LOCAL_MACHINE, &format!("{CLASSES}\\{kind}"), "");
    take(program, CLASSES, WORD, theirs);
    announce();
}

pub fn give_back() {
    give(CLASSES, WORD);
    announce();
}

/// `theirs`: the command that Windows has for it.
fn take(program: &Path, classes: &str, word: &str, theirs: impl Fn(&str) -> Option<String>) {
    for (kind, verb) in KINDS {
        let place = format!("{kind}\\shell\\{verb}\\command");
        let notepad = theirs(&place).is_some_and(|c| c.to_ascii_lowercase().contains("notepad.exe"));
        // what the user chose stays
        let own = read_text(&format!("{classes}\\{place}"), "").is_some_and(|c| !is_ours(&c));
        if notepad && !own {
            write_text(&format!("{classes}\\{place}"), "", &format!("\"{}\" \"%1\"", program.display()));
        }
    }
    write_text(word, "", &program.display().to_string());
}

fn give(classes: &str, word: &str) {
    for (kind, verb) in KINDS {
        let keys = [
            format!("{classes}\\{kind}\\shell\\{verb}\\command"),
            format!("{classes}\\{kind}\\shell\\{verb}"),
            format!("{classes}\\{kind}\\shell"),
            format!("{classes}\\{kind}"),
        ];
        if read_text(&keys[0], "").is_some_and(|c| is_ours(&c)) {
            delete_key(&keys[0]);
            keys.iter().for_each(|key| delete_if_empty(key));
        }
    }
    if read_text(word, "").is_some_and(|c| is_ours(&c)) {
        delete_key(word);
        delete_if_empty(word);
    }
}

fn announce() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::names_of;
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;

    /// In a key of the test's own.
    #[test]
    fn there_and_back() {
        let root = "Software\\Akulav\\Fast Apps Test Notepad";
        let (classes, word) = (&*format!("{root}\\Classes"), &*format!("{root}\\Word"));
        delete_key(root);
        let command = |kind: &str| read_text(&format!("{classes}\\{kind}\\command"), "");
        write_text(&format!("{classes}\\inifile\\shell\\open\\command"), "", "other.exe \"%1\"");
        write_text(&format!("{classes}\\txtfile\\shell"), "Icon", "kept");
        let theirs =
            |kind: &str| (!kind.starts_with("regfile")).then(|| "%SystemRoot%\\system32\\NOTEPAD.EXE %1".into());
        take(Path::new("C:\\My Apps\\fast-notepad.exe"), classes, word, theirs);
        assert_eq!(command("txtfile\\shell\\open").as_deref(), Some("\"C:\\My Apps\\fast-notepad.exe\" \"%1\""));
        assert_eq!(command("inifile\\shell\\open").as_deref(), Some("other.exe \"%1\""));
        assert_eq!(command("regfile\\shell\\edit"), None);
        assert!(read_text(word, "").is_some_and(|w| is_ours(&w)));
        give(classes, word);
        let mut left = names_of(HKEY_CURRENT_USER, classes, true);
        left.sort();
        assert_eq!(left, ["inifile", "txtfile"]);
        assert_eq!(command("inifile\\shell\\open").as_deref(), Some("other.exe \"%1\""));
        assert_eq!(read_text(&format!("{classes}\\txtfile\\shell"), "Icon").as_deref(), Some("kept"));
        assert_eq!(read_text(word, ""), None);
        delete_key(root);
        delete_if_empty(root);
    }
}
