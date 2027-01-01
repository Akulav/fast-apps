//! Microsoft Edge and OneDrive, removed completely. Their own uninstallers run first. Outside of Europe Edge's refuses
//! unless it is told that it may, which is what Europe's Digital Markets Act made Microsoft build. What they leave behind
//! goes afterwards: folders to the recycle bin, keys into a file that "Put back" reads.
//!
//! Only what the lists in here name is touched. Never the files the user keeps in OneDrive, and never WebView2 or its
//! updater, which other apps draw their windows with.

use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use fast_common::hive::{self, MACHINE, Place, USER};
use fast_common::shell;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::*;

use crate::scan::{Item, Kind, What};
use crate::{clean, store};

pub const GROUP: &str = "Built deep into Windows";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Edge,
    OneDrive,
}

pub const ALL: [Program; 2] = [Program::Edge, Program::OneDrive];

/// The package with which Edge stands among the apps from the store.
const PACKAGE: &str = "Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe";

const MS: &str = "SOFTWARE\\Microsoft";
const OLD: &str = "SOFTWARE\\WOW6432Node\\Microsoft";

impl Program {
    /// What stands for it in an order and among what was removed.
    pub fn id(self) -> &'static str {
        match self {
            Program::Edge => "edge",
            Program::OneDrive => "onedrive",
        }
    }

    pub fn find(id: &str) -> Option<Program> {
        ALL.into_iter().find(|p| p.id() == id)
    }

    pub fn name(self) -> &'static str {
        match self {
            Program::Edge => "Microsoft Edge",
            Program::OneDrive => "OneDrive",
        }
    }

    /// Where it can be had again.
    pub fn page(self) -> &'static str {
        match self {
            Program::Edge => "https://www.microsoft.com/edge/download",
            Program::OneDrive => "https://www.microsoft.com/microsoft-365/onedrive/download",
        }
    }
}

/// Where everything is. In tests these are folders made for them.
#[derive(Clone, Debug)]
struct Places {
    programs: PathBuf,
    programs_old: PathBuf,
    data: PathBuf,
    local: PathBuf,
    roaming: PathBuf,
    /// Where shortcuts are: for everyone, and for this user.
    links: [Vec<PathBuf>; 2],
}

