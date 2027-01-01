//! Finds what is left of apps that are gone. It only looks.
//!
//! "Sure" is what names a program that isn't there any more: a shortcut, an entry in a list. Everything that only looks
//! like it belongs to nobody, as a folder with an unknown name, is a "maybe", for the user to judge.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use fast_common::hive::{self, MACHINE, Place, USER};
use fast_common::shell;
use windows::Win32::UI::Shell::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// It belonged to what was removed here just now.
    Fresh,
    /// In Windows' list of installed apps, but gone.
    Listed,
    Startup,
    Shortcut,
    /// Windows' list of programs that can be started by their name.
    Command,
    Folder,
    /// Settings in the registry.
    Settings,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Kind::Fresh => "Left by what you just removed",
            Kind::Listed => "Still in the list of installed apps",
            Kind::Startup => "Would start with Windows, but is gone",
            Kind::Shortcut => "Shortcuts that lead nowhere",
            Kind::Command => "Names of programs that are gone",
            Kind::Folder => "Folders without an app",
            Kind::Settings => "Settings without an app",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum What {
    /// A file or a folder.
    Path(PathBuf),
    Key(Place),
    /// One value in a key.
    Value(Place, String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: Kind,
    pub what: What,
    pub name: String,
    /// Why it is here.
    pub why: String,
    pub sure: bool,
    /// None for the registry, where it is next to nothing.
    pub size: Option<u64>,
}

impl Item {
    pub fn place(&self) -> String {
        match &self.what {
            What::Path(path) => path.display().to_string(),
            What::Key(place) => place.to_string(),
            What::Value(place, name) => format!("{place}  ›  {name}"),
        }
    }
}

pub const UNINSTALL: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APP_PATHS: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\App Paths";
/// What was used within this time belongs to somebody.
const QUIET: Duration = Duration::from_secs(90 * 86400);
const TICKS: u64 = 10_000_000;

/// For the two halves of the registry: programs with 64 and with 32 bits.
pub fn both(path: &str) -> [Place; 3] {
    let old = path.replacen("Software\\", "Software\\WOW6432Node\\", 1);
    [Place::new(USER, path), Place::new(MACHINE, path), Place::new(MACHINE, &old)]
}

pub fn text(place: &Place, name: &str) -> Option<String> {
    let value = hive::value(place, name)?;
    let text = hive::text_in(&value.data)?.trim().to_string();
    (!text.is_empty()).then(|| filled_in(&text))
}

pub fn number(place: &Place, name: &str) -> Option<u32> {
    Some(u32::from_le_bytes(hive::value(place, name)?.data.try_into().ok()?))
}

/// With what stands for `%APPDATA%` and the like.
fn filled_in(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('%') {
        out.push_str(before);
        match after.split_once('%') {
            Some((name, behind)) if std::env::var(name).is_ok() => {
                out.push_str(&std::env::var(name).unwrap_or_default());
                rest = behind;
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out + rest
}

/// The program in a command line, which often has no quotation marks around a path with spaces. `there` says if a file
/// exists.
pub fn program_of(command: &str, there: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let command = command.trim();
    if let Some(rest) = command.strip_prefix('"') {
        return Some(PathBuf::from(rest.split('"').next()?)).filter(|p| p.is_absolute());
    }
    // the shortest beginning that is a file, or up to the first .exe
    let ends = command.match_indices(' ').map(|(at, _)| at).chain([command.len()]);
    let mut candidates = ends.map(|end| PathBuf::from(&command[..end]));
    let real = candidates.find(|p| p.is_absolute() && there(p));
    real.or_else(|| {
        let lower = command.to_ascii_lowercase();
        let end = lower.find(".exe").map(|at| at + 4)?;
        Some(PathBuf::from(command.get(..end)?)).filter(|p| p.is_absolute())
    })
}

/// Is it certain that nothing is there? A stick that isn't plugged in, or a server that sleeps, says nothing.
pub fn is_gone(path: &Path, fixed: &[PathBuf]) -> bool {
    let on_disk = fixed.iter().any(|d| path.starts_with(d));
    on_disk && matches!(std::fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// The disks that are always there.
fn fixed_disks() -> Vec<PathBuf> {
    shell::drives().into_iter().filter(|d| !d.removable && !d.network && d.total > 0).map(|d| d.path).collect()
}

/// The letters and digits of a name in small letters: "7-Zip" is "7zip".
pub fn plain(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Everything on this PC that shows that an app is there.
#[derive(Default)]
pub struct Known {
    /// Names of apps, of those who made them, and of programs. In small letters, without signs.
    names: HashSet<String>,
    /// Folders and programs, in small letters.
    paths: Vec<PathBuf>,
}

impl Known {
    pub fn name(&mut self, name: &str) {
        let whole = plain(name);
        if whole.len() >= 2 {
            self.names.insert(whole);
        }
        // "Mozilla Firefox (x64 en-US)": each word can be the name of a folder
        for word in name.split(|c: char| !c.is_alphanumeric()) {
            if word.chars().count() >= 4 && !COMMON.contains(&word.to_lowercase().as_str()) {
                self.names.insert(plain(word));
            }
        }
    }

    pub fn path(&mut self, path: &Path) {
        // the folders it is in say a name too: C:\Program Files\Adobe\Reader\…
        for part in path.components() {
            if let Component::Normal(name) = part {
                let name = plain(&name.to_string_lossy());
                if name.len() >= 3 && !PLACES.contains(&name.as_str()) {
                    self.names.insert(name);
                }
            }
        }
        if let Some(stem) = path.file_stem() {
            self.name(&stem.to_string_lossy());
        }
        self.paths.push(PathBuf::from(path.to_string_lossy().to_lowercase()));
    }

    /// Does this name belong to something that is there? In doubt, yes.
    pub fn has(&self, name: &str) -> bool {
        let name = plain(name);
        name.chars().count() < 3
            || self.names.contains(&name)
            || self.names.iter().any(|n| {
                let (short, long) = if n.len() < name.len() { (n, &name) } else { (&name, n) };
                short.chars().count() >= 4 && long.contains(short.as_str())
            })
    }

    pub fn uses(&self, folder: &Path) -> bool {
        let folder = PathBuf::from(folder.to_string_lossy().to_lowercase());
        self.paths.iter().any(|p| p.starts_with(&folder))
    }
}

/// Words that stand in many names and say nothing.
const COMMON: [&str; 28] = [
    "microsoft",
    "windows",
    "update",
    "software",
    "version",
    "tools",
    "desktop",
    "studio",
    "service",
    "manager",
    "player",
    "driver",
    "drivers",
    "runtime",
    "games",
    "game",
    "launcher",
    "browser",
    "client",
    "data",
    "free",
    "inc",
    "corporation",
    "limited",
    "gmbh",
    "company",
    "team",
    "setup",
];

/// Folders that everything is in.
const PLACES: [&str; 22] = [
    "programfiles",
    "programfilesx86",
    "programdata",
    "users",
    "windows",
    "system32",
    "syswow64",
    "appdata",
    "local",
    "roaming",
    "programs",
    "bin",
    "app",
    "apps",
    "application",
    "common",
    "commonfiles",
    "startmenu",
    "desktop",
    "microsoft",
    "software",
    "current",
];

/// Windows' own, and what drivers and Windows' parts leave everywhere. Never shown.
const NEVER: [&str; 75] = [
    "licenses",
    "microsoft",
    "windows",
    "classes",
    "policies",
    "wow6432node",
    "registeredapplications",
    "clients",
    "odbc",
    "intel",
    "amd",
    "ati",
    "nvidia",
    "nvidiacorporation",
    "realtek",
    "khronos",
    "oem",
    "partner",
    "dell",
    "hp",
    "lenovo",
    "asus",
    "acer",
    "msi",
    "gigabyte",
    "packages",
    "temp",
    "tmp",
    "cache",
    "crashdumps",
    "connecteddevicesplatform",
    "comms",
    "d3dscache",
    "elevateddiagnostics",
    "history",
    "temporaryinternetfiles",
    "applicationdata",
    "programs",
    "publishers",
    "virtualstore",
    "placeholdertilelogofolder",
    "peerdistrepub",
    "commonfiles",
    "internetexplorer",
    "modifiablewindowsapps",
    "windowsapps",
    "windowsnt",
    "windowsdefender",
    "windowsdefenderadvancedthreatprotection",
    "windowsmail",
    "windowsmediaplayer",
    "windowsphotoviewer",
    "windowssidebar",
    "windowspowershell",
    "windowssecurity",
    "windowsportabledevices",
    "windowsmultimediaplatform",
    "windowskits",
    "windowssdk",
    "packagecache",
    "msbuild",
    "referenceassemblies",
    "dotnet",
    "installshieldinstallationinformation",
    "uninstallinformation",
    "regid199112commicrosoft",
    "softwaredistribution",
    "ssh",
    "usoprivate",
    "usoshared",
    "desktop",
    "documents",
    "templates",
    "startmenu",
    "defaultusertemplate",
];

pub fn never(name: &str) -> bool {
    let whole = plain(name);
    let driver = ["amd", "nvidia", "intel", "realtek"].iter().any(|d| whole.starts_with(d));
    name.starts_with('.') || name.starts_with('{') || driver || NEVER.contains(&whole.as_str())
}

/// An app that was removed here, and under which names it may have left something.
#[derive(Clone, Debug, PartialEq)]
pub struct Trace {
    pub app: String,
    /// As `plain` has them.
    names: HashSet<String>,
}

impl Trace {
    pub fn new(app: &str, publisher: &str, id: &str, folder: Option<&Path>) -> Self {
        // "Name 1.2 (x64)" is "Name" in a folder
        let first = app.split(['(', '[']).next().unwrap_or(app);
        let words = first.split_whitespace();
        let bare: Vec<&str> =
            words.take_while(|w| !w.trim_start_matches('v').starts_with(|c: char| c.is_numeric())).collect();
        let maker = publisher.split([',', '(']).next().unwrap_or(publisher);
        let maker: Vec<&str> = maker
            .split_whitespace()
            .filter(|w| {
                !["inc", "inc.", "ltd", "ltd.", "llc", "gmbh", "corp.", "corporation", "ab", "s.r.o.", "team"]
                    .contains(&w.to_lowercase().as_str())
            })
            .collect();
        let folder = folder.and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let all = [app, first, &bare.join(" "), publisher, &maker.join(" "), id, &folder].map(plain);
        let says_something = |n: &String| {
            n.chars().count() >= 3 && !COMMON.contains(&n.as_str()) && !PLACES.contains(&n.as_str()) && !never(n)
        };
        Trace { app: app.into(), names: all.into_iter().filter(says_something).collect() }
    }

    fn left(&self, name: &str) -> bool {
        self.names.contains(&plain(name))
    }
}

/// The keys in a list, with their place.
pub fn below(place: &Place) -> Vec<(String, Place)> {
    let names = hive::keys(place).unwrap_or_default();
    names.into_iter().map(|n| (n.clone(), place.join(&n))).collect()
}

/// What uninstalls something leads to a program that is there, or to Windows' own installer.
fn is_listed_rightly(key: &Place, fixed: &[PathBuf]) -> bool {
    let command = text(key, "UninstallString").or_else(|| text(key, "QuietUninstallString"));
    let Some(command) = command else { return true };
    if number(key, "WindowsInstaller") == Some(1) || command.to_ascii_lowercase().contains("msiexec") {
        return true;
    }
    let Some(program) = program_of(&command, Path::exists) else { return true };
    if !is_gone(&program, fixed) {
        return true;
    }
    // the uninstaller is gone; is the app still there?
    let folder = text(key, "InstallLocation").map(|f| PathBuf::from(f.trim_matches('"')));
    let icon = text(key, "DisplayIcon").map(|i| PathBuf::from(i.split(',').next().unwrap_or("").trim_matches('"')));
    folder.into_iter().chain(icon).any(|p| p.is_absolute() && !is_gone(&p, fixed))
}

fn listed(known: &mut Known, fixed: &[PathBuf], found: &mut Vec<Item>) {
    for list in both(UNINSTALL) {
        for (id, key) in below(&list) {
            let name = text(&key, "DisplayName");
            if is_listed_rightly(&key, fixed) {
                known.name(&id);
                for value in ["DisplayName", "Publisher"] {
                    if let Some(words) = text(&key, value) {
                        known.name(&words);
                    }
                }
                for value in ["InstallLocation", "DisplayIcon", "UninstallString"] {
                    let path = text(&key, value).and_then(|p| match value {
                        "UninstallString" => program_of(&p, Path::exists),
                        _ => Some(p.split(',').next()?.trim_matches('"').into()),
                    });
                    if let Some(path) = path.filter(|p| p.is_absolute()) {
                        known.path(&path);
                    }
                }
            } else if let Some(name) = name {
                let why = "Neither the app nor its uninstaller is there any more.".into();
                found.push(Item { kind: Kind::Listed, what: What::Key(key), name, why, sure: true, size: None });
            }
        }
    }
}

fn startup(known: &mut Known, fixed: &[PathBuf], found: &mut Vec<Item>) {
    for key in both(RUN) {
        for value in hive::values(&key).unwrap_or_default() {
            let command = hive::text_in(&value.data).map(|t| filled_in(&t));
            let Some(program) = command.and_then(|c| program_of(&c, Path::exists)) else { continue };
            if is_gone(&program, fixed) {
                let why = format!("{} is gone.", program.display());
                let what = What::Value(key.clone(), value.name.clone());
                found.push(Item { kind: Kind::Startup, what, name: value.name, why, sure: true, size: None });
            } else {
                known.path(&program);
            }
        }
    }
}

fn commands(known: &mut Known, fixed: &[PathBuf], found: &mut Vec<Item>) {
    for list in both(APP_PATHS) {
        for (name, key) in below(&list) {
            let Some(program) = text(&key, "").map(|p| PathBuf::from(p.trim_matches('"'))) else { continue };
            if !program.is_absolute() {
                continue;
            }
            if is_gone(&program, fixed) {
                let why = format!("{} is gone.", program.display());
                found.push(Item { kind: Kind::Command, what: What::Key(key), name, why, sure: true, size: None });
            } else {
                known.path(&program);
            }
        }
    }
}

/// Windows gives `%comspec%` as a file on the desktop: what stands for something begins anew.
fn real_target(told: PathBuf) -> Option<PathBuf> {
    let text = told.to_string_lossy();
    let Some(at) = text.find('%') else { return Some(told) };
    Some(PathBuf::from(filled_in(&text[at..]))).filter(|p| p.is_absolute())
}

fn shortcuts(known: &mut Known, fixed: &[PathBuf], found: &mut Vec<Item>) {
    let places = [FOLDERID_Programs, FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_PublicDesktop];
    let mut folders: Vec<(PathBuf, u32)> = places.iter().filter_map(shell::known_folder).map(|f| (f, 5)).collect();
    // nobody looks for programs in the folders on the desktop
    folders.iter_mut().skip(2).for_each(|f| f.1 = 0);
    while let Some((folder, deeper)) = folders.pop() {
        for file in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let (path, Ok(kind)) = (file.path(), file.file_type()) else { continue };
            if kind.is_dir() {
                if deeper > 0 {
                    folders.push((path, deeper - 1));
                }
                continue;
            }
            if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
                continue;
            }
            let Some(target) = shell::link_target(path.as_os_str()).and_then(real_target) else { continue };
            if is_gone(&target, fixed) {
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let why = format!("{} is gone.", target.display());
                let size = file.metadata().ok().map(|m| m.len());
                found.push(Item { kind: Kind::Shortcut, what: What::Path(path), name, why, sure: true, size });
            } else {
                known.path(&target);
                if let Some(name) = path.file_stem() {
                    known.name(&name.to_string_lossy());
                }
            }
        }
    }
}

/// Services, apps from the store and what runs now belong to something too.
fn others(known: &mut Known) {
    for (name, key) in below(&Place::new(MACHINE, "SYSTEM\\CurrentControlSet\\Services")) {
        known.name(&name);
        let program = text(&key, "ImagePath").and_then(|c| program_of(c.trim_start_matches("\\??\\"), Path::exists));
        if let Some(program) = program {
            known.path(&program);
        }
    }
    let _ = unsafe {
        windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED)
    };
    for (id, name) in shell::installed_apps(|_| true) {
        known.name(&name);
        known.name(id.split(['_', '!']).next().unwrap_or(""));
    }
    for (_, key) in below(&Place::new(MACHINE, "SOFTWARE\\Khronos")) {
        for value in hive::values(&key).unwrap_or_default() {
            known.path(Path::new(&value.name));
        }
    }
    // programs in the search path, such as those of developers
    for folder in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        known.path(&folder);
    }
}

/// The places where apps keep their folders, and what each is for.
pub fn roots() -> Vec<(PathBuf, &'static str)> {
    let roots = [
        (FOLDERID_ProgramFilesX64, "A program’s folder"),
        (FOLDERID_ProgramFilesX86, "A program’s folder"),
        (FOLDERID_UserProgramFiles, "A program’s folder"),
        (FOLDERID_RoamingAppData, "An app’s data"),
        (FOLDERID_LocalAppData, "An app’s data"),
        (FOLDERID_ProgramData, "An app’s data"),
    ];
    roots.into_iter().filter_map(|(id, words)| Some((shell::known_folder(&id)?, words))).collect()
}

struct Inside {
    size: u64,
    /// Since when nothing in it was changed.
    since: Duration,
    /// Something in it is called "save": a game's.
    saves: bool,
}

/// How large a folder is, and when something in it was changed last. None if it can't be seen completely, or if it was
/// used lately: then it doesn't matter.
fn look_into(folder: &Path, now: SystemTime, quiet: Duration) -> Option<Inside> {
    let mut saves = false;
    let (mut size, mut last) = (0, std::fs::symlink_metadata(folder).ok()?.modified().ok()?);
    let mut folders = vec![folder.to_path_buf()];
    let mut count = 0;
    while let Some(next) = folders.pop() {
        for file in std::fs::read_dir(&next).ok()? {
            let file = file.ok()?;
            let about = file.metadata().ok()?;
            count += 1;
            saves |= file.file_name().to_string_lossy().to_lowercase().contains("save");
            if count > 200_000 {
                return None;
            }
            if about.is_dir() {
                folders.push(file.path());
            } else {
                size += about.len();
                last = last.max(about.modified().ok()?);
            }
            if now.duration_since(last).unwrap_or_default() < quiet {
                return None;
            }
        }
    }
    let since = now.duration_since(last).unwrap_or_default();
    (since >= quiet).then_some(Inside { size, since, saves })
}

fn months(since: Duration) -> String {
    let months = since.as_secs() / (30 * 86400);
    if months >= 24 { format!("{} years", months / 12) } else { format!("{months} months") }
}

fn folders(known: &Known, traces: &[Trace], found: &mut Vec<Item>) {
    let now = SystemTime::now();
    let (roots, mut wanted) = (roots(), Vec::new());
    for (root, words) in &roots {
        for file in std::fs::read_dir(root).into_iter().flatten().flatten() {
            let (path, name) = (file.path(), file.file_name().to_string_lossy().into_owned());
            // links are no folders here
            let folder = file.file_type().is_ok_and(|t| t.is_dir());
            if folder && !never(&name) && !known.has(&name) && !known.uses(&path) {
                wanted.push((path, name, *words));
            }
        }
    }
    // several at a time: most of the work is waiting for the disk
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                while let Some((path, name, words)) =
                    wanted.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    // what was just removed was used until just now
                    let trace = traces.iter().find(|t| t.left(name));
                    let quiet = if trace.is_some() { Duration::ZERO } else { QUIET };
                    let Some(Inside { size, since, saves }) = look_into(path, now, quiet) else { continue };
                    let since = months(since);
                    let careful = if saves { "There may be saved games in it! " } else { "" };
                    let why = match trace {
                        Some(trace) => format!("{careful}{words}. {} was removed.", trace.app),
                        None => format!(
                            "{careful}{words}. No installed app has this name, and nothing in it changed for {since}."
                        ),
                    };
                    let (what, name) = (What::Path(path.clone()), name.clone());
                    done.lock().unwrap().push(Item {
                        kind: if trace.is_some() { Kind::Fresh } else { Kind::Folder },
                        what,
                        name,
                        why,
                        sure: false,
                        size: Some(size),
                    });
                }
            });
        }
    });
    found.extend(done.into_inner().unwrap());
}

