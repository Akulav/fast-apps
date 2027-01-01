//! Where all the other settings are: on the pages of Windows' settings app, in the old Control Panel, and in tools that
//! neither of the two mentions. Windows' own lists say what there is, in the user's language. They are only read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use fast_common::shell;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, HSTRING, Interface, Result, w};

use crate::live::Live;
use crate::own::{self, Own};

/// What a click on it does.
#[derive(Clone, Debug, PartialEq)]
pub enum Opens {
    /// Changed right here: its number in `own::ALL`.
    Own(usize),
    /// Changed here too, and only on this PC like that.
    Live(Live),
    /// A page of Windows' settings, and the setting on it.
    Page(String, String),
    /// Something in the Control Panel, by the name Windows has for it.
    Panel(String),
    /// A program of Windows', and what it is told.
    Tool(&'static str, &'static str),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    /// The page it is on, or the window.
    pub place: String,
    pub opens: Opens,
    /// The name, the place and other words, in small letters.
    name_low: String,
    place_low: String,
    words: String,
}

impl Entry {
    fn new(name: &str, place: &str, words: &str, opens: Opens) -> Self {
        let (name, place) = (name.trim().to_string(), place.trim().to_string());
        let (name_low, place_low) = (name.to_lowercase(), place.to_lowercase());
        Entry { name, place, opens, name_low, place_low, words: words.to_lowercase() }
    }

    pub fn own(&self) -> Option<&'static Own> {
        if let Opens::Own(at) = self.opens { own::ALL.get(at) } else { None }
    }

    pub fn live(&self) -> Option<&Live> {
        if let Opens::Live(live) = &self.opens { Some(live) } else { None }
    }

    /// Is it a whole page or window, not one setting?
    pub fn whole(&self) -> bool {
        match &self.opens {
            Opens::Page(_, target) => target.is_empty(),
            Opens::Panel(_) => self.place == PANEL,
            _ => false,
        }
    }

    pub fn score(&self, question: &crate::find::Question) -> Option<u32> {
        let sum = question.score(|word| {
            let ways = [
                10 * word.fits(&self.name_low),
                8 * word.fits(&self.words),
                6 * word.fits(&self.place_low),
                4 * word.inside(&self.name_low),
            ];
            ways.into_iter().max().unwrap_or(0)
        })?;
        // what can be changed at once comes first, and a whole page before the parts of it
        Some(sum + if matches!(self.opens, Opens::Own(_) | Opens::Live(_)) { 20 } else { 3 * u32::from(self.whole()) })
    }
}

/// Opens it in Windows. False if that didn't work.
pub fn open(opens: &Opens) -> bool {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        match opens {
            Opens::Own(_) | Opens::Live(_) => Ok(()),
            Opens::Page(page, target) => open_page(page, target),
            Opens::Panel(name) => open_panel(name),
            Opens::Tool(program, arguments) => return run(program, arguments),
        }
        .is_ok()
    }
}

fn open_page(page: &str, target: &str) -> Result<()> {
    if let Some(page) = page.strip_prefix(SECURITY) {
        shell::open(&format!("windowsdefender://{page}"));
        return Ok(());
    }
    let target = if target.is_empty() { String::new() } else { format!("&target={target}") };
    let app = w!("windows.immersivecontrolpanel_cw5n1h2txyewy!microsoft.windows.immersivecontrolpanel");
    unsafe {
        let manager: IApplicationActivationManager =
            CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
        let _ = CoAllowSetForegroundWindow(&manager, None);
        manager.ActivateApplication(app, &HSTRING::from(format!("page={page}{target}")), AO_NONE).map(drop)
    }
}