impl Places {
    fn real() -> Option<Places> {
        // from Windows itself: variables can be changed by any program, and some of this runs with an administrator's rights
        let folder = |id| shell::known_folder(id);
        let roaming = folder(&FOLDERID_RoamingAppData)?;
        let quick = roaming.join("Microsoft\\Internet Explorer\\Quick Launch");
        let known = |all: [&'static windows::core::GUID; 2]| all.into_iter().filter_map(shell::known_folder);
        let own = known([&FOLDERID_Programs, &FOLDERID_Desktop]);
        Some(Places {
            programs: folder(&FOLDERID_ProgramFilesX64)?,
            programs_old: folder(&FOLDERID_ProgramFilesX86)?,
            data: folder(&FOLDERID_ProgramData)?,
            local: folder(&FOLDERID_LocalAppData)?,
            links: [
                known([&FOLDERID_CommonPrograms, &FOLDERID_PublicDesktop]).collect(),
                own.chain([quick.join("User Pinned\\TaskBar"), quick]).collect(),
            ],
            roaming,
        })
    }

    fn edge(&self) -> PathBuf {
        self.programs_old.join("Microsoft\\Edge")
    }

    /// The program itself, if it is there.
    fn program(&self, program: Program) -> Option<PathBuf> {
        let places = match program {
            Program::Edge => vec![self.edge().join("Application\\msedge.exe")],
            Program::OneDrive => vec![
                self.local.join("Microsoft\\OneDrive\\OneDrive.exe"),
                self.programs.join("Microsoft OneDrive\\OneDrive.exe"),
                self.programs_old.join("Microsoft OneDrive\\OneDrive.exe"),
            ],
        };
        places.into_iter().find(|p| p.is_file())
    }

    /// WebView2 and Edge share the updater and a folder with the program's parts.
    fn webview(&self) -> bool {
        self.programs_old.join("Microsoft\\EdgeWebView\\Application").is_dir()
    }

    /// Everything one of them leaves behind in folders. The first list needs an administrator.
    fn folders(&self, program: Program) -> [Vec<PathBuf>; 2] {
        let ms = |folder: &Path, name: &str| folder.join("Microsoft").join(name);
        let (mut all, mut own, link) = match program {
            Program::Edge => {
                let mut all = vec![self.edge()];
                let mut own = vec![ms(&self.local, "Edge"), ms(&self.roaming, "Edge")];
                if !self.webview() {
                    all.extend(["EdgeCore", "EdgeUpdate"].map(|n| ms(&self.programs_old, n)));
                    all.push(ms(&self.data, "EdgeUpdate"));
                    own.push(ms(&self.local, "EdgeUpdate"));
                }
                (all, own, "Microsoft Edge.lnk")
            }
            Program::OneDrive => (
                vec![
                    self.programs.join("Microsoft OneDrive"),
                    self.programs_old.join("Microsoft OneDrive"),
                    self.data.join("Microsoft OneDrive"),
                ],
                // not %USERPROFILE%\OneDrive: those are the user's own files
                vec![ms(&self.local, "OneDrive"), self.local.join("OneDrive")],
                "OneDrive.lnk",
            ),
        };
        for (folders, list) in self.links.iter().zip([&mut all, &mut own]) {
            list.extend(folders.iter().map(|f| f.join(link)));
        }
        [all, own]
    }
}

/// What they leave in the registry: a whole key, or a value in one.
fn keys(program: Program, webview: bool) -> Vec<What> {
    let key = |root, path: String| What::Key(Place::new(root, &path));
    let value = |root, path: String, name: &str| What::Value(Place::new(root, &path), name.into());
    let run = format!("{MS}\\Windows\\CurrentVersion\\Run");
    let mut all = Vec::new();
    match program {
        Program::Edge => {
            all.push(key(USER, format!("{MS}\\Edge")));
            for ms in [MS, OLD] {
                all.push(key(MACHINE, format!("{ms}\\Edge")));
                all.push(key(MACHINE, format!("{ms}\\Windows\\CurrentVersion\\Uninstall\\Microsoft Edge")));
                all.push(key(MACHINE, format!("{ms}\\Windows\\CurrentVersion\\App Paths\\msedge.exe")));
                let setup = "Active Setup\\Installed Components\\{9459C573-B17A-45AE-9F64-1857B5D58CEE}";
                all.push(key(MACHINE, format!("{ms}\\{setup}")));
                if !webview {
                    all.push(key(MACHINE, format!("{ms}\\EdgeUpdate")));
                    all.push(key(MACHINE, format!("{ms}\\Windows\\CurrentVersion\\Uninstall\\Microsoft Edge Update")));
                }
            }
            if !webview {
                all.push(key(USER, format!("{MS}\\EdgeUpdate")));
            }
            for class in ["MSEdgeHTM", "MSEdgeMHT", "MSEdgePDF"] {
                all.push(key(MACHINE, format!("SOFTWARE\\Classes\\{class}")));
                all.push(key(USER, format!("SOFTWARE\\Classes\\{class}")));
            }
            for root in [USER, MACHINE] {
                all.push(key(root, "SOFTWARE\\Clients\\StartMenuInternet\\Microsoft Edge".into()));
                all.push(value(root, "SOFTWARE\\RegisteredApplications".into(), "Microsoft Edge"));
            }
            // "MicrosoftEdgeAutoLaunch_" and a number of its own
            let started = hive::values(&Place::new(USER, &run)).unwrap_or_default();
            let started = started.into_iter().filter(|v| v.name.starts_with("MicrosoftEdgeAutoLaunch_"));
            all.extend(started.map(|v| value(USER, run.clone(), &v.name)));
        }
        Program::OneDrive => {
            const SHOWN: &str = "{018D5C66-4533-4307-9B53-224DE2ED1FE6}";
            for (root, ms) in [(USER, MS), (MACHINE, MS), (MACHINE, OLD)] {
                all.push(key(root, format!("{ms}\\OneDrive")));
                all.push(key(root, format!("{ms}\\Windows\\CurrentVersion\\Uninstall\\OneDriveSetup.exe")));
                all.push(value(root, format!("{ms}\\Windows\\CurrentVersion\\Run"), "OneDrive"));
                all.push(value(root, format!("{ms}\\Windows\\CurrentVersion\\Run"), "OneDriveSetup"));
            }
            // its place at the left in Explorer
            all.push(key(USER, format!("SOFTWARE\\Classes\\CLSID\\{SHOWN}")));
            all.push(key(USER, format!("SOFTWARE\\Classes\\WOW6432Node\\CLSID\\{SHOWN}")));
            all.push(key(USER, format!("{MS}\\Windows\\CurrentVersion\\Explorer\\Desktop\\NameSpace\\{SHOWN}")));
            for name in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
                all.push(value(USER, "Environment".into(), name));
            }
        }
    }
    all
}

