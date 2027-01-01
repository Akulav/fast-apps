//! Updates from this project's GitHub releases: once a day (a setting) or on demand. Any app may do the daily check;
//! only the launcher downloads and installs, and only when the user asks. A setup runs only if its SHA-256 matches the
//! release's checksum file.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::null;
use std::time::Duration;

use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows::core::{HSTRING, PCWSTR, w};

use crate::VERSION;
use crate::registry::{self, SUITE};

pub const AUTHOR: &str = "https://github.com/Akulav";
pub const PROJECT: &str = "https://github.com/Akulav/fast-apps";
const RELEASES: &str = "/Akulav/fast-apps/releases";
const DAY: u32 = 24 * 3600;
const LAST_CHECK: &str = "LastUpdateCheck";
const LATEST: &str = "LatestVersion";
const AUTOMATIC: &str = "AutoUpdate";

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Unknown,
    Checking,
    Current,
    Available(String),
    Downloading(String, u32),
    /// The checked setup, ready to run.
    Ready(PathBuf),
    Installing,
    Failed(String),
}
type Res<T> = Result<T, String>;

fn offline<E>(_: E) -> String {
    "Can’t reach GitHub. Check your internet connection and try again.".into()
}

/// A WinHTTP handle, closed when dropped.
struct Handle(*mut c_void);

impl Handle {
    fn new(handle: *mut c_void) -> Res<Self> {
        if handle.is_null() { Err(offline(())) } else { Ok(Handle(handle)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

struct Response {
    request: Handle,
    // closed after the request
    _connection: Handle,
    _session: Handle,
}

/// Asks github.com over HTTPS. The request says nothing but the app's name.
fn request(verb: PCWSTR, path: &str, follow: bool) -> Res<Response> {
    unsafe {
        let agent = w!("fast-apps");
        let session = Handle::new(WinHttpOpen(agent, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, None, None, 0))?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 15_000).map_err(offline)?;
        let connection = Handle::new(WinHttpConnect(session.0, w!("github.com"), 443, 0))?;
        let path = HSTRING::from(path);
        let request =
            Handle::new(WinHttpOpenRequest(connection.0, verb, &path, None, None, null(), WINHTTP_FLAG_SECURE))?;
        if !follow {
            let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
            WinHttpSetOption(Some(request.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&never)).map_err(offline)?;
        }
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).map_err(offline)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(offline)?;
        Ok(Response { request, _connection: connection, _session: session })
    }
}

impl Response {
    fn number(&self, header: u32) -> Option<u32> {
        let (mut value, mut size) = (0u32, 4u32);
        let level = header | WINHTTP_QUERY_FLAG_NUMBER;
        let target = Some((&raw mut value).cast());
        unsafe { WinHttpQueryHeaders(self.request.0, level, None, target, &mut size, std::ptr::null_mut()).ok()? };
        Some(value)
    }

    fn location(&self) -> Option<String> {
        let mut text = [0u16; 1024];
        let mut size = size_of_val(&text) as u32;
        let target = Some(text.as_mut_ptr().cast());
        let none = std::ptr::null_mut();
        unsafe { WinHttpQueryHeaders(self.request.0, WINHTTP_QUERY_LOCATION, None, target, &mut size, none).ok()? };
        Some(String::from_utf16_lossy(&text[..size as usize / 2]))
    }

    fn body(&self, limit: usize, mut progress: impl FnMut(u32)) -> Res<Vec<u8>> {
        if self.number(WINHTTP_QUERY_STATUS_CODE) != Some(200) {
            return Err("GitHub doesn’t have this file. Try again later.".into());
        }
        let total = self.number(WINHTTP_QUERY_CONTENT_LENGTH).unwrap_or(0) as usize;
        let mut data = Vec::new();
        let mut piece = vec![0u8; 1 << 16];
        loop {
            let mut read = 0;
            let size = piece.len() as u32;
            unsafe { WinHttpReadData(self.request.0, piece.as_mut_ptr().cast(), size, &mut read).map_err(offline)? };
            if read == 0 {
                break;
            }
            data.extend(&piece[..read as usize]);
            if data.len() > limit {
                return Err("The download is larger than expected.".into());
            }
            if let Some(percent) = (data.len() * 100).checked_div(total) {
                progress(percent as u32);
            }
        }
        if data.len() < total { Err(offline(())) } else { Ok(data) }
    }
}

/// "1.10.2" as numbers. Anything else is not a version of ours.
pub fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.').map(|p| p.bytes().all(|b| b.is_ascii_digit()).then(|| p.parse().ok())?);
    let numbers = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(numbers)
}

fn newer(version: &str) -> bool {
    numbers(version) > numbers(VERSION)
}

/// `…/releases/latest` sends browsers on to `…/releases/tag/vX.Y.Z`: that address is the answer.
fn version_in(location: &str) -> Option<String> {
    let version = location.rsplit_once("/releases/tag/v")?.1;
    numbers(version).map(|_| version.into())
}

/// The newest version. A renamed project answers with its new address first: that one is asked then.
fn latest() -> Res<String> {
    let mut path = format!("{RELEASES}/latest");
    for _ in 0..3 {
        let location = request(w!("HEAD"), &path, false)?.location().ok_or_else(|| offline(()))?;
        if let Some(version) = version_in(&location) {
            return Ok(version);
        }
        path = moved_to(&location).ok_or_else(|| offline(()))?.into();
    }
    Err(offline(()))
}

fn moved_to(location: &str) -> Option<&str> {
    let path = location.strip_prefix("https://github.com")?;
    (path.starts_with('/') && path.ends_with("/releases/latest")).then_some(path)
}

pub fn check() -> State {
    match latest() {
        Ok(version) => {
            registry::write_number(SUITE, LAST_CHECK, now());
            registry::write_text(SUITE, LATEST, &version);
            known(&version)
        }
        Err(e) => State::Failed(e),
    }
}

fn known(version: &str) -> State {
    if newer(version) { State::Available(version.into()) } else { State::Current }
}

fn now() -> u32 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_secs() as u32)
}

