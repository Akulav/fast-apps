//! Folders of other PCs and of a NAS: finding them, signing in, and giving one a drive letter. All of it is done by
//! Windows; nothing here talks to the network by itself.

use std::path::{Path, PathBuf};

use fast_common::registry;
use fast_common::shell::{self, Drive};
use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::WNet::*;
use windows::Win32::Security::Credentials::*;
use windows::Win32::Storage::FileSystem::GetLogicalDrives;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Registry::HKEY_CURRENT_USER;
use windows::Win32::UI::Shell::*;
use windows::core::{Error, HSTRING, PCWSTR, PWSTR, Result};

use crate::settings::KEY;

/// The servers whose password was kept by us, so that it goes with the last drive.
const KEPT: &str = "Servers";

/// What was typed, as a server and perhaps one of its folders. Takes `\\nas\films`, `//nas/films`, `smb://nas/films` and
/// plain `nas`.
pub fn parse(typed: &str) -> Option<(String, Option<String>)> {
    let typed = typed.trim().replace('/', "\\");
    let start = typed.get(..4).filter(|s| s.eq_ignore_ascii_case("smb:")).map_or(0, |_| 4);
    let mut parts = typed[start..].split('\\').filter(|p| !p.is_empty());
    // a name in front of the address, as other systems write it
    let server = parts.next()?.rsplit('@').next()?.to_string();
    let good = !server.is_empty() && !server.contains([' ', ':', '*', '?', '"', '<', '>', '|']);
    good.then(|| (server, parts.next().map(String::from)))
}

/// PCs and NAS that Windows sees in the network. It takes a few seconds.
pub fn look_around() -> Vec<String> {
    let find = || -> Result<Vec<String>> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_NetworkFolder, KF_FLAG_DEFAULT, None)?;
            let all: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
            let mut found = Vec::new();
            loop {
                let mut one = [None];
                if all.Next(&mut one, None).is_err() {
                    break;
                }
                let [Some(item)] = one else { break };
                // routers and televisions are there too: only what has an address like \\this
                let Ok(name) = item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING) else { continue };
                let text = name.to_string().unwrap_or_default();
                CoTaskMemFree(Some(name.0.cast()));
                found.extend(text.strip_prefix(r"\\").filter(|n| !n.contains('\\')).map(String::from));
            }
            Ok(found)
        }
    };
    let mut found = find().unwrap_or_default();
    let own = std::env::var("COMPUTERNAME").unwrap_or_default();
    found.retain(|f| !f.eq_ignore_ascii_case(&own));
    found.sort();
    found.dedup();
    found
}

#[derive(Clone, Debug, PartialEq)]
pub enum Refused {
    /// A name and a password are wanted, or those there are don't fit.
    WhoAreYou,
    /// They would let a guest in, but Windows doesn't go: anybody could pretend to be that server.
    NoGuests(String),
    Other(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Refused::WhoAreYou => f.write_str("This name and password don’t fit."),
            Refused::NoGuests(server) => {
                write!(f, "Windows doesn’t connect to {server} without a password. Make a user with a password there.")
            }
            Refused::Other(why) => f.write_str(why),
        }
    }
}

fn refused(code: WIN32_ERROR, server: &str) -> Refused {
    let why = match code {
        ERROR_ACCESS_DENIED
        | ERROR_LOGON_FAILURE
        | ERROR_INVALID_PASSWORD
        | ERROR_ACCOUNT_RESTRICTION
        | ERROR_ACCOUNT_DISABLED
        | ERROR_LOGON_TYPE_NOT_GRANTED
        | ERROR_INVALID_LOGON_HOURS
        | ERROR_NO_SUCH_LOGON_SESSION => return Refused::WhoAreYou,
        ERROR_BAD_NETPATH
        | ERROR_NETWORK_UNREACHABLE
        | ERROR_HOST_UNREACHABLE
        | ERROR_NO_NET_OR_BAD_PATH
        | ERROR_SEM_TIMEOUT
        | ERROR_REM_NOT_LIST
        | ERROR_NETNAME_DELETED
        | ERROR_CONNECTION_REFUSED
        | ERROR_UNEXP_NET_ERR => {
            format!("{server} doesn’t answer. Is it on, in the same network, and is the name right?")
        }
        ERROR_BAD_NET_NAME => format!("{server} has no folder with this name."),
        ERROR_SESSION_CREDENTIAL_CONFLICT => {
            format!("This PC is connected to {server} under another name already. Disconnect that first.")
        }
        ERROR_ACCOUNT_LOCKED_OUT => format!("{server} has locked this name after too many tries. Wait a while."),
        ERROR_PASSWORD_EXPIRED | ERROR_PASSWORD_MUST_CHANGE => {
            "This password has run out and must be changed there.".into()
        }
        ERROR_ALREADY_ASSIGNED | ERROR_DEVICE_ALREADY_REMEMBERED => "This letter is taken. Choose another.".into(),
        WIN32_ERROR(1272) => return Refused::NoGuests(server.into()),
        code => Error::from_hresult(code.to_hresult()).message(),
    };
    Refused::Other(why)
}