fn is_there(what: &What) -> bool {
    match what {
        // a link belongs to whoever made it
        What::Path(path) => std::fs::symlink_metadata(path).is_ok_and(|m| !m.is_symlink()),
        What::Key(place) => hive::exists(place) && !hive::leads_away(place),
        What::Value(place, name) => hive::value(place, name).is_some(),
    }
}

/// What is there of it now. True: for everyone on this PC, which needs an administrator.
fn remains(program: Program, places: &Places) -> [Vec<Item>; 2] {
    let [all, own] = places.folders(program).map(|f| f.into_iter().map(What::Path).collect::<Vec<_>>());
    let (machine, user): (Vec<What>, Vec<What>) = keys(program, places.webview())
        .into_iter()
        .partition(|k| matches!(k, What::Key(p) | What::Value(p, _) if p.root == MACHINE));
    let item = |what: What| {
        let kind = if matches!(what, What::Path(_)) { Kind::Folder } else { Kind::Settings };
        let name = match &what {
            What::Path(path) => path.display().to_string(),
            What::Key(place) => place.to_string(),
            What::Value(place, name) => format!("{place}\\{name}"),
        };
        Item { kind, what, name, why: String::new(), sure: true, size: None }
    };
    let there = |all: Vec<What>| all.into_iter().filter(is_there).map(item).collect();
    [there([all, machine].concat()), there([own, user].concat())]
}

fn size_of(path: &Path) -> u64 {
    let Ok(about) = std::fs::symlink_metadata(path) else { return 0 };
    if !about.is_dir() || about.is_symlink() {
        return about.len();
    }
    std::fs::read_dir(path).into_iter().flatten().flatten().map(|f| size_of(&f.path())).sum()
}

// ---- the files in OneDrive ----

/// The folders in which OneDrive keeps the user's files.
fn user_folders() -> Vec<PathBuf> {
    let accounts = Place::new(USER, &format!("{MS}\\OneDrive\\Accounts"));
    let names = hive::keys(&accounts).unwrap_or_default();
    let folder = |name: String| hive::text_in(&hive::value(&accounts.join(&name), "UserFolder")?.data);
    let mut all: Vec<PathBuf> =
        names.into_iter().filter_map(folder).filter(|f| !f.is_empty()).map(PathBuf::from).collect();
    all.sort();
    all.dedup();
    all
}

/// Is this only the name of a file whose content is still at Microsoft's? Without OneDrive nothing can fetch it.
fn only_online(attributes: u32) -> bool {
    const OFFLINE: u32 = 0x1000;
    const ON_OPEN: u32 = 0x4_0000;
    const ON_READING: u32 = 0x40_0000;
    attributes & (OFFLINE | ON_OPEN | ON_READING) != 0
}

/// How many files are only online. An error if a folder can't be looked into: then nobody knows.
fn count_online(folder: &Path) -> std::io::Result<u64> {
    let mut count = 0;
    for file in std::fs::read_dir(folder)? {
        let file = file?;
        let about = file.metadata()?;
        if only_online(about.file_attributes()) {
            count += 1;
        } else if about.is_dir() {
            count += count_online(&file.path())?;
        }
    }
    Ok(count)
}

