//! Sharing one of this PC's folders. Windows wants an administrator for that, so it is done by our program started once
//! more with those rights. What it has to do, and the password, go to it through a pipe: a command line can be read by
//! every program on the PC.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};

use fast_common::registry;
use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::NetManagement::*;
use windows::Win32::NetworkManagement::WindowsFirewall::{INetFwPolicy2, NET_FW_PROFILE2_PRIVATE, NetFwPolicy2};
use windows::Win32::Networking::NetworkListManager::*;
use windows::Win32::Security::Authentication::Identity::*;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::{GetProcessId, INFINITE, WaitForSingleObject};
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{BSTR, Error, HSTRING, PCWSTR, PWSTR, w};

use crate::settings::KEY;

/// The switch for the program that has an administrator's rights.
pub const SWITCH: &str = "--share-helper";
/// By this we know an account that we made.
const OURS: &str = "Made by Fast Files, to share folders";
/// The folders we shared, one per line.
const SHARES: &str = "Shares";
/// Windows' sharing was off before we needed it.
const WAS_OFF: &str = "SharingWasOff";
/// "File and Printer Sharing" in Windows' firewall, in every language.
const FIREWALL: &str = "@FirewallAPI.dll,-28502";

type Res<T> = Result<T, String>;

#[derive(Clone, Debug, PartialEq)]
pub struct Shared {
    pub name: String,
    pub folder: PathBuf,
    pub user: String,
    /// The account is there only for sharing, and was made by us.
    pub ours: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    Share {
        what: Shared,
        /// Empty for the user's own account.
        password: String,
        /// Others may change what is in it.
        write: bool,
        /// Who the user is, if it is their own account.
        sid: String,
        /// Windows treats the network as one at home from now on.
        home: bool,
    },
    Stop {
        what: Shared,
        /// No other folder is shared with this account.
        last: bool,
        /// Sharing was off in Windows before us, and nothing is shared any more.
        off: bool,
    },
}

// ---- what is remembered ----

pub fn list() -> Vec<Shared> {
    let line = |line: &str| {
        let mut parts = line.split('\t');
        let mut next = || parts.next().map(String::from);
        Some(Shared { name: next()?, folder: next()?.into(), user: next()?, ours: next()? == "1" })
    };
    registry::read_text(KEY, SHARES).unwrap_or_default().lines().filter_map(line).collect()
}

fn save(all: &[Shared]) {
    let line = |s: &Shared| format!("{}\t{}\t{}\t{}", s.name, s.folder.display(), s.user, u8::from(s.ours));
    registry::write_text(KEY, SHARES, &all.iter().map(line).collect::<Vec<_>>().join("\n"));
}

/// Those that are still there. Windows' own settings can end one as well.
pub fn current() -> Vec<Shared> {
    let mut all = list();
    let before = all.len();
    all.retain(|s| exists(&s.name) != Some(false));
    if all.len() != before {
        save(&all);
    }
    all
}

/// Is there a shared folder with this name? None if Windows doesn't say.
fn exists(name: &str) -> Option<bool> {
    const NOT_FOUND: u32 = 2310;
    let mut data = std::ptr::null_mut();
    let code = unsafe { NetShareGetInfo(PCWSTR::null(), &HSTRING::from(name), 1, &mut data) };
    if !data.is_null() {
        unsafe { NetApiBufferFree(Some(data.cast_const().cast())) };
    }
    match code {
        0 => Some(true),
        NOT_FOUND => Some(false),
        _ => None,
    }
}

/// What it takes to stop sharing one of them.
pub fn stopping(what: Shared) -> Job {
    let all = list();
    let others = || all.iter().filter(|s| s.name != what.name);
    let last = !others().any(|s| s.user.eq_ignore_ascii_case(&what.user));
    let off = others().next().is_none() && registry::read_flag(KEY, WAS_OFF, false);
    Job::Stop { what, last, off }
}

// ---- what can be asked for ----

/// Why something can't be the name of a shared folder.
pub fn wrong_name(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        Some("The folder needs a name for the others.")
    } else if name.chars().count() > 80 || name.chars().any(|c| c.is_control() || "\\/:*?\"<>|[]+=;,%".contains(c)) {
        Some("This name has a character that can’t be in it, or it is too long.")
    } else {
        None
    }
}

