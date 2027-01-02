//! Windows' old programs that ours can stand in for: the classic Notepad and Media Player. They are parts of Windows
//! that Microsoft lets anybody remove and get again ("Optional features"), and Windows' own tool for that does both. It
//! needs an administrator: a second process, `--classic`, which knows only the names in this file.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use fast_common::shell;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::store;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Classic {
    Notepad,
    Player,
}

const ALL: [Classic; 2] = [Classic::Notepad, Classic::Player];
/// What Windows' tool returns when the rest happens at the next start.
const RESTART: i32 = 3010;
/// And our process, for that.
const LATER: i32 = 2;

fn windows() -> PathBuf {
    std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()).into()
}

impl Classic {
    /// Under this name it is kept in the list of what was removed.
    pub fn id(self) -> &'static str {
        match self {
            Classic::Notepad => "classic-notepad",
            Classic::Player => "classic-player",
        }
    }

    pub fn find(id: &str) -> Option<Classic> {
        ALL.into_iter().find(|c| c.id() == id)
    }

    pub fn name(self) -> &'static str {
        match self {
            Classic::Notepad => "Windows Notepad (classic)",
            Classic::Player => "Windows Media Player (classic)",
        }
    }

    pub fn is_there(self) -> bool {
        match self {
            Classic::Notepad => windows().join("System32\\notepad.exe").exists(),
            Classic::Player => {
                let programs = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_default();
                programs.join("Windows Media Player\\wmplayer.exe").exists()
            }
        }
    }

    /// What Windows calls it, in its different versions.
    fn parts(self) -> &'static [&'static str] {
        match self {
            Classic::Notepad => {
                &["Microsoft.Windows.Notepad.System~~~~0.0.1.0", "Microsoft.Windows.Notepad~~~~0.0.1.0"]
            }
            Classic::Player => &["Media.WindowsMediaPlayer~~~~0.0.12.0"],
        }
    }

    /// Where it is one of the older kind of parts.
    fn feature(self) -> Option<&'static str> {
        (self == Classic::Player).then_some("WindowsMediaPlayer")
    }

    /// Returns when it is done, which can take a few minutes. Windows asks for permission.
    pub fn remove(self) -> Result<(), String> {
        let code = ask("remove", self)?;
        store::write_down(self.id(), self.name());
        match code {
            _ if !self.is_there() => Ok(()),
            LATER => Err("it goes when Windows starts the next time.".into()),
            _ => {
                store::forget(self.id());
                Err("Windows did not remove it.".into())
            }
        }
    }

    /// Windows gets it from its own servers.
    pub fn bring_back(self) -> Result<(), String> {
        let code = ask("add", self)?;
        if self.is_there() || code == LATER {
            store::forget(self.id());
        }
        match code {
            _ if self.is_there() => Ok(()),
            LATER => Err("It is there when Windows starts the next time.".into()),
            _ => Err("Windows did not get it. Look in Windows’ settings under “Optional features”.".into()),
        }
    }
}

fn ask(what: &str, classic: Classic) -> Result<i32, String> {
    let order = format!("--classic {what} {}", classic.id());
    if shell::elevated() {
        return Ok(obey(what, classic.id()));
    }
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let code = shell::run_elevated(&program, &order).ok_or("Windows got no permission.")?;
    Ok(code as i32)
}

fn tool(arguments: &[&str]) -> i32 {
    let program = windows().join("System32\\Dism.exe");
    let done = Command::new(program).args(arguments).creation_flags(CREATE_NO_WINDOW.0).status();
    done.ok().and_then(|s| s.code()).unwrap_or(1)
}

/// The process with an administrator's rights. Nothing it is told goes further than to the lists above.
pub fn obey(what: &str, id: &str) -> i32 {
    let (Some(classic), true) = (Classic::find(id), ["remove", "add"].contains(&what)) else { return 1 };
    let (add, mut result) = (what == "add", 1);
    let done = || classic.is_there() == add;
    for part in classic.parts() {
        let how = if add { "/Add-Capability" } else { "/Remove-Capability" };
        let code = tool(&["/Online", how, &format!("/CapabilityName:{part}"), "/NoRestart", "/Quiet"]);
        if done() {
            return 0;
        }
        if code == RESTART {
            result = LATER;
        }
    }
    if let Some(feature) = classic.feature().filter(|_| result != LATER) {
        let how = if add { "/Enable-Feature" } else { "/Disable-Feature" };
        let code = tool(&["/Online", how, &format!("/FeatureName:{feature}"), "/NoRestart", "/Quiet"]);
        if code == RESTART && !done() {
            return LATER;
        }
    }
    if done() { 0 } else { result }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing is removed here: only orders that lead nowhere are given.
    #[test]
    fn what_is_refused() {
        assert_eq!([obey("remove", "calc"), obey("format", "classic-notepad"), obey("", "")], [1; 3]);
        for classic in ALL {
            assert_eq!(Classic::find(classic.id()), Some(classic));
            assert!(crate::whole::Program::find(classic.id()).is_none());
        }
    }
}
