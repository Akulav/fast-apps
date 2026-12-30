//! Opens a document, at the page if the program for it knows how.

use std::path::{Path, PathBuf};
use std::process::Command;

use fast_common::shell;
use windows::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_EXECUTABLE, AssocQueryStringW};
use windows::core::{HSTRING, PWSTR, w};

/// The program that opens files with this ending.
fn program_for(extension: &str) -> Option<PathBuf> {
    let (mut path, mut length) = (vec![0u16; 1024], 1024);
    let into = Some(PWSTR(path.as_mut_ptr()));
    unsafe {
        AssocQueryStringW(ASSOCF_NONE, ASSOCSTR_EXECUTABLE, &HSTRING::from(extension), w!("open"), into, &mut length)
    }
    .ok()
    .ok()?;
    let path = String::from_utf16_lossy(path.get(..(length as usize).checked_sub(1)?)?);
    (!path.is_empty()).then(|| path.into())
}

/// A file as an address, for browsers.
fn address(path: &Path) -> String {
    let mut out = String::from("file:///");
    for byte in path.to_string_lossy().replace('\\', "/").bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// What to give a program so that it begins with this page.
fn arguments(program: &str, path: &Path, page: u32) -> Option<Vec<String>> {
    let file = path.to_string_lossy().into_owned();
    const BROWSERS: [&str; 9] =
        ["chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "helium", "chromium", "librewolf"];
    if BROWSERS.contains(&program) {
        Some(vec![format!("{}#page={page}", address(path))])
    } else if program.starts_with("sumatrapdf") {
        Some(vec!["-page".into(), page.to_string(), file])
    } else if program.starts_with("acro") {
        Some(vec!["/A".into(), format!("page={page}"), file])
    } else {
        None
    }
}

/// Takes a moment, so not on the window's thread.
pub fn open(path: &Path, page: u32) {
    let pdf = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    if pdf
        && page > 1
        && let Some(program) = program_for(".pdf")
        && let Some(name) = program.file_stem().map(|n| n.to_string_lossy().to_lowercase())
        && let Some(arguments) = arguments(&name, path, page)
        && Command::new(&program).args(arguments).spawn().is_ok()
    {
        return;
    }
    shell::open(&path.to_string_lossy());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_a_page() {
        let path = Path::new("C:\\My files\\ż#1.pdf");
        let given = |program: &str| arguments(program, path, 7).map(|a| a.join("|"));
        assert_eq!(given("chrome").as_deref(), Some("file:///C:/My%20files/%C5%BC%231.pdf#page=7"));
        assert_eq!(given("sumatrapdf-3.5").as_deref(), Some("-page|7|C:\\My files\\ż#1.pdf"));
        assert_eq!(given("acrord32").as_deref(), Some("/A|page=7|C:\\My files\\ż#1.pdf"));
        assert_eq!(given("other"), None);
    }
}