pub fn wrong_user(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        Some("Choose a user name.")
    } else if name.chars().count() > 20
        || name.trim() != name
        || name.ends_with('.')
        || name.chars().any(|c| c.is_control() || "\\/:*?\"<>|[]+=;,@%".contains(c))
    {
        Some("A user name has 20 characters at most, and none of \\ / : * ? \" < > | [ ] + = ; , @ %")
    } else {
        None
    }
}

pub fn wrong_password(password: &str) -> Option<&'static str> {
    if password.chars().count() < 8 {
        Some("At least 8 characters. Everybody in your network could try to guess it.")
    } else if password.chars().count() > 120 || password.chars().any(char::is_control) {
        Some("This password can’t be used.")
    } else {
        None
    }
}

/// Folders that are never shared: Windows, programs and all that holds them, and everybody's own files at once.
pub fn wrong_folder(folder: &Path) -> Option<&'static str> {
    let text = folder.to_string_lossy();
    if !folder.is_absolute() || text.starts_with(r"\\") || text.contains(['\t', '\n']) {
        return Some("Choose a folder on this PC.");
    }
    let is = |a: &Path, b: &Path| {
        let (a, b) = (a.to_string_lossy().to_lowercase(), b.to_string_lossy().to_lowercase());
        let end = |s: String| s.trim_end_matches('\\').to_string() + "\\";
        end(a).starts_with(&end(b))
    };
    for name in
        ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramData", "USERPROFILE", "APPDATA", "LOCALAPPDATA"]
    {
        let Some(own) = std::env::var_os(name).map(PathBuf::from) else { continue };
        // the folders in the user's own are what one shares, but not all of them together, nor what apps keep
        let whole = name != "USERPROFILE" && is(folder, &own);
        if whole || is(&own, folder) {
            return Some(
                "Not this one: Windows, programs or all of your own files are in it. Choose a folder inside, or make one.",
            );
        }
    }
    None
}

/// A password that is easy to type on a phone.
pub fn new_password() -> Option<String> {
    let mut random = [0u8; 12];
    unsafe { BCryptGenRandom(None, &mut random, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().ok()?;
    // none that look alike; 32 and 8 of them, so that all are as likely
    let of = |letters: &str, bytes: &[u8]| -> String {
        bytes.iter().map(|b| letters.as_bytes()[*b as usize % letters.len()] as char).collect()
    };
    const LETTERS: &str = "abcdefghijkmnpqrstuvwxyzacehknrt";
    Some(format!("{}-{}-{}", of(LETTERS, &random[..4]), of(LETTERS, &random[4..8]), of("23456789", &random[8..])))
}

/// How others reach this PC: its name, and its number in the network. Nothing is sent to find that out.
pub fn addresses() -> (String, Option<String>) {
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    // only asks Windows which way it would send something to the outside
    let own = std::net::UdpSocket::bind("0.0.0.0:0").and_then(|s| {
        s.connect("192.0.2.1:9")?;
        s.local_addr()
    });
    (name, own.ok().map(|a| a.ip()).filter(|ip| !ip.is_loopback() && !ip.is_unspecified()).map(|ip| ip.to_string()))
}

fn networks() -> windows::core::Result<Vec<INetwork>> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let manager: INetworkListManager = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL)?;
        let all = manager.GetNetworks(NLM_ENUM_NETWORK_CONNECTED)?;
        let mut found = Vec::new();
        loop {
            let mut one = [None];
            if all.Next(&mut one, None).is_err() {
                break;
            }
            let [Some(network)] = one else { break };
            found.push(network);
        }
        Ok(found)
    }
}

/// Windows treats a network this PC is in as a public one, and hides the PC there.
pub fn in_public() -> bool {
    let public = |n: &INetwork| unsafe { n.GetCategory() }.is_ok_and(|c| c == NLM_NETWORK_CATEGORY_PUBLIC);
    networks().unwrap_or_default().iter().any(public)
}

// ---- asking for it ----

