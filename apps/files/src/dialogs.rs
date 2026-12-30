//! The windows in which other programs ask for a file: Fast Files in their place.
//!
//! Nothing is put into other programs. A small part of Fast Files stays in the background (`--dialogs`) and notices when
//! one of Windows' windows opens. It makes that one invisible and opens Fast Files (`--pick`), which writes what was
//! chosen into it and presses its button, as the user would. So the program that asked gets its answer from Windows,
//! with all of Windows' own checks. If anything is not as expected, Windows' window simply becomes visible again.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use fast_common::resident::DIALOGS;
use fast_common::{registry, update};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, Result, w};

use crate::settings::{KEY, PICK_KEY};

pub fn wanted() -> bool {
    registry::read_flag(KEY, "Dialogs", true)
}

pub fn set_wanted(on: bool) {
    registry::write_number(KEY, "Dialogs", on as u32);
    if on {
        DIALOGS.start_with_windows();
        DIALOGS.start();
    } else {
        DIALOGS.quit();
    }
}

/// Starts it if it should run. A copy that isn't installed only does it when asked.
pub fn look_after() {
    if wanted() && update::installed_in().is_some() {
        DIALOGS.start_with_windows();
        DIALOGS.start();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Open,
    Save,
    Folder,
}

/// "Pictures (*.png;*.jpg)" and what is in the brackets. No patterns: everything.
#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    pub name: String,
    pub patterns: Vec<String>,
}

impl Filter {
    fn parse(name: &str) -> Filter {
        let inner = name.rsplit_once('(').and_then(|(_, rest)| rest.split_once(')')).map_or("", |r| r.0);
        let patterns: Vec<String> =
            inner.split([';', ',']).map(|p| p.trim().to_lowercase()).filter(|p| p.contains('*')).collect();
        let all = patterns.iter().any(|p| p == "*.*" || p == "*");
        Filter { name: name.to_string(), patterns: if all { Vec::new() } else { patterns } }
    }

    /// The ending a file of this kind gets.
    fn ending(&self) -> Option<&str> {
        self.patterns.first()?.strip_prefix("*.").filter(|e| !e.contains(['*', '?']))
    }

    pub fn fits(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        let fits = |p: &String| match p.split_once('*') {
            Some((before, after)) if !after.contains('*') => {
                name.len() >= before.len() + after.len() && name.starts_with(before) && name.ends_with(after)
            }
            _ => true, // something rare: better one too many
        };
        self.patterns.is_empty() || self.patterns.iter().any(fits)
    }
}

/// The name of a file when another type is chosen for it: "a.txt" becomes "a.md", but "version 1.2" stays.
pub fn renamed(name: &str, from: Option<&Filter>, to: &Filter) -> Option<String> {
    let ending = to.ending()?;
    let (stem, old) = name.rsplit_once('.')?;
    let known = from.is_some_and(|f| f.patterns.iter().any(|p| p[..].strip_prefix("*.") == Some(&old.to_lowercase())));
    (known && !to.fits(name)).then(|| format!("{stem}.{ending}"))
}

/// What one of Windows' windows asks for, and the parts of it that are needed to answer.
#[derive(Clone, Debug)]
pub struct Asked {
    dialog: isize,
    pub kind: Kind,
    /// What is written above it, and on its button.
    pub title: String,
    pub button: String,
    /// Where it starts, if it says so.
    pub folder: Option<PathBuf>,
    pub name: String,
    pub filters: Vec<Filter>,
    pub filter: usize,
    edit: isize,
    ok: isize,
    types: Option<isize>,
    /// Shows the files; it knows if several can be chosen.
    list: isize,
}

impl Asked {
    pub fn dialog(&self) -> isize {
        self.dialog
    }
}

/// Where the last file for another program came from, for those that don't say where to start.
pub fn last_folder() -> Option<PathBuf> {
    let kept = registry::read_text(PICK_KEY, "Folder").map(PathBuf::from).filter(|f| f.is_dir());
    kept.or_else(|| fast_common::shell::known_folders().into_iter().find(|k| k.0 == "Downloads").map(|k| k.2))
}

struct Part {
    window: HWND,
    class: String,
    id: i32,
    visible: bool,
}

fn class_of(window: HWND) -> String {
    let mut name = [0u16; 64];
    let length = unsafe { GetClassNameW(window, &mut name) } as usize;
    String::from_utf16_lossy(&name[..length])
}

unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> BOOL {
    let list = unsafe { &mut *(list.0 as *mut Vec<Part>) };
    let (id, visible) = unsafe { (GetDlgCtrlID(window), IsWindowVisible(window).as_bool()) };
    list.push(Part { window, class: class_of(window), id, visible });
    BOOL(1)
}

fn parts(window: HWND) -> Vec<Part> {
    let mut list: Vec<Part> = Vec::new();
    let _ = unsafe { EnumChildWindows(Some(window), Some(collect), LPARAM(&raw mut list as isize)) };
    list
}

/// Asks another program's window something, but doesn't wait for one that hangs.
fn send(window: HWND, message: u32, w: usize, l: isize) -> Option<usize> {
    let mut answer = 0;
    let flags = SMTO_ABORTIFHUNG | SMTO_BLOCK;
    let sent = unsafe { SendMessageTimeoutW(window, message, WPARAM(w), LPARAM(l), flags, 1000, Some(&mut answer)) };
    (sent.0 != 0).then_some(answer)
}

fn text_of(window: HWND) -> String {
    let mut text = vec![0u16; 2048];
    let length = send(window, WM_GETTEXT, text.len(), text.as_mut_ptr() as isize).unwrap_or(0);
    String::from_utf16_lossy(&text[..length.min(text.len())])
}

/// The lines of a combo box, and which one is chosen.
fn lines_of(window: HWND) -> (Vec<String>, usize) {
    let count = send(window, CB_GETCOUNT, 0, 0).filter(|c| *c < 1000).unwrap_or(0);
    let line = |i: usize| {
        let length = send(window, CB_GETLBTEXTLEN, i, 0).filter(|l| *l < 1 << 16)?;
        // room for a longer one, should it have changed meanwhile
        let mut text = vec![0u16; length + 1024];
        let length = send(window, CB_GETLBTEXT, i, text.as_mut_ptr() as isize).filter(|l| *l < text.len())?;
        Some(String::from_utf16_lossy(&text[..length]))
    };
    let lines: Vec<String> = (0..count).map_while(line).collect();
    let chosen = send(window, CB_GETCURSEL, 0, 0).filter(|c| *c < lines.len()).unwrap_or(0);
    (lines, chosen)
}

fn parent(window: HWND) -> HWND {
    unsafe { GetAncestor(window, GA_PARENT) }
}

/// "Address: C:\Photos" in whatever language, or only the name of one of Windows' own folders.
fn folder_in(text: &str, known: &[(&'static str, &'static str, PathBuf)]) -> Option<PathBuf> {
    let place = text.split_once(": ").map_or(text, |t| t.1).trim();
    let path = Path::new(place);
    if path.is_absolute() && path.is_dir() {
        return Some(path.into());
    }
    known.iter().find(|k| k.0.eq_ignore_ascii_case(place)).map(|k| k.2.clone())
}

/// Reads one of Windows' windows. None: it isn't one, it isn't ready, or a program put something of its own into it that
/// Fast Files couldn't show.
fn inspect(dialog: HWND) -> Option<Asked> {
    let all = parts(dialog);
    let find = |class: &str, id: i32| all.iter().find(|p| p.class == class && p.id == id).map(|p| p.window);
    let list = all.iter().find(|p| p.class == "SHELLDLL_DefView")?.window;
    let list = all.iter().find(|p| p.class == "DirectUIHWND" && parent(p.window) == list)?.window;
    let ok = all.iter().find(|p| p.class == "Button" && p.id == IDOK.0 && p.visible)?.window;
    // what the program added, and in a window for saving also the name and the types
    let mut added: Vec<&Part> =
        all.iter().filter(|p| p.visible && class_of(parent(p.window)) == "FloatNotifySink").collect();
    let (kind, edit, types) = if let Some(edit) = find("Edit", 1001).filter(|e| {
        // the address has one as well, further inside
        class_of(parent(parent(*e))) == "FloatNotifySink"
    }) {
        added.retain(|p| p.window != parent(edit));
        let types = added.iter().position(|p| p.class == "ComboBox" && find_edit(&all, p.window).is_none());
        (Kind::Save, edit, types.map(|t| added.remove(t).window))
    } else if let Some(edit) = find("Edit", 1148) {
        (Kind::Open, edit, find("ComboBox", 1136).filter(|t| unsafe { IsWindowVisible(*t) }.as_bool()))
    } else {
        (Kind::Folder, find("Edit", 1152)?, None)
    };
    // or it put its own next to the buttons. Everything of Windows' has a number that is known.
    let own = |p: &&Part| {
        let known = [IDOK.0, IDCANCEL.0, 1038, 1136, 1148, 1152].contains(&p.id);
        let choice = ["Button", "ComboBox", "ComboBoxEx32", "Edit", "ListBox", "#32770"].contains(&p.class.as_str());
        choice && !known && p.visible && parent(p.window) == dialog
    };
    if !added.is_empty() || all.iter().any(|p| own(&p)) {
        return None;
    }
    let (lines, filter) = types.map_or((Vec::new(), 0), lines_of);
    let address = all.iter().find(|p| p.id == 1001 && class_of(parent(p.window)) == "Breadcrumb Parent");
    let known = fast_common::shell::known_folders();
    Some(Asked {
        dialog: dialog.0 as isize,
        kind,
        title: text_of(dialog),
        button: text_of(ok).replace('&', ""),
        folder: address.and_then(|a| folder_in(&text_of(a.window), &known)),
        name: text_of(edit),
        filters: lines.iter().map(|l| Filter::parse(l)).collect(),
        filter,
        edit: edit.0 as isize,
        ok: ok.0 as isize,
        types: types.map(|t| t.0 as isize),
        list: list.0 as isize,
    })
}