fn open_panel(name: &str) -> Result<()> {
    // most of them can't be found by their name alone: Windows has to list them again
    let all = [TASKS, ITEMS].into_iter().flat_map(|f| folder(f).unwrap_or_default());
    let item = all.into_iter().find(|i| text_of(i, SIGDN_DESKTOPABSOLUTEPARSING) == name);
    let item = item.ok_or_else(|| windows::core::Error::from(ERROR_NOT_FOUND))?;
    unsafe {
        let list: *mut ITEMIDLIST = SHGetIDListFromObject(&item)?;
        let mut info = SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            // waits until it is started: this thread ends right afterwards, and would take it along
            fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
            lpIDList: list.cast(),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let done = ShellExecuteExW(&mut info);
        ILFree(Some(list));
        done
    }
}

fn system(file: &str) -> PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    Path::new(&windows).join("System32").join(file)
}

fn run(program: &str, arguments: &str) -> bool {
    let (program, folder) = (system(program), system(""));
    let (program, folder) = (HSTRING::from(program.as_path()), HSTRING::from(folder.as_path()));
    let arguments = HSTRING::from(arguments);
    let started = unsafe { ShellExecuteW(None, w!("open"), &program, &arguments, &folder, SW_SHOWNORMAL) };
    started.0 as usize > 32
}

// ---- what is changed here, and tools ----

pub fn own() -> Vec<Entry> {
    let one = |(at, own): (usize, &Own)| Entry::new(own.name, own.group, own.words, Opens::Own(at));
    own::ALL.iter().enumerate().filter(|o| o.1.read().is_some()).map(one).collect()
}

pub fn live(all: &[Live]) -> Vec<Entry> {
    let one = |l: &Live| Entry::new(&l.name, &l.head, &format!("{} {}", l.words, l.group), Opens::Live(l.clone()));
    all.iter().map(one).collect()
}

pub const TOOLS: [&str; 4] =
    ["Old windows with settings", "Manage this PC", "Look and repair", "Security and accounts"];