/// When a key or one of those in it was changed last. Three steps down say enough.
fn last_change(place: &Place, deeper: u32) -> Option<u64> {
    let mut last = hive::changed(place)?;
    if deeper > 0 {
        for (_, key) in below(place) {
            last = last.max(last_change(&key, deeper - 1)?);
        }
    }
    Some(last)
}

fn settings(known: &Known, traces: &[Trace], found: &mut Vec<Item>) {
    let now = shell::now();
    for list in both("Software\\") {
        for (name, key) in below(&list) {
            if never(&name) || known.has(&name) {
                continue;
            }
            // a folder of someone who made several apps: is one of them there?
            if below(&key).iter().any(|(n, _)| !never(n) && known.has(n)) {
                continue;
            }
            if let Some(trace) = traces.iter().find(|t| t.left(&name)) {
                let why = format!("Settings. {} was removed.", trace.app);
                found.push(Item { kind: Kind::Fresh, what: What::Key(key), name, why, sure: false, size: None });
                continue;
            }
            let Some(since) = last_change(&key, 3).map(|t| Duration::from_secs(now.saturating_sub(t) / TICKS)) else {
                continue;
            };
            if since < QUIET {
                continue;
            }
            let why = format!("No installed app has this name, and nothing in it changed for {}.", months(since));
            found.push(Item { kind: Kind::Settings, what: What::Key(key), name, why, sure: false, size: None });
        }
    }
}