fn find_edit(all: &[Part], combo: HWND) -> Option<HWND> {
    all.iter().find(|p| p.class == "Edit" && parent(p.window) == combo).map(|p| p.window)
}

/// It fills its parts in one after another: waits a moment for all of them.
pub fn ask(dialog: isize) -> Option<Asked> {
    let (window, start) = (HWND(dialog as _), Instant::now());
    loop {
        let asked = inspect(window);
        // the address comes last, and some have none
        if asked.as_ref().is_some_and(|a| a.folder.is_some()) || start.elapsed() > Duration::from_millis(450) {
            return asked;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

/// Can several files be chosen? The window itself doesn't say, but it tells screen readers.
pub fn takes_several(asked: &Asked) -> bool {
    let read = || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let list = automation.ElementFromHandle(HWND(asked.list as _))?;
        let pattern: IUIAutomationSelectionPattern = list.GetCurrentPatternAs(UIA_SelectionPatternId)?;
        Result::Ok(pattern.CurrentCanSelectMultiple()?.as_bool())
    };
    asked.kind == Kind::Open && read().unwrap_or(false)
}

/// Seen through, but still there: its questions, such as whether to overwrite a file, appear above it as always.
fn hide(dialog: HWND) -> bool {
    unsafe {
        let style = GetWindowLongPtrW(dialog, GWL_EXSTYLE);
        SetWindowLongPtrW(dialog, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as isize);
        // not allowed for the windows of an administrator's programs: those stay as they are
        let hidden = SetLayeredWindowAttributes(dialog, COLORREF(0), 0, LWA_ALPHA).is_ok();
        if !hidden {
            // with only the first half done nobody would see it
            SetWindowLongPtrW(dialog, GWL_EXSTYLE, style);
        }
        hidden
    }
}

fn is_hidden(dialog: HWND) -> bool {
    let (mut alpha, mut flags) = (255, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
    let read = unsafe { GetLayeredWindowAttributes(dialog, None, Some(&mut alpha), Some(&mut flags)) };
    read.is_ok() && flags.contains(LWA_ALPHA) && alpha == 0
}

/// Ties our window to Windows' one, as that one is tied to the program that asks: Windows then keeps it above both. Else
/// it can end up behind a program that waits for it and can't be moved away.
pub fn belongs_to(hwnd: HWND, dialog: Option<isize>) {
    let owner = dialog.filter(|d| unsafe { IsWindow(Some(HWND(*d as _))) }.as_bool()).unwrap_or(0);
    unsafe { SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner) };
}

/// Gives Windows' own window back.
pub fn reveal(dialog: isize) {
    let dialog = HWND(dialog as _);
    unsafe {
        if IsWindow(Some(dialog)).as_bool() && is_hidden(dialog) {
            let _ = SetLayeredWindowAttributes(dialog, COLORREF(0), 255, LWA_ALPHA);
            let style = GetWindowLongPtrW(dialog, GWL_EXSTYLE);
            SetWindowLongPtrW(dialog, GWL_EXSTYLE, style & !(WS_EX_LAYERED.0 as isize));
            let _ = SetForegroundWindow(dialog);
        }
    }
}

fn is_there(dialog: HWND) -> bool {
    unsafe { IsWindow(Some(dialog)).as_bool() && IsWindowVisible(dialog).as_bool() }
}

pub fn still_asks(asked: &Asked) -> bool {
    is_there(HWND(asked.dialog as _))
}

/// The user clicked on the program that waits, which brings the invisible window to the front.
pub fn is_in_front(asked: &Asked) -> bool {
    unsafe { GetForegroundWindow().0 as isize == asked.dialog }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer {
    Taken,
    /// The user was asked something, such as whether to overwrite a file, and said no.
    Again,
    /// It doesn't want it. Windows' own window is back and says why.
    Refused,
}

/// The names as Windows wants them: each in quotation marks if there are several.
fn written(paths: &[PathBuf]) -> String {
    match paths {
        [one] => one.to_string_lossy().into_owned(),
        _ => paths.iter().map(|p| format!("\"{}\"", p.display())).collect::<Vec<_>>().join(" "),
    }
}

/// Writes the choice into Windows' window and presses its button. Takes as long as the user takes to answer what comes
/// then, so not on a window's thread.
pub fn answer(asked: &Asked, paths: &[PathBuf], filter: usize) -> Answer {
    let dialog = HWND(asked.dialog as _);
    unsafe {
        // from here on it is the one the user works with, and what follows it gets the keyboard
        let _ = SetForegroundWindow(dialog);
        if let Some(types) = asked.types.map(|t| HWND(t as _)).filter(|_| filter != asked.filter) {
            send(types, CB_SETCURSEL, filter, 0);
            let changed = (CBN_SELENDOK as usize) << 16 | (GetDlgCtrlID(types) as usize & 0xffff);
            send(parent(types), WM_COMMAND, changed, types.0 as isize);
        }
        let edit = HWND(asked.edit as _);
        let text = HSTRING::from(written(paths));
        if send(edit, WM_SETTEXT, 0, text.as_ptr() as isize).is_none() || text_of(edit).is_empty() {
            reveal(asked.dialog);
            return Answer::Refused;
        }
        // a real click: a window for folders takes nothing less
        let _ = PostMessageW(Some(HWND(asked.ok as _)), BM_CLICK, WPARAM(0), LPARAM(0));
    }
    if let Some(folder) = paths.first().and_then(|p| p.parent()).map(|f| f.to_string_lossy().into_owned())
        && registry::read_text(PICK_KEY, "Folder").as_ref() != Some(&folder)
    {
        registry::write_text(PICK_KEY, "Folder", &folder);
    }
    let (mut quiet, mut was_asked) = (Instant::now(), false);
    while is_there(dialog) {
        std::thread::sleep(Duration::from_millis(15));
        // while something else is asked, Windows' window can't be used
        if !unsafe { IsWindowEnabled(dialog) }.as_bool() {
            (quiet, was_asked) = (Instant::now(), true);
        } else if quiet.elapsed() > Duration::from_millis(if was_asked { 400 } else { 2500 }) {
            if was_asked && asked.kind == Kind::Save {
                return Answer::Again;
            }
            reveal(asked.dialog);
            return Answer::Refused;
        }
    }
    Answer::Taken
}

/// The window Fast Files answers for, until it is answered. For when Fast Files is closed.
static OPEN: AtomicIsize = AtomicIsize::new(0);

pub fn answers_for(dialog: isize) {
    OPEN.store(dialog, Relaxed);
}

/// Closing Fast Files means "Cancel".
pub fn cancel() {
    let dialog = OPEN.swap(0, Relaxed);
    if dialog != 0 && is_there(HWND(dialog as _)) {
        let _ = unsafe { PostMessageW(Some(HWND(dialog as _)), WM_COMMAND, WPARAM(IDCANCEL.0 as usize), LPARAM(0)) };
    }
}

// ---- in the background ----

thread_local! {
    /// The windows that are being answered.
    static SEEN: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
}

unsafe extern "system" fn opened(_: HWINEVENTHOOK, _: u32, window: HWND, object: i32, _: i32, _: u32, _: u32) {
    if object != OBJID_WINDOW.0 || window.is_invalid() || class_of(window) != "#32770" {
        return;
    }
    let id = window.0 as isize;
    let known = SEEN.with_borrow_mut(|s| {
        s.retain(|w| unsafe { IsWindow(Some(HWND(*w as _))) }.as_bool());
        s.contains(&id) || {
            s.push(id);
            false
        }
    });
    if known {
        return;
    }
    std::thread::spawn(move || {
        if is_file_dialog(id) && hide(HWND(id as _)) {
            show_ours(id);
        }
    });
}

/// Windows tells about a window before it can be seen, but also before anything is in it. Looks again until there is, so
/// that it is never seen at all. Every other window of this kind, such as a message, shows itself without.
fn is_file_dialog(id: isize) -> bool {
    let (window, start, mut seen) = (HWND(id as _), Instant::now(), None);
    while start.elapsed() < Duration::from_secs(2) && unsafe { IsWindow(Some(window)) }.as_bool() {
        if parts(window).iter().any(|p| p.class == "DUIViewWndClassName") {
            return true;
        }
        if seen.is_none() && is_there(window) {
            seen = Some(Instant::now());
        }
        if seen.is_some_and(|s| s.elapsed() > Duration::from_millis(150)) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    false
}

/// Fast Files for this window. Waits until it is closed.
fn show_ours(id: isize) {
    let started = std::env::current_exe()
        .and_then(|program| std::process::Command::new(program).args(["--pick", &id.to_string()]).spawn());
    if let Ok(mut picker) = started {
        let _ = picker.wait();
    }
    // it is closed by now, unless something went wrong
    std::thread::sleep(Duration::from_millis(300));
    if is_there(HWND(id as _)) {
        reveal(id);
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, message, w, l) }
}

/// The part that stays. It sleeps until Windows says that a dialog opened.
pub fn watch() -> Result<()> {
    // the setup starts it too, and doesn't know what the user chose
    if DIALOGS.window().is_some() || (!wanted() && update::installed_in().is_some()) {
        return Ok(());
    }
    DIALOGS.start_with_windows();
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            lpszClassName: w!("FastFilesDialogs"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let (name, style, own) = (w!("Fast Files Dialogs"), WINDOW_STYLE::default(), Some(instance.into()));
        CreateWindowExW(Default::default(), class.lpszClassName, name, style, 0, 0, 0, 0, None, None, own, None)?;
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        for event in [EVENT_SYSTEM_DIALOGSTART, EVENT_SYSTEM_FOREGROUND] {
            SetWinEventHook(event, event, None, Some(opened), 0, 0, flags);
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters() {
        let pictures = Filter::parse("Pictures (raw) (*.png; *.JPG)");
        assert_eq!(pictures.patterns, ["*.png", "*.jpg"]);
        assert!(pictures.fits("a.PNG") && pictures.fits("b.jpg") && !pictures.fits("c.txt"));
        for all in ["All files (*.*)", "Everything", "Any (*)"] {
            assert!(Filter::parse(all).fits("x.txt") && Filter::parse(all).fits("noending"));
        }
        assert!(Filter::parse("Backups (data*.zip)").fits("data1.zip"));
        assert!(!Filter::parse("Backups (data*.zip)").fits("other.zip"));
    }

    #[test]
    fn endings() {
        let (text, web) = (Filter::parse("Text (*.txt;*.log)"), Filter::parse("Web page (*.html;*.htm)"));
        assert_eq!(renamed("a.b.LOG", Some(&text), &web).as_deref(), Some("a.b.html"));
        assert_eq!(renamed("version 1.2", Some(&text), &web), None);
        assert_eq!(renamed("a.htm", Some(&text), &web), None);
        assert_eq!(renamed("a.txt", Some(&text), &Filter::parse("All files (*.*)")), None);
    }

    #[test]
    fn addresses() {
        let known = [("Documents", "", PathBuf::from("D:\\My documents"))];
        assert_eq!(folder_in("Address: C:\\Windows", &known), Some("C:\\Windows".into()));
        assert_eq!(folder_in("Adresse: Documents", &known), Some("D:\\My documents".into()));
        assert_eq!(folder_in("Address: This PC", &known), None);
    }

    #[test]
    fn names() {
        assert_eq!(written(&["C:\\a b.txt".into()]), "C:\\a b.txt");
        assert_eq!(written(&["C:\\a".into(), "C:\\b c".into()]), "\"C:\\a\" \"C:\\b c\"");
    }
}