pub fn automatic() -> bool {
    registry::read_flag(SUITE, AUTOMATIC, true)
}

pub fn set_automatic(on: bool) {
    registry::write_number(SUITE, AUTOMATIC, on as u32);
}

/// The daily check. An update found earlier is reported again without asking GitHub.
pub fn daily() -> State {
    if !automatic() {
        return State::Unknown;
    }
    let last = registry::read_number(SUITE, LAST_CHECK).unwrap_or(0);
    if now().abs_diff(last) > DAY {
        clean_downloads();
        return check();
    }
    registry::read_text(SUITE, LATEST).map_or(State::Unknown, |v| known(&v))
}

/// The daily check of a program that was just opened: waits until its window is up and drawn, and has the computer to
/// itself until then. Not on a window's thread.
pub fn soon() -> State {
    std::thread::sleep(Duration::from_millis(1500));
    daily()
}

/// Only a copy put there by the setup can be replaced by it.
pub fn installed_in() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.parent()?.to_path_buf();
    folder.join("unins000.exe").exists().then_some(folder)
}

pub fn page(version: &str) -> String {
    format!("https://github.com{RELEASES}/tag/v{version}")
}

/// Downloads the setup and checks it.
pub fn download(version: &str, progress: impl FnMut(u32)) -> Res<PathBuf> {
    let (name, sums) =
        (format!("fast-apps-{version}-windows-x64-setup.exe"), format!("fast-apps-{version}-SHA256SUMS.txt"));
    let get = |file: &str| request(w!("GET"), &format!("{RELEASES}/download/v{version}/{file}"), true);
    let sums = get(&sums)?.body(1 << 16, |_| {})?;
    let expected =
        checksum_of(&String::from_utf8_lossy(&sums), &name).ok_or("The release has no checksum for its setup.")?;
    let setup = get(&name)?.body(200 << 20, progress)?;
    if sha256(&setup) != expected {
        return Err("The download is damaged, so it was not installed. Try again.".into());
    }
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, setup).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Setups that updates left behind, by their exact names. One that is still running can't be deleted, but the next time.
/// A newer one is about to be used.
fn clean_downloads() {
    clean_downloads_in(&std::env::temp_dir());
}