/// The group, the name, the program in System32, what it is told, and other words for it.
type Tool = (usize, &'static str, &'static str, &'static str, &'static str);
const ALL_TOOLS: &[Tool] = &[
    (
        0,
        "Advanced system settings",
        "SystemPropertiesAdvanced.exe",
        "",
        "sysdm.cpl performance profiles startup recovery",
    ),
    (0, "Environment variables", "rundll32.exe", "sysdm.cpl,EditEnvironmentVariables", "path env system user"),
    (
        0,
        "Visual effects and virtual memory",
        "SystemPropertiesPerformance.exe",
        "",
        "performance options page file pagefile swap animations",
    ),
    (0, "Computer name and domain", "SystemPropertiesComputerName.exe", "", "rename workgroup hostname"),
    (0, "System protection and restore points", "SystemPropertiesProtection.exe", "", "system restore backup"),
    (0, "Remote assistance and remote desktop", "SystemPropertiesRemote.exe", "", "rdp allow connections"),
    (0, "Device installation settings", "SystemPropertiesHardware.exe", "", "hardware drivers download automatically"),
    (0, "Network connections", "ncpa.cpl", "", "adapter ethernet wifi ip address dns bridge"),
    (0, "Sound: playback, recording, sounds", "mmsys.cpl", "", "audio speakers microphone communications old"),
    (0, "Mouse: buttons, pointers, wheel", "main.cpl", "", "cursor scheme double click speed old"),
    (0, "Keyboard: repeat and cursor", "rundll32.exe", "shell32.dll,Control_RunDLL main.cpl,@1", "blink rate old"),
    (
        0,
        "Region: formats for date and numbers",
        "intl.cpl",
        "",
        "locale language currency decimal administrative non-unicode utf-8",
    ),
    (0, "Date and time, more clocks, time server", "timedate.cpl", "", "ntp internet time zone clock old"),
    (0, "Internet options", "inetcpl.cpl", "", "proxy tls ssl certificates security zones"),
    (0, "Power options", "powercfg.cpl", "", "power plan scheme high performance balanced saver"),
    (
        0,
        "Power options in every detail",
        "rundll32.exe",
        "shell32.dll,Control_RunDLL powercfg.cpl,,3",
        "advanced usb suspend pci express processor state hard disk sleep",
    ),
    (0, "Programs and features", "appwiz.cpl", "", "uninstall remove change installed"),
    (0, "Windows features", "OptionalFeatures.exe", "", "turn on off hyper-v wsl sandbox .net telnet"),
    (
        0,
        "Desktop icons",
        "rundll32.exe",
        "shell32.dll,Control_RunDLL desk.cpl,,0",
        "this pc recycle bin network show hide",
    ),
    (0, "Screen saver", "rundll32.exe", "shell32.dll,Control_RunDLL desk.cpl,,1", "screensaver lock wait"),
    (0, "Folder options", "rundll32.exe", "shell32.dll,Options_RunDLL 7", "explorer view hidden files"),
    (0, "Game controllers", "joy.cpl", "", "gamepad joystick calibrate"),
    (
        0,
        "Text services and input languages",
        "rundll32.exe",
        "shell32.dll,Control_RunDLL input.dll,,{C07337D3-DB2C-4D0B-9A93-B722A6C106E2}",
        "language bar hotkeys switch keyboard layout",
    ),
    (0, "Pen and touch", "TabletPC.cpl", "", "tablet flicks handwriting"),
    (0, "Colour management", "colorcpl.exe", "", "color icc profile monitor"),
    (0, "Calibrate the screen’s colours", "dccw.exe", "", "display color calibration gamma"),
    (0, "ClearType: sharper text", "cttune.exe", "", "font smoothing tuner"),
    (0, "Phone and modem", "telephon.cpl", "", "dialing"),
    (
        0,
        "Graphics card and screen adapter",
        "rundll32.exe",
        "display.dll,ShowAdapterSettings 0",
        "monitor refresh rate modes properties",
    ),
    (1, "Device Manager", "devmgmt.msc", "", "drivers hardware"),
    (1, "Services", "services.msc", "", "background start automatic disabled"),
    (1, "Disk Management", "diskmgmt.msc", "", "partition format drive letter volume"),
    (1, "Task Scheduler", "taskschd.msc", "", "scheduled tasks automatic"),
    (1, "Computer Management", "compmgmt.msc", "", ""),
    (1, "Group Policy", "gpedit.msc", "", "policies local rules editor"),
    (1, "Shared folders", "fsmgmt.msc", "", "shares sessions open files network"),
    (1, "Print Management", "printmanagement.msc", "", "printers drivers queue"),
    (1, "Component Services", "comexp.msc", "", "com dcom"),
    (1, "Data sources (ODBC)", "odbcad32.exe", "", "database"),
    (1, "iSCSI disks", "iscsicpl.exe", "", "network storage initiator"),
    (1, "System configuration", "msconfig.exe", "", "msconfig boot safe mode startup"),
    (2, "Event Viewer", "eventvwr.msc", "", "logs errors crash"),
    (2, "Resource Monitor", "resmon.exe", "", "cpu disk network memory"),
    (2, "Performance Monitor", "perfmon.msc", "", "counters"),
    (2, "Reliability history", "perfmon.exe", "/rel", "crashes problems stability"),
    (2, "System information (Windows’ own)", "msinfo32.exe", "", "msinfo"),
    (2, "DirectX diagnosis", "dxdiag.exe", "", "graphics sound"),
    (2, "Memory test", "MdSched.exe", "", "ram diagnostic errors"),
    (2, "System restore", "rstrui.exe", "", "restore point go back undo"),
    (2, "Backup and restore (Windows 7)", "sdclt.exe", "", "image old"),
    (2, "Recovery drive", "RecoveryDrive.exe", "", "usb stick repair"),
    (2, "Optimize drives", "dfrgui.exe", "", "defragment trim ssd"),
    (2, "Disk Cleanup", "cleanmgr.exe", "", "temporary files free space"),
    (2, "Driver Verifier", "verifier.exe", "", "debug bluescreen"),
    (2, "Steps Recorder", "psr.exe", "", "screenshots help"),
    (2, "Character map", "charmap.exe", "", "special letters symbols font"),
    (3, "Firewall in every detail", "WF.msc", "", "rules ports inbound outbound advanced security"),
    (3, "Local Security Policy", "secpol.msc", "", "password rules audit rights"),
    (3, "Users and groups", "lusrmgr.msc", "", "local accounts administrators"),
    (3, "User accounts, sign in by itself", "Netplwiz.exe", "", "netplwiz automatic login password autologon"),
    (
        3,
        "Questions for permission (UAC)",
        "UserAccountControlSettings.exe",
        "",
        "user account control prompt administrator",
    ),
    (3, "Your certificates", "certmgr.msc", "", "certificate keys"),
    (3, "This PC’s certificates", "certlm.msc", "", "certificate keys machine"),
    (3, "Trusted platform module (TPM)", "tpm.msc", "", "security chip"),
    (3, "Saved passwords: backup", "credwiz.exe", "", "credential manager restore"),
];