fn send(pipe: &mut File, lines: &[String]) -> io::Result<()> {
    let text = lines.join("\n");
    pipe.write_all(&(text.len() as u32).to_le_bytes())?;
    pipe.write_all(text.as_bytes())?;
    pipe.flush()
}

fn receive(pipe: &mut File) -> io::Result<Vec<String>> {
    let mut length = [0; 4];
    pipe.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > 1 << 20 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut text = vec![0; length];
    pipe.read_exact(&mut text)?;
    let text = String::from_utf8(text).map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(text.split('\n').map(String::from).collect())
}

fn to_lines(job: &Job) -> Vec<String> {
    let flag = |b: bool| u8::from(b).to_string();
    let of = |s: &Shared| [s.name.clone(), s.folder.to_string_lossy().into_owned(), s.user.clone(), flag(s.ours)];
    match job {
        Job::Share { what, password, write, sid, home } => {
            let more = [password.clone(), flag(*write), sid.clone(), flag(*home)];
            ["share".to_string()].into_iter().chain(of(what)).chain(more).collect()
        }
        Job::Stop { what, last, off } => {
            ["stop".to_string()].into_iter().chain(of(what)).chain([flag(*last), flag(*off)]).collect()
        }
    }
}

fn from_lines(lines: &[String]) -> Option<Job> {
    let of = |name: &String, folder: &String, user: &String, ours: &String| Shared {
        name: name.clone(),
        folder: folder.into(),
        user: user.clone(),
        ours: ours == "1",
    };
    match lines {
        [job, name, folder, user, ours, password, write, sid, home] if job == "share" => Some(Job::Share {
            what: of(name, folder, user, ours),
            password: password.clone(),
            write: write == "1",
            sid: sid.clone(),
            home: home == "1",
        }),
        [job, name, folder, user, ours, last, off] if job == "stop" => {
            Some(Job::Stop { what: of(name, folder, user, ours), last: last == "1", off: off == "1" })
        }
        _ => None,
    }
}

fn said(code: u32) -> String {
    Error::from_hresult(WIN32_ERROR(code).to_hresult()).message()
}

/// Has an administrator's program do it, one after the other, after Windows asked the user. Takes as long as the user
/// does.
pub fn ask(jobs: &[Job]) -> Res<()> {
    let was_off = is_off();
    let nowhere = "The part that needs an administrator didn’t answer.".to_string();
    let mut random = [0u8; 16];
    unsafe { BCryptGenRandom(None, &mut random, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().map_err(|e| e.message())?;
    let name = format!(r"\\.\pipe\fast-files-{}", random.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let pipe = unsafe {
        let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        let access = PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE;
        CreateNamedPipeW(&HSTRING::from(&*name), access, mode, 1, 4096, 4096, 0, None)
    };
    if pipe.is_invalid() {
        return Err(Error::from_thread().message());
    }
    let mut file = unsafe { File::from_raw_handle(pipe.0) };
    let program = std::env::current_exe().map_err(|e| e.to_string())?;
    let (program, arguments) = (HSTRING::from(program.as_path()), HSTRING::from(format!("{SWITCH} {name}")));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(program.as_ptr()),
        lpParameters: PCWSTR(arguments.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut info) }.is_err() || info.hProcess.is_invalid() {
        return Err("Windows was not given permission, so nothing was changed.".into());
    }
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess.0) };
    let started = unsafe { GetProcessId(info.hProcess) };
    // if it ends without a word, somebody else must take the pipe, or we would wait for ever
    let watched = process.try_clone().map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        use std::os::windows::io::AsRawHandle;
        unsafe { WaitForSingleObject(HANDLE(watched.as_raw_handle()), INFINITE) };
        let _ = std::fs::OpenOptions::new().read(true).write(true).open(name);
    });
    let mut other = 0;
    unsafe {
        let _ = ConnectNamedPipe(pipe, None); // it fails if the other side was faster, which is fine
        GetNamedPipeClientProcessId(pipe, &mut other).map_err(|_| nowhere.clone())?;
    }
    // the password is for the one we started and for nobody else
    if other != started || started == 0 {
        return Err(nowhere);
    }
    for job in jobs {
        send(&mut file, &to_lines(job)).map_err(|_| nowhere.clone())?;
        let answer = receive(&mut file).map_err(|_| nowhere.clone())?;
        if answer.first().is_none_or(|a| a != "ok") {
            return Err(answer.get(1).cloned().unwrap_or_default());
        }
        remember(job, was_off);
    }
    Ok(())
}