/// Why it must stay for now.
fn obstacle(program: Program) -> Option<String> {
    if program == Program::Edge {
        return None;
    }
    let mut count = 0;
    for folder in user_folders() {
        match count_online(&folder) {
            Ok(more) => count += more,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Some(format!("{} can’t be looked through.", folder.display())),
        }
    }
    let many = match count {
        0 => return None,
        1 => "1 file or folder of yours is".into(),
        n => format!("{} files or folders of yours are", fast_common::text::count(n)),
    };
    Some(format!("{many} only online. In Explorer, choose “Always keep on this device” first."))
}

// ---- what the window shows ----

/// What there is of one of them.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub program: Program,
    pub installed: bool,
    /// How much is left if it isn't installed.
    pub count: usize,
    pub size: u64,
    pub obstacle: Option<String>,
}

impl Found {
    pub fn words(&self) -> String {
        if let Some(obstacle) = self.obstacle.as_ref().filter(|_| self.installed) {
            return obstacle.clone();
        }
        match (self.installed, self.program) {
            (false, _) => {
                format!("It is gone, but {} of it stayed.", fast_common::text::plural(self.count as u64, "thing"))
            }
            (true, Program::Edge) => {
                "Goes with its bookmarks and passwords. Other apps can still show web pages.".into()
            }
            (true, Program::OneDrive) => "Your files stay in their folder, but are no longer synchronized.".into(),
        }
    }
}

pub fn list() -> Vec<Found> {
    let Some(places) = Places::real() else { return Vec::new() };
    let look = |program: Program| {
        let installed = places.program(program).is_some();
        let remains = remains(program, &places).concat();
        let package = program == Program::Edge && store::package(PACKAGE).is_some();
        let count = remains.len() + package as usize;
        let paths = remains.iter().filter_map(|i| if let What::Path(p) = &i.what { Some(size_of(p)) } else { None });
        let (size, obstacle) = (paths.sum(), if installed { obstacle(program) } else { None });
        (installed || count > 0).then_some(Found { program, installed, count, size, obstacle })
    };
    ALL.into_iter().filter_map(look).collect()
}

// ---- removing ----

