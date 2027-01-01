//! The icons of other programs that the user dragged out from behind the arrow. They stay on the bar, next to it. Only
//! which ones they are is written down: how they look and whom they belong to is what Windows remembers of them.

use std::collections::HashSet;
use std::path::PathBuf;

use fast_common::registry;
use fast_common::shell::{self, Pixels};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Com::IIDFromString;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::core::HSTRING;

use crate::{KEY, tray};

const VALUE: &str = "Beside";
/// More than anyone keeps there.
const MOST: usize = 24;

#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    /// What Windows calls it.
    pub id: String,
    pub name: String,
    pub program: PathBuf,
    pub picture: Option<Pixels>,
}

fn parse(text: &str) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for id in text.lines().filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_digit())) {
        if !ids.iter().any(|i| i == id) && ids.len() < MOST {
            ids.push(id.into());
        }
    }
    ids
}

pub fn ids() -> Vec<String> {
    parse(&registry::read_text(KEY, VALUE).unwrap_or_default())
}

pub fn save(ids: &[String]) {
    registry::write_text(KEY, VALUE, &ids.join("\n"));
}

/// Windows writes its own folders as a number: `{6D809377-…}\App\app.exe`.
fn whole(path: &str) -> PathBuf {
    let whole = path.strip_prefix('{').and_then(|p| p.split_once("}\\")).and_then(|(id, rest)| {
        let id = unsafe { IIDFromString(&HSTRING::from(format!("{{{id}}}"))) }.ok()?;
        Some(shell::known_folder(&id)?.join(rest))
    });
    whole.unwrap_or_else(|| path.into())
}

/// Those that Windows still knows.
pub fn load() -> Vec<Kept> {
    let one = |id: String| {
        let key = format!("{}\\{id}", tray::KNOWN);
        let program = whole(&registry::read_text(&key, "ExecutablePath")?);
        let words = registry::read_text(&key, "InitialTooltip").unwrap_or_default();
        let stem = program.file_stem().unwrap_or_default().to_string_lossy();
        let name = if words.trim().is_empty() { stem.to_string() } else { tray::first_line(&words) };
        let picture = registry::read_bytes(&key, "IconSnapshot").and_then(|p| shell::png_icon(&p));
        Some(Kept { id, name, program, picture })
    };
    ids().into_iter().filter_map(one).collect()
}

/// The files of all programs that run, in small letters.
pub fn running() -> HashSet<String> {
    let mut all = HashSet::new();
    unsafe {
        let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return all };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(list, &mut entry).is_ok();
        while more {
            let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            all.insert(String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase());
            more = Process32NextW(list, &mut entry).is_ok();
        }
        let _ = CloseHandle(list);
    }
    all
}

impl Kept {
    pub fn runs(&self, running: &HashSet<String>) -> bool {
        self.program.file_name().is_some_and(|f| running.contains(&f.to_string_lossy().to_lowercase()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_written_down() {
        assert_eq!(parse("12\n34\n12\n\nx\\..\\y\n-5\n7"), ["12", "34", "7"]);
        assert_eq!(parse(&(0..99).map(|i| format!("{i}\n")).collect::<String>()).len(), MOST);
        assert!(parse("").is_empty());
    }

    #[test]
    fn folders_of_windows() {
        // the folder with the 64-bit programs
        let path = whole("{6D809377-6AF0-444B-8957-A3773F02200E}\\App\\app.exe");
        assert!(path.is_absolute() && path.ends_with("App\\app.exe"), "{path:?}");
        assert_eq!(whole("C:\\a\\b.exe"), PathBuf::from("C:\\a\\b.exe"));
        for odd in ["{x}\\b.exe", "{", "", "{}\\", "{6D809377}"] {
            assert_eq!(whole(odd), PathBuf::from(odd));
        }
    }

    #[test]
    fn this_one_runs() {
        let program = std::env::current_exe().unwrap();
        let kept = |program| Kept { id: "1".into(), name: "".into(), program, picture: None };
        let running = running();
        assert!(kept(program).runs(&running) && !kept("C:\\no such program.exe".into()).runs(&running));
    }
}