fn remember(job: &Job, was_off: bool) {
    let mut all = list();
    match job {
        Job::Share { what, .. } => {
            if was_off {
                registry::write_number(KEY, WAS_OFF, 1);
            }
            all.retain(|s| !s.name.eq_ignore_ascii_case(&what.name));
            all.push(what.clone());
        }
        Job::Stop { what, off, .. } => {
            all.retain(|s| s != what);
            if *off {
                registry::delete_value(KEY, WAS_OFF);
            }
        }
    }
    save(&all);
}

/// Stops sharing everything we ever shared: Fast Files is about to be removed.
pub fn stop_all() -> Res<()> {
    let all = current();
    if all.is_empty() {
        return Ok(());
    }
    let was_off = registry::read_flag(KEY, WAS_OFF, false);
    ask(&all_stopped(&all, was_off))
}

fn all_stopped(all: &[Shared], was_off: bool) -> Vec<Job> {
    let one = |(i, what): (usize, &Shared)| {
        let rest = &all[i + 1..];
        let last = !rest.iter().any(|s| s.user.eq_ignore_ascii_case(&what.user));
        Job::Stop { what: what.clone(), last, off: was_off && rest.is_empty() }
    };
    all.iter().enumerate().map(one).collect()
}

// ---- doing it, as administrator ----

/// The program as the helper. `pipe` is where it is told what to do.
pub fn help(pipe: &str) {
    if !pipe.starts_with(r"\\.\pipe\fast-files-") {
        return;
    }
    let Ok(mut pipe) = std::fs::OpenOptions::new().read(true).write(true).open(pipe) else { return };
    // until the other side has no more
    while let Ok(lines) = receive(&mut pipe) {
        let done = from_lines(&lines).ok_or("This wasn’t understood.".to_string()).and_then(carry_out);
        let answer = match done {
            Ok(()) => vec!["ok".to_string()],
            Err(why) => vec!["no".into(), why.replace('\n', " ")],
        };
        if send(&mut pipe, &answer).is_err() {
            return;
        }
    }
}