/// Starts a program without a window and waits for it. False if it didn't end in time; it goes on then.
fn run(program: &Path, arguments: &str, longest: Duration) -> bool {
    const NO_WINDOW: u32 = 0x0800_0000;
    let Ok(mut child) = Command::new(program).raw_arg(arguments).creation_flags(NO_WINDOW).spawn() else { return true };
    let begun = Instant::now();
    while begun.elapsed() < longest {
        if !matches!(child.try_wait(), Ok(None)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// The newest of the folders that are named like a version.
fn newest(folder: &Path) -> Option<PathBuf> {
    let number = |path: &PathBuf| -> Option<Vec<u32>> {
        path.file_name()?.to_str()?.split('.').map(|n| n.parse().ok()).collect::<Option<Vec<u32>>>()
    };
    let all = std::fs::read_dir(folder).ok()?.flatten().filter(|f| f.file_type().is_ok_and(|t| t.is_dir()));
    all.map(|f| f.path()).filter(|p| number(p).is_some()).max_by_key(number)
}

const LONG: Duration = Duration::from_secs(180);

/// Edge's own uninstaller. Only with an administrator's rights.
fn uninstall_edge(places: &Places) {
    let Some(setup) = newest(&places.edge().join("Application")).map(|v| v.join("Installer\\setup.exe")) else {
        return;
    };
    if !setup.is_file() {
        return;
    }
    // Edge looks here if it may go. What isn't there yet is taken away again.
    let may = Place::new(MACHINE, &format!("{OLD}\\EdgeUpdateDev"));
    let (new_key, new_value) = (!hive::exists(&may), hive::value(&may, "AllowUninstall").is_none());
    if new_key {
        let _ = hive::create(&may);
    }
    if new_value {
        let _ = hive::set(&may, &hive::Value { name: "AllowUninstall".into(), kind: 1, data: hive::text_data("") });
    }
    run(&setup, "--uninstall --msedge --channel=stable --system-level --verbose-logging --force-uninstall", LONG);
    if new_value {
        let _ = hive::delete_value(&may, "AllowUninstall");
    }
    if new_key {
        let _ = hive::delete_key(&may);
    }
    if !places.webview() {
        let updater = places.programs_old.join("Microsoft\\EdgeUpdate\\MicrosoftEdgeUpdate.exe");
        if updater.is_file() {
            run(&updater, "/uninstall", LONG);
        }
    }
}

fn uninstall_onedrive(program: &Path, everyone: bool) {
    run(program, "/shutdown", Duration::from_secs(20));
    let setup = program.parent().and_then(newest).map(|v| v.join("OneDriveSetup.exe")).filter(|s| s.is_file());
    if let Some(setup) = setup {
        run(&setup, if everyone { "/uninstall /allusers" } else { "/uninstall" }, LONG);
    }
}

/// Takes away what is in one of the two lists.
fn take(window: isize, items: &[Item]) {
    clean::take(&items.iter().collect::<Vec<_>>(), &mut clean::Done::default());
    let paths = items.iter().filter_map(|i| if let What::Path(p) = &i.what { Some(p.clone()) } else { None });
    let paths: Vec<PathBuf> = paths.collect();
    if !paths.is_empty() {
        shell::recycle(HWND(window as _), &paths);
    }
}

/// The part for an administrator: what belongs to everyone on this PC. It is told nothing but a name.
pub fn obey(id: &str) -> i32 {
    let (Some(program), Some(places)) = (Program::find(id), Places::real()) else { return 1 };
    match (program, places.program(program)) {
        (Program::Edge, Some(_)) => uninstall_edge(&places),
        // never run anything from a folder that programs without rights can write to
        (Program::OneDrive, Some(path)) if !path.starts_with(&places.local) => uninstall_onedrive(&path, true),
        _ => {}
    }
    let [all, _] = remains(program, &places);
    take(0, &all);
    0
}

/// Removes it with everything it left. What is in the registry is written down first: if that fails, nothing happens.
pub fn remove(window: isize, program: Program) -> Result<(), String> {
    let places = Places::real().ok_or("Windows doesn’t tell where programs are.")?;
    let path = places.program(program);
    if path.is_some()
        && let Some(why) = obstacle(program)
    {
        return Err(why);
    }
    let own = path.as_ref().is_some_and(|p| p.starts_with(&places.local));
    if own && shell::elevated() {
        return Err(
            "Open Fast Debloat without an administrator’s rights for this: it is installed only for you.".into()
        );
    }
    let [all, mine] = remains(program, &places);
    clean::keep(&[&all[..], &mine[..]].concat())?;
    if let (true, Some(path)) = (own, &path) {
        uninstall_onedrive(path, false);
    }
    if !all.is_empty() || (path.is_some() && !own) {
        if shell::elevated() {
            obey(program.id());
        } else {
            let here = std::env::current_exe().map_err(|e| e.to_string())?;
            if shell::run_elevated(&here, &format!("--remove {}", program.id())).is_none() {
                return Err("It needs an administrator, and Windows got no permission.".into());
            }
        }
    }
    // what belongs to everyone goes first: if it stays, so do its settings
    if places.program(program).is_some() && !own {
        return Err("It is still there. Close all of its windows and try again.".into());
    }
    if program == Program::Edge {
        store::remove_package(PACKAGE)?;
    }
    let [_, mine] = remains(program, &places);
    take(window, &mine);
    let [all, mine] = remains(program, &places);
    if path.is_some() && places.program(program).is_none() {
        store::write_down(program.id(), program.name());
    }
    match &[all, mine].concat()[..] {
        [] => Ok(()),
        [one, ..] => Err(format!("{} is still there: a program may be using it.", one.name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(name: &str) -> (PathBuf, Places) {
        let top = std::env::temp_dir().join(format!("fast-debloat-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let folder = |name: &str| {
            let folder = top.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            folder
        };
        let places = Places {
            programs: folder("Program Files"),
            programs_old: folder("Program Files (x86)"),
            data: folder("ProgramData"),
            local: folder("Local"),
            roaming: folder("Roaming"),
            links: [vec![folder("All")], vec![folder("Own")]],
        };
        (top, places)
    }

    fn make(file: &Path) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"12345").unwrap();
    }

    /// Whatever is in the lists is theirs by its name: never a folder or a key others use too.
    #[test]
    fn only_what_is_theirs() {
        let (top, places) = places("names");
        for program in ALL {
            let word = program.id();
            for path in places.folders(program).concat() {
                let name = path.file_name().unwrap().to_string_lossy().to_lowercase();
                assert!(name.contains(word) && path.starts_with(&top), "{}", path.display());
            }
            for what in keys(program, false) {
                let (place, last) = match &what {
                    What::Key(place) => (place, place.name().to_lowercase()),
                    What::Value(place, name) => (place, name.to_lowercase()),
                    What::Path(_) => unreachable!(),
                };
                assert!(last.contains(word) || last.len() == 38 && last.starts_with('{'), "{place} {last}");
                assert!(!place.to_string().contains("Policies") && !last.contains("webview"));
            }
        }
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn webview_keeps_its_updater() {
        let (top, places) = places("webview");
        let ms = places.programs_old.join("Microsoft");
        for part in ["Edge", "EdgeCore", "EdgeUpdate", "EdgeWebView\\Application"] {
            make(&ms.join(part).join("a.dll"));
        }
        make(&places.local.join("Microsoft\\Edge\\User Data\\Bookmarks"));
        make(&places.links[1][0].join("Microsoft Edge.lnk"));
        let names = |places: &Places| {
            let all = places.folders(Program::Edge).concat().into_iter().filter(|p| p.exists());
            all.map(|p| p.strip_prefix(&top).unwrap().display().to_string()).collect::<Vec<_>>()
        };
        let own = ["Local\\Microsoft\\Edge", "Own\\Microsoft Edge.lnk"];
        assert_eq!(names(&places), [&["Program Files (x86)\\Microsoft\\Edge"], &own[..]].concat());
        assert!(!keys(Program::Edge, true).iter().any(|k| matches!(k, What::Key(p) if p.path.contains("EdgeUpdate"))));
        std::fs::remove_dir_all(ms.join("EdgeWebView")).unwrap();
        assert_eq!(names(&places).len(), 5);
        assert!(!places.folders(Program::Edge).concat().iter().any(|p| p.ends_with("EdgeWebView")));
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn finds_the_program() {
        let (top, places) = places("program");
        assert_eq!(places.program(Program::OneDrive), None);
        let own = places.local.join("Microsoft\\OneDrive\\OneDrive.exe");
        make(&own);
        assert_eq!(places.program(Program::OneDrive), Some(own));
        let versions = places.edge().join("Application");
        for version in ["9.0.1.2", "158.0.1.2", "158.0.10.2", "SetupMetrics"] {
            std::fs::create_dir_all(versions.join(version)).unwrap();
        }
        assert_eq!(newest(&versions), Some(versions.join("158.0.10.2")));
        assert_eq!(places.program(Program::Edge), None);
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn files_that_are_only_online() {
        assert!(only_online(0x40_0000 | 0x20) && only_online(0x1000) && only_online(0x4_0000 | 0x10));
        // kept on this PC, also with the mark that it always should be
        assert!(!only_online(0x20) && !only_online(0x10) && !only_online(0x8_0000 | 0x20));
        let (top, places) = places("online");
        make(&places.local.join("a\\b.txt"));
        assert_eq!(count_online(&top).unwrap(), 0);
        assert!(count_online(&top.join("not there")).is_err());
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn orders() {
        assert_eq!(obey("something else"), 1);
        assert_eq!(obey(""), 1);
        assert!(ALL.iter().all(|p| Program::find(p.id()) == Some(*p)));
    }
}