fn add(
    remote: &str,
    letter: Option<char>,
    who: Option<(&str, &str)>,
    again: bool,
) -> std::result::Result<(), WIN32_ERROR> {
    let (mut remote, mut local) = (wide(remote), wide(&letter.map(|l| format!("{l}:")).unwrap_or_default()));
    let resource = NETRESOURCEW {
        dwType: RESOURCETYPE_DISK,
        lpRemoteName: PWSTR(remote.as_mut_ptr()),
        lpLocalName: if letter.is_some() { PWSTR(local.as_mut_ptr()) } else { PWSTR::null() },
        ..Default::default()
    };
    let flags = if again { CONNECT_UPDATE_PROFILE } else { CONNECT_TEMPORARY };
    let code = unsafe {
        match who {
            Some((name, password)) => {
                WNetAddConnection2W(&resource, &HSTRING::from(password), &HSTRING::from(name), flags)
            }
            None => WNetAddConnection2W(&resource, PCWSTR::null(), PCWSTR::null(), flags),
        }
    };
    if code == NO_ERROR { Ok(()) } else { Err(code) }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Signs in and returns the folders that are shared there. Without a name: as whoever Windows knows, or as a guest.
pub fn sign_in(server: &str, who: Option<(&str, &str)>) -> std::result::Result<Vec<String>, Refused> {
    let list = || crate::extra::shares(Path::new(&format!(r"\\{server}")), server);
    let door = format!(r"\\{server}\IPC$");
    if who.is_some() {
        // what an earlier try left open under another name would stand in the way
        let _ = unsafe { WNetCancelConnection2W(&HSTRING::from(&*door), NET_CONNECT_FLAGS(0), false) };
    }
    if let Err(code) = add(&door, None, who, false) {
        return Err(refused(code, server));
    }
    match list() {
        Ok(shares) => Ok(shares.into_iter().map(|s| s.name).collect()),
        // signed in, but not allowed to see the list: the folder's name must be typed
        Err(_) if who.is_some() => Ok(Vec::new()),
        Err(_) => Err(Refused::WhoAreYou),
    }
}

/// Windows then signs in by itself, after a restart too.
fn keep_password(server: &str, name: &str, password: &str) -> Result<()> {
    let (mut target, mut user) = (wide(server), wide(name));
    let mut secret: Vec<u8> = password.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let credential = CREDENTIALW {
        Type: CRED_TYPE_DOMAIN_PASSWORD,
        TargetName: PWSTR(target.as_mut_ptr()),
        UserName: PWSTR(user.as_mut_ptr()),
        CredentialBlob: secret.as_mut_ptr(),
        CredentialBlobSize: secret.len() as u32,
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    unsafe { CredWriteW(&credential, 0) }
}

fn kept() -> Vec<String> {
    registry::read_text(KEY, KEPT).unwrap_or_default().lines().map(String::from).collect()
}

/// Letters that are free, from the end: the first ones are for disks.
pub fn free_letters() -> Vec<char> {
    let used = unsafe { GetLogicalDrives() };
    let remembered: Vec<char> = connections().iter().map(|c| c.0).collect();
    let free = |l: &char| used >> (*l as u8 - b'A') & 1 == 0 && !remembered.contains(l);
    ('D'..='Z').rev().filter(free).collect()
}

/// Gives a shared folder a letter.
pub fn connect(
    server: &str,
    share: &str,
    letter: char,
    who: Option<(&str, &str)>,
    again: bool,
) -> std::result::Result<(), Refused> {
    add(&format!(r"\\{server}\{share}"), Some(letter), who, again).map_err(|c| refused(c, server))?;
    if let Some((name, password)) = who.filter(|_| again)
        && keep_password(server, name, password).is_ok()
    {
        let mut all = kept();
        if !all.iter().any(|s| s.eq_ignore_ascii_case(server)) {
            all.push(server.into());
            registry::write_text(KEY, KEPT, &all.join("\n"));
        }
    }
    Ok(())
}

/// The letters that belong to folders in the network, and where they lead. Those that aren't connected just now too.
pub fn connections() -> Vec<(char, String)> {
    let mut all: Vec<(char, String)> = registry::names_of(HKEY_CURRENT_USER, "Network", true)
        .into_iter()
        .filter_map(|name| {
            let letter = name.chars().next().filter(|c| c.is_ascii_alphabetic() && name.len() == 1)?;
            Some((letter.to_ascii_uppercase(), registry::read_text(&format!("Network\\{name}"), "RemotePath")?))
        })
        .collect();
    for letter in 'A'..='Z' {
        if !all.iter().any(|a| a.0 == letter) {
            let (mut path, mut length) = ([0u16; 1024], 1024);
            let into = Some(PWSTR(path.as_mut_ptr()));
            if unsafe { WNetGetConnectionW(&HSTRING::from(format!("{letter}:")), into, &mut length) } == NO_ERROR {
                all.push((letter, String::from_utf16_lossy(&path).trim_end_matches('\0').into()));
            }
        }
    }
    all.sort();
    all
}

/// The drives there are, and those in the network that don't answer just now, without a size. Can take seconds.
pub fn drives() -> Vec<Drive> {
    let mut all = shell::drives();
    for (letter, remote) in connections() {
        let path = PathBuf::from(format!("{letter}:\\"));
        // "films on nas" says more than what the disk is called there
        let mut parts = remote.split('\\').filter(|p| !p.is_empty());
        let label = match (parts.next(), parts.next_back()) {
            (Some(server), Some(folder)) => format!("{folder} on {server}"),
            _ => remote,
        };
        match all.iter_mut().find(|d| d.path == path) {
            Some(drive) => drive.label = label,
            None => all.push(Drive { path, label, total: 0, free: 0, removable: false, network: true }),
        }
    }
    all.sort_by(|a, b| a.path.cmp(&b.path));
    all
}

/// Takes a letter away. The files stay where they are.
pub fn disconnect(letter: char) -> std::result::Result<(), String> {
    let remote = connections().into_iter().find(|c| c.0 == letter).map(|c| c.1);
    let code = unsafe { WNetCancelConnection2W(&HSTRING::from(format!("{letter}:")), CONNECT_UPDATE_PROFILE, false) };
    match code {
        NO_ERROR | ERROR_NOT_CONNECTED => {}
        ERROR_OPEN_FILES | ERROR_DEVICE_IN_USE => {
            return Err(format!("A program still has a file open on {letter}:. Close it first."));
        }
        code => return Err(Error::from_hresult(code.to_hresult()).message()),
    }
    // with the last drive of a server its password goes as well, if we were the ones to keep it
    if let Some((server, _)) = remote.as_deref().and_then(parse) {
        let same = |s: &str| s.eq_ignore_ascii_case(&server);
        let more = connections().iter().filter_map(|c| parse(&c.1)).any(|c| same(&c.0));
        let mut all = kept();
        if !more && all.iter().any(|s| same(s)) {
            let _ = unsafe { CredDeleteW(&HSTRING::from(&*server), CRED_TYPE_DOMAIN_PASSWORD, None) };
            all.retain(|s| !same(s));
            registry::write_text(KEY, KEPT, &all.join("\n"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        let is = |typed: &str, server: &str, share: Option<&str>| {
            assert_eq!(parse(typed), Some((server.into(), share.map(String::from))), "{typed}")
        };
        is("nas", "nas", None);
        is(r" \\nas\Films\old ", "nas", Some("Films"));
        is("smb://192.168.1.20/My files", "192.168.1.20", Some("My files"));
        is("SMB://ana@mac.local/", "mac.local", None);
        is("//nas/", "nas", None);
        for no in ["", r"\\", "smb://", "C:\\x", "a b", "ż"] {
            assert!(parse(no).is_none_or(|p| p.0 == "ż"), "{no}");
        }
    }

    #[test]
    fn letters_and_answers() {
        assert!(free_letters().iter().all(|l| ('D'..='Z').contains(l)));
        assert!(!free_letters().contains(&'C'));
        assert_eq!(refused(ERROR_LOGON_FAILURE, "nas"), Refused::WhoAreYou);
        assert!(refused(ERROR_BAD_NETPATH, "nas").to_string().starts_with("nas doesn’t answer"));
        assert!(!refused(ERROR_NOT_SUPPORTED, "nas").to_string().is_empty());
        connections();
    }
}