fn carry_out(job: Job) -> Res<()> {
    match job {
        Job::Share { what, password, write, sid, home } => {
            let off = is_off();
            share(&what, &password, write, &sid, home).inspect_err(|_| {
                if off {
                    let _ = turn_server_off();
                }
            })
        }
        Job::Stop { what, last, off } => stop(&what, last).and_then(|()| {
            let done = if off { turn_server_off() } else { Ok(()) };
            done.map_err(|e| format!("It isn’t shared any more, but Windows’ sharing is still on. {}", e.message()))
        }),
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// Was this account made by us? None if there is no such account.
fn is_ours(user: &str) -> Option<bool> {
    let mut data: *mut u8 = std::ptr::null_mut();
    let code = unsafe { NetUserGetInfo(PCWSTR::null(), &HSTRING::from(user), 1, &mut data) };
    if code != 0 || data.is_null() {
        return None;
    }
    unsafe {
        let comment = (*data.cast::<USER_INFO_1>()).usri1_comment;
        let ours = !comment.is_null() && comment.to_string().is_ok_and(|c| c == OURS);
        NetApiBufferFree(Some(data.cast_const().cast()));
        Some(ours)
    }
}

fn account_words(code: u32) -> String {
    match code {
        2245 => "Windows wants a longer or more mixed password, with letters, numbers and signs.".into(),
        2202 => "Windows doesn’t take this user name.".into(),
        code => format!("The account couldn’t be made. {}", said(code)),
    }
}

/// An account in no group. `only_from_network` then keeps it from signing in to this PC.
fn make_account(user: &str, password: &str) -> Res<bool> {
    let mut password = wide(password);
    match is_ours(user) {
        Some(false) => Err(format!("There is an account {user} on this PC already. Choose another user name.")),
        Some(true) => {
            let new = USER_INFO_1003 { usri1003_password: PWSTR(password.as_mut_ptr()) };
            let into = (&raw const new).cast();
            match unsafe { NetUserSetInfo(PCWSTR::null(), &HSTRING::from(user), 1003, into, None) } {
                0 => Ok(false),
                code => Err(account_words(code)),
            }
        }
        None => {
            let (mut name, mut comment) = (wide(user), wide(OURS));
            let new = USER_INFO_1 {
                usri1_name: PWSTR(name.as_mut_ptr()),
                usri1_password: PWSTR(password.as_mut_ptr()),
                usri1_priv: USER_PRIV_USER,
                usri1_comment: PWSTR(comment.as_mut_ptr()),
                usri1_flags: USER_ACCOUNT_FLAGS(
                    UF_SCRIPT.0 | UF_NORMAL_ACCOUNT | UF_DONT_EXPIRE_PASSWD.0 | UF_PASSWD_CANT_CHANGE.0,
                ),
                ..Default::default()
            };
            match unsafe { NetUserAdd(PCWSTR::null(), 1, (&raw const new).cast(), None) } {
                0 => Ok(true),
                code => Err(account_words(code)),
            }
        }
    }
}

/// Memory that Windows made, given back when dropped.
struct Local(*mut core::ffi::c_void);

impl Drop for Local {
    fn drop(&mut self) {
        unsafe { LocalFree(Some(HLOCAL(self.0))) };
    }
}

fn sid_of(user: &str) -> Res<String> {
    let host = std::env::var("COMPUTERNAME").unwrap_or_default();
    let name = HSTRING::from(format!("{host}\\{user}"));
    let (mut sid, mut size) = ([0u64; 16], 128u32); // aligned; a SID has 68 bytes at most
    let (mut domain, mut length, mut kind) = ([0u16; 256], 256u32, SID_NAME_USE::default());
    let id = PSID(sid.as_mut_ptr().cast());
    let mut text = PWSTR::null();
    unsafe {
        let into = Some(PWSTR(domain.as_mut_ptr()));
        LookupAccountNameW(PCWSTR::null(), &name, Some(id), &mut size, into, &mut length, &mut kind)
            .and_then(|_| ConvertSidToStringSidW(id, &mut text))
            .map_err(|e| e.message())?;
        let _free = Local(text.0.cast());
        text.to_string().map_err(|e| e.to_string())
    }
}

/// Forbids an account to sign in to this PC, at the keyboard and by remote desktop, or forgets what was said about it.
/// Without this it could: Windows counts everybody it knows among its users.
fn only_from_network(sid: &str, forbid: bool) -> Res<()> {
    let mut id = PSID::default();
    unsafe {
        ConvertStringSidToSidW(&HSTRING::from(sid), &mut id).map_err(|e| e.message())?;
        let _id = Local(id.0);
        let failed =
            |status| format!("The account couldn’t be kept from signing in. {}", said(LsaNtStatusToWinError(status)));
        let mut policy = LSA_HANDLE::default();
        let access = (POLICY_CREATE_ACCOUNT | POLICY_LOOKUP_NAMES) as u32;
        let opened = LsaOpenPolicy(None, &LSA_OBJECT_ATTRIBUTES::default(), access, &mut policy);
        if opened.is_err() {
            return Err(failed(opened));
        }
        let mut names = ["SeDenyInteractiveLogonRight", "SeDenyRemoteInteractiveLogonRight"].map(wide);
        let rights = names.each_mut().map(|n| {
            let length = (n.len() * 2) as u16;
            LSA_UNICODE_STRING { Length: length - 2, MaximumLength: length, Buffer: PWSTR(n.as_mut_ptr()) }
        });
        let done =
            if forbid { LsaAddAccountRights(policy, id, &rights) } else { LsaRemoveAccountRights(policy, id, 1, None) };
        let _ = LsaClose(policy);
        if done.is_err() && forbid { Err(failed(done)) } else { Ok(()) }
    }
}

/// A SID as text, and nothing else that could change what is made of it.
fn is_sid(text: &str) -> bool {
    text.starts_with("S-1-") && text.len() < 190 && text[4..].chars().all(|c| c.is_ascii_digit() || c == '-')
}

/// Lets an account into the folder, or takes that away again.
fn allow(folder: &Path, sid: &str, access: Option<u32>) -> Res<()> {
    let folder = HSTRING::from(folder);
    let mut id = PSID::default();
    let (mut old, mut new, mut whole) = (std::ptr::null_mut(), std::ptr::null_mut(), PSECURITY_DESCRIPTOR::default());
    unsafe {
        ConvertStringSidToSidW(&HSTRING::from(sid), &mut id).map_err(|e| e.message())?;
        let _id = Local(id.0);
        let what = DACL_SECURITY_INFORMATION;
        let code = GetNamedSecurityInfoW(&folder, SE_FILE_OBJECT, what, None, None, Some(&mut old), None, &mut whole);
        if code != NO_ERROR {
            return Err(said(code.0));
        }
        let _whole = Local(whole.0);
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: access.unwrap_or(0),
            grfAccessMode: if access.is_some() { SET_ACCESS } else { REVOKE_ACCESS },
            grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
            Trustee: TRUSTEE_W { TrusteeForm: TRUSTEE_IS_SID, ptstrName: PWSTR(id.0.cast()), ..Default::default() },
        };
        let code = SetEntriesInAclW(Some(&[entry]), Some(old.cast_const()), &mut new);
        if code != NO_ERROR {
            return Err(said(code.0));
        }
        let _new = Local(new.cast());
        match SetNamedSecurityInfoW(&folder, SE_FILE_OBJECT, what, None, None, Some(new.cast_const()), None) {
            NO_ERROR => Ok(()),
            code => Err(format!("The folder can’t be opened to others. {}", said(code.0))),
        }
    }
}

const READ: u32 = 0x1200A9;
const CHANGE: u32 = 0x1301BF;

fn add_share(what: &Shared, sid: &str, write: bool) -> Res<()> {
    let access = if write { CHANGE } else { READ };
    let (mut name, mut path) = (wide(&what.name), wide(&what.folder.to_string_lossy()));
    let mut remark = wide("Shared by Fast Files");
    let mut rights = PSECURITY_DESCRIPTOR::default();
    unsafe {
        // this account and nobody else
        let words = HSTRING::from(format!("D:(A;;0x{access:X};;;{sid})"));
        ConvertStringSecurityDescriptorToSecurityDescriptorW(&words, SDDL_REVISION_1, &mut rights, None)
            .map_err(|e| e.message())?;
        let _rights = Local(rights.0);
        let new = SHARE_INFO_502 {
            shi502_netname: PWSTR(name.as_mut_ptr()),
            shi502_type: STYPE_DISKTREE,
            shi502_remark: PWSTR(remark.as_mut_ptr()),
            shi502_max_uses: u32::MAX,
            shi502_path: PWSTR(path.as_mut_ptr()),
            shi502_security_descriptor: rights,
            ..Default::default()
        };
        match NetShareAdd(PCWSTR::null(), 502, (&raw const new).cast(), None) {
            0 => Ok(()),
            2118 => Err("A folder is shared under this name already. Choose another name.".into()),
            code => Err(format!("The folder couldn’t be shared. {}", said(code))),
        }
    }
}

/// A handle of the service manager, closed when dropped.
struct Service(SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        let _ = unsafe { CloseServiceHandle(self.0) };
    }
}