/// Those this PC has.
pub fn tools() -> Vec<Entry> {
    let here = |t: &&Tool| system(t.2).is_file();
    let one = |t: &Tool| Entry::new(t.1, TOOLS[t.0], &format!("{} {}", t.4, t.2), Opens::Tool(t.2, t.3));
    ALL_TOOLS.iter().filter(here).map(one).collect()
}

// ---- the Control Panel ----

pub const PANEL: &str = "Control Panel";
const TASKS: &str = "shell:::{ED7BA470-8E54-465E-825C-99712043E01C}";
const ITEMS: &str = "shell:::{21EC2020-3AEA-1069-A2DD-08002B30309D}";

/// Number 5 and 18 of what Windows knows about documents: other words for it, and the program it belongs to.
const ABOUT: GUID = GUID::from_u128(0xf29f85e0_4ff9_1068_ab91_08002b27b3d9);

fn folder(name: &str) -> Result<Vec<IShellItem>> {
    unsafe {
        let folder: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(name), None)?;
        let all: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        let (mut found, mut one) = (Vec::new(), [None]);
        while found.len() < 2000 && all.Next(&mut one, None).is_ok() {
            let Some(item) = one[0].take() else { break };
            found.push(item);
        }
        Ok(found)
    }
}

fn text_of(item: &IShellItem, kind: SIGDN) -> String {
    let text = unsafe { item.GetDisplayName(kind).map(|t| shell::take_text(t)) };
    text.map(|t| t.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The windows of the Control Panel, and everything that can be done in them.
pub fn panel() -> Vec<Entry> {
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let more = |item: &IShellItem, pid| unsafe {
        let item: Option<IShellItem2> = item.cast().ok();
        let text = item.and_then(|i| i.GetString(&PROPERTYKEY { fmtid: ABOUT, pid }).ok());
        text.map(|t| shell::take_text(t).to_string_lossy().into_owned()).unwrap_or_default()
    };
    let one = |item: &IShellItem, place: Option<&str>| {
        let (name, path) = (text_of(item, SIGDN_NORMALDISPLAY), text_of(item, SIGDN_DESKTOPABSOLUTEPARSING));
        let place = place.map_or_else(|| more(item, 18), String::from);
        // some have no name, and can't be opened either
        (!name.is_empty() && !path.is_empty() && !name.starts_with("::"))
            .then(|| Entry::new(&name, &place, &more(item, 5), Opens::Panel(path)))
    };
    let mut all: Vec<Entry> = folder(TASKS).unwrap_or_default().iter().filter_map(|i| one(i, None)).collect();
    all.sort_by(|a, b| (&a.place_low, &a.name_low).cmp(&(&b.place_low, &b.name_low)));
    let mut items: Vec<Entry> = folder(ITEMS).unwrap_or_default().iter().filter_map(|i| one(i, Some(PANEL))).collect();
    items.sort_by(|a, b| a.name_low.cmp(&b.name_low));
    items.extend(all);
    items
}

// ---- Windows' settings ----

/// Before the name of a page that is in Windows Security.
const SECURITY: &str = "security:";
const SECURITY_NAME: &str = "Windows Security";

/// One line of Windows' list, before the words are looked up.
#[derive(Debug, PartialEq)]
struct Raw {
    page: String,
    target: String,
    name: String,
    words: String,
    /// It is only there with some version of Windows' search.
    special: bool,
}

fn between<'a>(text: &'a str, begin: &str, end: &str) -> Option<&'a str> {
    let from = text.find(begin)? + begin.len();
    Some(&text[from..from + text[from..].find(end)?])
}

