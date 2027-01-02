//! winget, Windows' own tool that installs and updates programs. Nothing is downloaded here: it runs in a window of its
//! own, where the user sees all of it and answers what it asks.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use windows::Win32::System::Threading::CREATE_NEW_CONSOLE;

use crate::store;

/// The app of Windows it comes with.
const INSTALLER: &str = "Microsoft.DesktopAppInstaller_8wekyb3d8bbwe";

/// The way Microsoft describes for a Windows without it: <https://learn.microsoft.com/windows/package-manager/winget>.
const GET: &str = "$ProgressPreference='SilentlyContinue'; \
    Write-Host 'Getting winget from Microsoft. This takes a minute or two.'; \
    Install-PackageProvider -Name NuGet -Scope CurrentUser -Force | Out-Null; \
    Install-Module -Name Microsoft.WinGet.Client -Scope CurrentUser -Force -Repository PSGallery | Out-Null; \
    Repair-WinGetPackageManager; winget --version";

const UPDATE: &str = "winget upgrade --all";

pub fn is_there() -> bool {
    let place = std::env::var_os("LOCALAPPDATA").map(|l| PathBuf::from(l).join("Microsoft\\WindowsApps\\winget.exe"));
    // it is no file, but a sign for Windows that can't be followed
    place.is_some_and(|p| p.symlink_metadata().is_ok())
}

fn system() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("System32")
}

/// From Windows' own folder, so that no program lying somewhere else can take its name.
fn in_a_window(program: &str, arguments: &str) -> bool {
    let mut command = Command::new(system().join(program));
    command.raw_arg(arguments).current_dir(system()).creation_flags(CREATE_NEW_CONSOLE.0).spawn().is_ok()
}

/// Gets it. `then`: and updates everything as soon as it is there.
pub fn get(then: bool) -> &'static str {
    // it often is on the PC, only not for this user
    if store::register(INSTALLER) && is_there() {
        if then {
            update();
        }
        return "winget was on this PC already, and is ready now.";
    }
    let more = if then { format!("; {UPDATE}") } else { String::new() };
    let order = format!("-NoProfile -ExecutionPolicy RemoteSigned -NoExit -Command \"{GET}{more}\"");
    match in_a_window("WindowsPowerShell\\v1.0\\powershell.exe", &order) {
        true => "winget is being installed in the window that opened.",
        false => "Windows could not start PowerShell to get winget.",
    }
}

pub fn update() -> &'static str {
    match in_a_window("cmd.exe", &format!("/k {UPDATE}")) {
        true => "Your programs are being updated in the window that opened.",
        false => "The window for the updates did not open.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What goes to PowerShell stands between double quotes.
    #[test]
    fn can_be_told() {
        assert!(!GET.contains('"') && !GET.contains('\n') && !UPDATE.contains('"'));
        println!("winget is here: {}", is_there());
    }
}