/// The service in Windows that gives out shared folders.
fn server(access: u32) -> windows::core::Result<Service> {
    unsafe {
        let manager = Service(OpenSCManagerW(None, None, SC_MANAGER_CONNECT)?);
        OpenServiceW(manager.0, w!("LanmanServer"), access).map(Service)
    }
}

fn server_state() -> windows::core::Result<SERVICE_STATUS_CURRENT_STATE> {
    let mut status = SERVICE_STATUS::default();
    unsafe { QueryServiceStatus(server(SERVICE_QUERY_STATUS)?.0, &mut status) }?;
    Ok(status.dwCurrentState)
}

/// Sharing is turned off in Windows altogether, so that it takes more than starting something.
pub fn is_off() -> bool {
    let kind = registry::number_of(HKEY_LOCAL_MACHINE, "SYSTEM\\CurrentControlSet\\Services\\LanmanServer", "Start");
    kind == Some(SERVICE_DISABLED.0) && server_state().is_ok_and(|s| s == SERVICE_STOPPED)
}

fn set_server(service: &Service, start: SERVICE_START_TYPE) -> windows::core::Result<()> {
    let (kind, error, no) = (ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE), SERVICE_ERROR(SERVICE_NO_CHANGE), PCWSTR::null());
    unsafe { ChangeServiceConfigW(service.0, kind, start, error, no, no, None, no, no, no, no) }
}