/// Only such names are handed to Windows.
fn is_name(text: &str) -> bool {
    !text.is_empty() && text.len() < 200 && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.{}".contains(&b))
}

/// Reads Windows' list. It is plain enough to do without a whole XML reader.
fn read(list: &str) -> Vec<Raw> {
    let plain = |text: &str| text.replace("&amp;", "&").trim().to_string();
    let one = |part: &str| {
        let special = part.split('>').next().is_some_and(|head| head.contains("IncludeWithFeature"));
        let text = |name: &str| between(part, &format!("<{name}>"), &format!("</{name}>")).map(plain);
        let (name, words) = (text("Description")?, text("HighKeywords").unwrap_or_default());
        let Some(path) = between(part, "<Path>", "</Path>") else {
            // not on a page of the settings: of these, only Windows Security is taken
            let page = text("DeepLink").filter(|_| name.contains("SecHealthUI"))?;
            let page = if page == "None" { String::new() } else { page.to_lowercase() };
            return Some(Raw { page: format!("{SECURITY}{page}"), target: String::new(), name, words, special });
        };
        let nodes: Vec<(&str, &str)> = path
            .split("<Node ")
            .skip(1)
            .filter_map(|n| Some((between(n, "Type=\"", "\"")?, between(n, ">", "<")?)))
            .collect();
        let page = nodes.iter().find(|n| n.0 == "Page")?.1.trim().to_string();
        let target = nodes.last().filter(|n| n.0 != "Page").map_or("", |n| n.1.trim()).to_string();
        (is_name(&page) && (target.is_empty() || is_name(&target))).then_some(Raw {
            page,
            target,
            name,
            words,
            special,
        })
    };
    let mut all: Vec<Raw> = list.split("<SearchableContent").skip(1).filter_map(one).collect();
    // the same setting is in there once for each version of the search
    all.sort_by(|a, b| (&a.page, &a.target, a.special).cmp(&(&b.page, &b.target, b.special)));
    all.dedup_by(|a, b| a.page == b.page && a.target == b.target && (!a.target.is_empty() || a.name == b.name));
    all
}

/// Windows keeps the words in the user's language elsewhere: "@{windows?ms-resource://…}".
fn look_up(place: &str) -> String {
    if !place.starts_with('@') {
        return place.to_string();
    }
    let mut room = [0u16; 2048];
    match unsafe { SHLoadIndirectString(&HSTRING::from(place), &mut room, None) } {
        Ok(()) => {
            String::from_utf16_lossy(&room).split('\0').next().unwrap_or_default().replace(['\t', '\n', '\r'], " ")
        }
        Err(_) => String::new(),
    }
}

/// "SettingsPageNetworkProxy" says enough if Windows has no better name for a page.
fn name_of(page: &str) -> String {
    let page = page.trim_start_matches("SettingsPage").trim_end_matches(|c: char| c.is_ascii_digit());
    let mut name = String::new();
    for c in page.chars() {
        if c.is_uppercase() && name.chars().last().is_some_and(char::is_lowercase) {
            name.push(' ');
        }
        name.push(c);
    }
    name
}