/// Looks everywhere. Takes a second or a few, most of it for the folders. `traces`: what was removed just now.
pub fn scan(traces: &[Trace]) -> Vec<Item> {
    let (mut known, mut found, fixed) = (Known::default(), Vec::new(), fixed_disks());
    others(&mut known);
    listed(&mut known, &fixed, &mut found);
    startup(&mut known, &fixed, &mut found);
    commands(&mut known, &fixed, &mut found);
    shortcuts(&mut known, &fixed, &mut found);
    folders(&known, traces, &mut found);
    settings(&known, traces, &mut found);
    found.sort_by_cached_key(|i| (i.kind, std::cmp::Reverse(i.size), i.name.to_lowercase(), i.place()));
    // HKCU\Software and HKLM\Software are the same for some programs
    found.dedup_by(|a, b| a.what == b.what);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs() {
        let nothing = |_: &Path| false;
        let spaces = |p: &Path| p == Path::new("C:\\Program Files\\A b\\c.exe");
        let is = |command, there: &dyn Fn(&Path) -> bool, wanted: Option<&str>| {
            assert_eq!(program_of(command, there), wanted.map(PathBuf::from), "{command}");
        };
        is("\"C:\\a b\\c.exe\" /x \"y\"", &nothing, Some("C:\\a b\\c.exe"));
        is("C:\\Program Files\\A b\\c.exe /uninstall", &spaces, Some("C:\\Program Files\\A b\\c.exe"));
        is("C:\\Program Files\\A b\\c.EXE /uninstall", &nothing, Some("C:\\Program Files\\A b\\c.EXE"));
        // without a path it is one of Windows' own, or can't be told
        is("rundll32.exe x.dll,Run", &nothing, None);
        is("", &nothing, None);
        is("\"", &nothing, None);
    }

    #[test]
    fn what_is_known() {
        let mut known = Known::default();
        known.name("Mozilla Firefox (x64 en-US)");
        known.name("7-Zip 24.08 (x64)");
        known.path(Path::new("D:\\Tools\\Some Vendor\\Thing\\thing64.exe"));
        for name in ["Mozilla", "firefox", "FirefoxProfiles", "7-Zip", "Some Vendor", "Thing", "ab"] {
            assert!(known.has(name), "{name}");
        }
        for name in ["OldGame", "Winamp", "Program Files"] {
            assert!(!known.has(name), "{name}");
        }
        assert!(known.uses(Path::new("d:\\tools\\some vendor")) && !known.uses(Path::new("D:\\Tools\\Some")));
        assert!(never("Microsoft") && never("NVIDIA Corporation") && never(".cargo") && !never("Winamp"));
    }

    #[test]
    fn what_an_app_may_have_left() {
        let folder = Path::new("C:\\Program Files\\OBS");
        let trace = Trace::new("Obsolete Player 30.1 (64-bit)", "Example Makers, Inc.", "{1-2}", Some(folder));
        for name in ["Obsolete Player", "obsolete-player", "Example Makers", "OBS"] {
            assert!(trace.left(name), "{name}: {trace:?}");
        }
        for name in ["Obsolete", "Example", "Player", "Other"] {
            assert!(!trace.left(name), "{name}");
        }
        // names that say nothing find nothing
        let trace = Trace::new("Game Launcher", "Microsoft Corporation", "Setup", Some(Path::new("C:\\Program Files")));
        for name in ["Microsoft", "Launcher", "Program Files", "Setup"] {
            assert!(!trace.left(name), "{name}");
        }
    }

    #[test]
    fn gone_or_only_away() {
        let here = std::env::current_exe().unwrap();
        let disk: PathBuf = here.components().take(2).collect();
        let fixed = [disk];
        assert!(!is_gone(&here, &fixed));
        assert!(is_gone(&here.with_file_name("nobody made this.exe"), &fixed));
        // a disk that isn't there now
        assert!(!is_gone(Path::new("Q:\\x.exe"), &fixed) && !is_gone(Path::new("\\\\nas\\x\\y.exe"), &fixed));
    }

    #[test]
    fn where_shortcuts_lead() {
        let there = |told: &str| real_target(told.into());
        let root = PathBuf::from(std::env::var("SystemRoot").unwrap());
        assert_eq!(there("C:\\Users\\a\\Desktop\\%SystemRoot%\\x.exe"), Some(root.join("x.exe")));
        assert_eq!(there("C:\\Users\\a\\Desktop\\%nobody%\\x.exe"), None);
        assert_eq!(there("C:\\a\\b.exe"), Some("C:\\a\\b.exe".into()));
    }

    #[test]
    fn filled() {
        let root = std::env::var("SystemRoot").unwrap();
        assert_eq!(filled_in("%SystemRoot%\\x"), format!("{root}\\x"));
        assert_eq!(filled_in("100% of %nobody% %"), "100% of %nobody% %");
    }
}