fn start_server() -> Res<()> {
    let start = || {
        let off = is_off();
        let service = server(SERVICE_START | if off { SERVICE_CHANGE_CONFIG } else { 0 })?;
        if off {
            set_server(&service, SERVICE_AUTO_START)?;
        }
        match unsafe { StartServiceW(service.0, None) } {
            Err(e) if e.code() != ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => {
                if off {
                    let _ = set_server(&service, SERVICE_DISABLED);
                }
                Err(e)
            }
            _ => Ok(()),
        }
    };
    start().map_err(|e| format!("Windows’ own service for sharing, “Server”, couldn’t be started. {}", e.message()))?;
    for _ in 0..100 {
        if server_state().is_ok_and(|s| s == SERVICE_RUNNING) {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err("Windows’ own service for sharing, “Server”, didn’t start in time.".into())
}

/// As it was before we needed it.
fn turn_server_off() -> windows::core::Result<()> {
    let service = server(SERVICE_STOP | SERVICE_CHANGE_CONFIG)?;
    set_server(&service, SERVICE_DISABLED)?;
    // if something else needs it now, it goes with the next restart
    let _ = unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut SERVICE_STATUS::default()) };
    Ok(())
}

/// Lets others through Windows' firewall, in networks that are private.
fn open_firewall() -> windows::core::Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let policy: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_ALL)?;
        let (private, group) = (NET_FW_PROFILE2_PRIVATE.0, BSTR::from(FIREWALL));
        if policy.IsRuleGroupEnabled(private, &group)? == VARIANT_FALSE {
            policy.EnableRuleGroup(private, &group, VARIANT_TRUE)?;
        }
        Ok(())
    }
}

fn share(what: &Shared, password: &str, write: bool, sid: &str, home: bool) -> Res<()> {
    // checked here once more: this side has an administrator's rights
    let wrong = wrong_name(&what.name).or(wrong_folder(&what.folder)).or(wrong_user(&what.user));
    if let Some(wrong) = wrong.or(if what.ours { wrong_password(password) } else { None }) {
        return Err(wrong.into());
    }
    if !what.folder.is_dir() {
        return Err("This folder isn’t there.".into());
    }
    start_server()?;
    if exists(&what.name) == Some(true) {
        return Err("A folder is shared under this name already. Choose another name.".into());
    }
    let made = what.ours && make_account(&what.user, password)?;
    let shared = || {
        let sid = if what.ours { sid_of(&what.user)? } else { sid.to_string() };
        if !is_sid(&sid) {
            return Err("This account wasn’t found.".into());
        }
        if what.ours {
            only_from_network(&sid, true)?;
            allow(&what.folder, &sid, Some(if write { CHANGE } else { READ }))?;
        }
        add_share(what, &sid, write).inspect_err(|_| {
            if what.ours {
                let _ = allow(&what.folder, &sid, None);
            }
        })
    };
    if let Err(why) = shared() {
        if made {
            if let Ok(sid) = sid_of(&what.user) {
                let _ = only_from_network(&sid, false);
            }
            unsafe { NetUserDel(PCWSTR::null(), &HSTRING::from(&*what.user)) };
        }
        return Err(why);
    }
    let undo = |why: String| {
        let _ = stop(what, made);
        why
    };
    open_firewall().map_err(|e| undo(format!("Windows’ firewall couldn’t be opened. {}", e.message())))?;
    if home {
        for network in networks().unwrap_or_default() {
            unsafe {
                if network.GetCategory().is_ok_and(|c| c == NLM_NETWORK_CATEGORY_PUBLIC) {
                    let set = network.SetCategory(NLM_NETWORK_CATEGORY_PRIVATE);
                    set.map_err(|e| undo(format!("The network couldn’t be set to private. {}", e.message())))?;
                }
            }
        }
    }
    Ok(())
}