/// Page, setting, name and other words, with the words looked up. This takes seconds: Windows opens a file for each.
fn resolve(raw: &[Raw]) -> Vec<[String; 4]> {
    let each = raw.len().div_ceil(6).max(1);
    let some = |part: &[Raw]| -> Vec<[String; 4]> {
        part.iter().map(|r| [r.page.clone(), r.target.clone(), look_up(&r.name), look_up(&r.words)]).collect()
    };
    std::thread::scope(|s| {
        let parts: Vec<_> = raw.chunks(each).map(|part| s.spawn(move || some(part))).collect();
        parts.into_iter().flat_map(|p| p.join().unwrap_or_default()).collect()
    })
}

fn entries(lines: &[[String; 4]]) -> Vec<Entry> {
    let mut names: HashMap<&str, &str> = HashMap::new();
    for [page, _, name, _] in lines.iter().filter(|l| l[1].is_empty() && !l[2].is_empty()) {
        names.entry(page).or_insert(name);
    }
    let one = |[page, target, name, words]: &[String; 4]| {
        if name.is_empty() {
            return None;
        }
        let place = match names.get(&**page) {
            _ if page.starts_with(SECURITY) => SECURITY_NAME.to_string(),
            Some(name) => name.to_string(),
            None => name_of(page),
        };
        Some(Entry::new(name, &place, words, Opens::Page(page.clone(), target.clone())))
    };
    let mut all: Vec<Entry> = lines.iter().filter_map(one).collect();
    all.sort_by(|a, b| (&a.place_low, !a.whole(), &a.name_low).cmp(&(&b.place_low, !b.whole(), &b.name_low)));
    all.dedup_by(|a, b| a.place == b.place && a.name == b.name);
    all
}

/// Windows' list for this version of Windows.
fn list() -> Option<PathBuf> {
    let windows = std::env::var_os("SystemRoot")?;
    let files = std::fs::read_dir(Path::new(&windows).join("ImmersiveControlPanel\\Settings")).ok()?.flatten();
    let wanted = files.filter(|f| f.file_name().to_string_lossy().starts_with("AllSystemSettings_"));
    wanted.max_by_key(|f| f.metadata().map_or(0, |m| m.len())).map(|f| f.path())
}

/// Where the words that were looked up are kept, so that it takes seconds only once after each update of Windows.
fn kept() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Akulav\\Fast Settings\\windows.txt"))
}

/// Says for which list and which language.
fn mark(list: &Path) -> Option<String> {
    let about = std::fs::metadata(list).ok()?;
    let when = about.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let mut language = [0u16; 85];
    let length = unsafe { windows::Win32::Globalization::GetUserDefaultLocaleName(&mut language) }.max(1) as usize - 1;
    let language = String::from_utf16_lossy(&language[..length]);
    let screen = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    Some(format!("2 {} {when} {language} {screen}", about.len()))
}

fn from_text(text: &str, mark: &str) -> Option<Vec<[String; 4]>> {
    let (first, rest) = text.split_once('\n')?;
    let line = |line: &str| {
        let parts: Vec<String> = line.split('\t').map(String::from).collect();
        let line: [String; 4] = parts.try_into().ok()?;
        let page = line[0].strip_prefix(SECURITY).unwrap_or(&line[0]);
        let fine = (page.is_empty() || is_name(page)) && (line[1].is_empty() || is_name(&line[1]));
        fine.then_some(line)
    };
    (first == mark).then(|| rest.lines().map(line).collect())?
}