fn clean_downloads_in(folder: &Path) {
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        if file.file_name().to_str().is_some_and(is_used_setup) && file.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

fn is_used_setup(name: &str) -> bool {
    let version = name.strip_prefix("fast-apps-").and_then(|n| n.strip_suffix("-windows-x64-setup.exe"));
    version.and_then(numbers).is_some_and(|v| Some(v) <= numbers(VERSION))
}

/// Starts the setup over the installed copy. It closes the apps and opens the launcher again when it is done.
/// `add` is an app the user wants on top of those already there (a component of the setup).
pub fn install(setup: &Path, add: Option<&str>) -> Res<()> {
    let folder = installed_in().ok_or("This copy was not installed by the setup.")?;
    let mut target = std::ffi::OsString::from("/DIR=");
    target.push(&folder);
    let mut command = std::process::Command::new(setup);
    command.args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/LAUNCH=1"]).arg(target);
    if let Some(component) = add {
        command.arg(format!("/ADD={component}"));
    }
    command.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// A line of `sha256sum`: the hash, two spaces, the name.
fn checksum_of(sums: &str, name: &str) -> Option<String> {
    sums.lines()
        .find_map(|l| l.trim_end().split_once("  ").filter(|(_, n)| *n == name).map(|(hash, _)| hash.to_lowercase()))
}

fn sha256(data: &[u8]) -> String {
    let mut hash = [0u8; 32];
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut hash) };
    if status.is_err() {
        return String::new(); // equals no checksum
    }
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(numbers("1.10.0") > numbers("1.9.9"));
        assert!(!newer(VERSION) && newer("999.0.0"));
        for bad in ["", "1.2", "1.2.3.4", "1.2.x", "1.2.3-beta", "+1.2.3", "1..3"] {
            assert_eq!(numbers(bad), None, "{bad}");
        }
    }

    #[test]
    fn latest_release_address() {
        let page = "https://github.com/Akulav/fast-apps/releases/tag/v1.2.3";
        assert_eq!(version_in(page).as_deref(), Some("1.2.3"));
        assert_eq!(version_in("https://github.com/Akulav/fast-apps/releases"), None);
        assert_eq!(version_in("https://example.com/releases/tag/v1.2.3/../../x"), None);
        let renamed = "https://github.com/Akulav/other-name/releases/latest";
        assert_eq!(moved_to(renamed), Some("/Akulav/other-name/releases/latest"));
        assert_eq!(moved_to("https://example.com/releases/latest"), None);
        assert_eq!(moved_to("https://github.com.example.com/releases/latest"), None);
    }

    #[test]
    fn old_setups_are_cleaned_up() {
        let folder = std::env::temp_dir().join(format!("fast-apps-update-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let setup = format!("fast-apps-{VERSION}-windows-x64-setup.exe");
        let others = [
            "fast-apps-999.0.0-windows-x64-setup.exe",
            "fast-apps-new-windows-x64-setup.exe",
            "fast-apps-1.2.3-windows-x64-setup.exe.txt",
            "other.exe",
        ];
        for name in others.iter().copied().chain([&*setup]) {
            std::fs::write(folder.join(name), "x").unwrap();
        }
        clean_downloads_in(&folder);
        assert!(!folder.join(setup).exists());
        for name in others {
            std::fs::remove_file(folder.join(name)).unwrap();
        }
        std::fs::remove_dir(&folder).unwrap();
    }

    #[test]
    fn checksums() {
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let sums = "AA11  a-setup.exe\nbb22  a.zip\n";
        assert_eq!(checksum_of(sums, "a-setup.exe").as_deref(), Some("aa11"));
        assert_eq!(checksum_of(sums, "setup.exe"), None);
    }
}
