//! The apps that stay on the bar when they are closed. The first ones are those of Windows' own taskbar; from then on
//! the two lists have nothing to do with each other.

use std::path::Path;

use fast_common::registry;
use fast_common::shell;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::UI::Shell::*;
use windows::core::{HSTRING, Interface};

use crate::KEY;
use crate::watch::Program;

const VALUE: &str = "Pinned";
/// How Windows names an app that is no plain program.
pub const APPS: &str = "shell:AppsFolder\\";

#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    /// What is opened: a program, a shortcut, or an app by its name.
    pub place: String,
    pub name: String,
    program: Program,
}

/// What something is called, for people. Needs COM.
pub fn name_of(place: &str) -> String {
    let path = Path::new(place);
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    unsafe {
        let item: Option<IShellItem2> = SHCreateItemFromParsingName(&HSTRING::from(place), None).ok();
        let Some(item) = item else { return stem };
        // a program knows its own name better than its file does
        let told = item.GetString(&windows::Win32::Storage::EnhancedStorage::PKEY_FileDescription).ok();
        let is_program = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
        let told = told.map(|t| shell::take_text(t).to_string_lossy().trim().to_string());
        if let Some(told) = told.filter(|t| is_program && !t.is_empty()) {
            return told;
        }
        if place.starts_with(APPS)
            && let Ok(name) = item.cast::<IShellItem>().and_then(|i| i.GetDisplayName(SIGDN_NORMALDISPLAY))
        {
            return shell::take_text(name).to_string_lossy().into_owned();
        }
    }
    stem
}

impl Pin {
    /// None if it is gone. Needs COM.
    fn new(place: &str) -> Option<Self> {
        let program = if let Some(id) = place.strip_prefix(APPS) {
            Program { id: Some(id.into()), path: String::new() }
        } else {
            Path::new(place).exists().then_some(())?;
            let link = place.to_lowercase().ends_with(".lnk");
            let path = if link { shell::link_target(place.as_ref()).unwrap_or_default() } else { place.into() };
            Program { id: if link { id_of(place) } else { None }, path: path.to_string_lossy().into_owned() }
        };
        Some(Pin { place: place.into(), name: name_of(place), program })
    }

    /// Is this what a window belongs to?
    pub fn is(&self, other: &Program) -> bool {
        match (&self.program.id, &other.id) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => !self.program.path.is_empty() && self.program.path.eq_ignore_ascii_case(&other.path),
        }
    }
}

fn id_of(link: &str) -> Option<String> {
    unsafe {
        let item: IShellItem2 = SHCreateItemFromParsingName(&HSTRING::from(link), None).ok()?;
        let id = shell::take_text(item.GetString(&PKEY_AppUserModel_ID).ok()?).to_string_lossy().into_owned();
        Some(id).filter(|i| !i.is_empty())
    }
}

/// How to start another one of a program that runs.
pub fn place_of(program: &Program) -> String {
    match &program.id {
        // only apps in a package can always be opened by their name
        Some(id) if id.contains('!') => format!("{APPS}{id}"),
        _ => program.path.clone(),
    }
}

/// Needs COM, and looks at the disk.
pub fn load() -> Vec<Pin> {
    let kept = registry::read_text(KEY, VALUE);
    let places: Vec<String> = match &kept {
        Some(kept) => kept.lines().map(String::from).collect(),
        None => of_windows(),
    };
    let pins: Vec<Pin> = places.iter().filter_map(|p| Pin::new(p)).collect();
    if kept.is_none() {
        save(&pins);
    }
    pins
}

pub fn save(pins: &[Pin]) {
    registry::write_text(KEY, VALUE, &pins.iter().map(|p| p.place.as_str()).collect::<Vec<_>>().join("\n"));
}

pub fn add(program: &Program) {
    let mut pins = load();
    if !pins.iter().any(|p| p.is(program)) {
        pins.extend(Pin::new(&place_of(program)));
        save(&pins);
    }
}

/// The ones of Windows' own taskbar, in the order of their names: the real one is a secret of Windows.
fn of_windows() -> Vec<String> {
    let Some(folder) = shell::known_folder(&FOLDERID_UserPinned) else { return Vec::new() };
    let mut found = Vec::new();
    for file in std::fs::read_dir(folder.join("TaskBar")).into_iter().flatten().flatten() {
        let path = file.path();
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
            found.push(path.to_string_lossy().into_owned());
        }
    }
    found.sort_by_key(|p| p.to_lowercase());
    found
}