/// Every setting on the pages of Windows' settings app.
pub fn windows() -> Vec<Entry> {
    let Some(list) = list() else { return Vec::new() };
    let (mark, kept) = (mark(&list).unwrap_or_default(), kept());
    if let Some(lines) = kept.as_ref().and_then(|k| from_text(&std::fs::read_to_string(k).ok()?, &mark)) {
        return entries(&lines);
    }
    let Ok(text) = std::fs::read_to_string(&list) else { return Vec::new() };
    let lines = resolve(&read(&text));
    if let Some(kept) = kept.filter(|_| !mark.is_empty() && lines.iter().any(|l| !l[2].is_empty())) {
        let _ = kept.parent().map(std::fs::create_dir_all);
        let text: Vec<String> = lines.iter().map(|l| l.join("\t")).collect();
        let _ = std::fs::write(kept, format!("{mark}\n{}", text.join("\n")));
    }
    entries(&lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::find::{Care, Question};

    const LIST: &str = r#"<PCSettings>
  <SearchableContent IncludeWithFeature="X"><SettingIdentity><SettingPaths><Path>
    <Node Type="Page">SettingsPageMouse</Node><Node Type="Group">G</Node><Node Type="Setting">Speed</Node>
  </Path></SettingPaths></SettingIdentity><SettingInformation><Description>Other</Description></SettingInformation></SearchableContent>
  <SearchableContent><SettingIdentity><SettingPaths><Path>
    <Node Type="Page">SettingsPageMouse</Node><Node Type="Group">G</Node><Node Type="Setting">Speed</Node>
  </Path></SettingPaths></SettingIdentity><SettingInformation><Description>Pointer &amp; speed</Description>
  <HighKeywords>fast;slow</HighKeywords></SettingInformation></SearchableContent>
  <SearchableContent><SettingIdentity><SettingPaths><Path><Node Type="Page">Bad" /x</Node></Path></SettingPaths>
  </SettingIdentity><SettingInformation><Description>Bad</Description></SettingInformation></SearchableContent>
  <SearchableContent><Description>Classic</Description><DeepLink>calc.exe</DeepLink></SearchableContent>
</PCSettings>"#;

    #[test]
    fn windows_list() {
        let all = read(LIST);
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!((&*all[0].page, &*all[0].target), ("SettingsPageMouse", "Speed"));
        assert_eq!((&*all[0].name, &*all[0].words), ("Pointer & speed", "fast;slow"));
        let all = entries(&resolve(&all));
        assert_eq!((&*all[0].name, &*all[0].place), ("Pointer & speed", "Mouse"));
        assert_eq!(name_of("SettingsPageNetworkProxy2"), "Network Proxy");
    }

    #[test]
    fn what_is_kept() {
        let text = "mark\nSettingsPageMouse\tSpeed\tPointer speed\tfast\nsecurity:\t\tWindows Security\t";
        assert_eq!(from_text(text, "mark").map(|l| l.len()), Some(2));
        assert_eq!(from_text(text, "other"), None);
        for broken in ["mark\nA B\t\tx\t", "mark\nPage\tSpeed\tx", "mark\nPage&x\t\tx\t", "mark"] {
            assert_eq!(from_text(broken, "mark"), None, "{broken}");
        }
    }

    #[test]
    fn what_comes_first() {
        let mut all = own();
        all.extend(tools());
        all.push(Entry::new("Mouse pointer speed", "Mouse", "cursor speed", Opens::Page("P".into(), "T".into())));
        let first = |typed: &str| {
            let question = Question::new(typed, Care::Exact).unwrap();
            let best = all.iter().filter_map(|e| Some((e.score(&question)?, e))).min_by_key(|e| std::cmp::Reverse(e.0));
            best.map(|e| &*e.1.name)
        };
        assert_eq!(first("dark mode"), Some("Dark mode for apps"));
        assert_eq!(first("file extensions"), Some("Show file extensions"));
        assert_eq!(first("mouse speed"), Some("Speed of the mouse pointer"));
        assert_eq!(first("device manager"), Some("Device Manager"));
        assert_eq!(first("mouse acceleration"), Some("Mouse acceleration"));
        assert_eq!(first("path env"), Some("Environment variables"));
    }

    /// Only looks: what Windows has on any PC.
    #[test]
    fn the_control_panel() {
        let all = panel();
        assert!(all.len() > 50, "{}", all.len());
        assert!(all.iter().all(|e| matches!(&e.opens, Opens::Panel(p) if !p.is_empty())));
    }
}