fn stop(what: &Shared, last: bool) -> Res<()> {
    const NOT_FOUND: u32 = 2310;
    match unsafe { NetShareDel(PCWSTR::null(), &HSTRING::from(&*what.name), None) } {
        0 | NOT_FOUND => {}
        code => return Err(said(code)),
    }
    if what.ours && is_ours(&what.user) == Some(true) {
        let sid = sid_of(&what.user)?;
        // the folder may be gone by now
        let revoked = allow(&what.folder, &sid, None);
        if last {
            let _ = only_from_network(&sid, false);
            match unsafe { NetUserDel(PCWSTR::null(), &HSTRING::from(&*what.user)) } {
                0 => {}
                code => {
                    return Err(format!(
                        "It isn’t shared any more, but the account {} is still there. {}",
                        what.user,
                        said(code)
                    ));
                }
            }
        }
        if what.folder.is_dir() {
            revoked?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared(ours: bool) -> Shared {
        Shared { name: "Films".into(), folder: "D:\\My films".into(), user: "guest1".into(), ours }
    }

    #[test]
    fn through_the_pipe() {
        let jobs = [
            Job::Share { what: shared(true), password: "ż \t\"x".into(), write: true, sid: String::new(), home: true },
            Job::Share { what: shared(false), password: String::new(), write: false, sid: "S-1".into(), home: false },
            Job::Stop { what: shared(true), last: true, off: false },
        ];
        for job in jobs {
            assert_eq!(from_lines(&to_lines(&job)), Some(job));
        }
        assert_eq!(from_lines(&["share".into(), "x".into()]), None);
    }

    #[test]
    fn stopping_all() {
        let mut all = vec![shared(true), shared(true), shared(false)];
        all[2].user = "me".into();
        let stops = all_stopped(&all, true);
        let flags = |j: &Job| {
            matches!(j, Job::Stop { last: true, .. }) as u8 + 2 * matches!(j, Job::Stop { off: true, .. }) as u8
        };
        assert_eq!(stops.iter().map(flags).collect::<Vec<_>>(), [0, 1, 3]);
    }

    #[test]
    fn what_is_refused() {
        assert!(wrong_name("Films 2024").is_none() && wrong_name("a/b").is_some() && wrong_name(" ").is_some());
        assert!(wrong_user("ana").is_none() && wrong_user("a@b").is_some() && wrong_user("ana ").is_some());
        assert!(wrong_user("a name that is much too long").is_some());
        assert!(wrong_password("1234567").is_some() && wrong_password("12345678").is_none());
        let home = std::env::var("USERPROFILE").unwrap();
        for no in [
            "C:\\",
            "C:\\Windows\\System32",
            "C:\\Program Files",
            "C:\\Users",
            &home,
            r"\\nas\x",
            "films",
            "c:\\programdata\\x",
        ] {
            assert!(wrong_folder(Path::new(no)).is_some(), "{no}");
        }
        for yes in
            [format!("{home}\\Pictures"), "D:\\".into(), "D:\\Films".into(), "C:\\Films".into(), "C:\\Windows2".into()]
        {
            assert!(wrong_folder(Path::new(&yes)).is_none(), "{yes}");
        }
    }

    #[test]
    fn passwords_and_addresses() {
        let (a, b) = (new_password().unwrap(), new_password().unwrap());
        assert!(a != b && a.len() == 14 && wrong_password(&a).is_none(), "{a}");
        assert!(!addresses().0.is_empty());
        assert!(is_sid("S-1-5-21-1-2-3-1001") && !is_sid("S-1-1-0)(A;;GA;;;WD") && !is_sid(""));
        in_public();
        // Windows doesn't say it while sharing is off
        assert_ne!(exists("no such folder is shared"), Some(true));
        assert!(!is_off() || server_state().unwrap() == SERVICE_STOPPED);
    }
}
