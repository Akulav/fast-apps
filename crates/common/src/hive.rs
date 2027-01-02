//! The registry as a tree: reading, changing, and writing down a part of it first, so that everything can be undone.
//! For Fast Registry and Fast Debloat. The apps' own settings are in `registry.rs`.
//!
//! What can't be read completely, or leads somewhere else, is an error: it must not be deleted.

use std::fmt;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, FILETIME, WIN32_ERROR};
use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PCWSTR, PWSTR};

pub const ROOTS: [(&str, &str, HKEY); 5] = [
    ("HKEY_CLASSES_ROOT", "HKCR", HKEY_CLASSES_ROOT),
    ("HKEY_CURRENT_USER", "HKCU", HKEY_CURRENT_USER),
    ("HKEY_LOCAL_MACHINE", "HKLM", HKEY_LOCAL_MACHINE),
    ("HKEY_USERS", "HKU", HKEY_USERS),
    ("HKEY_CURRENT_CONFIG", "HKCC", HKEY_CURRENT_CONFIG),
];
pub const CLASSES: usize = 0;
pub const USER: usize = 1;
pub const MACHINE: usize = 2;
/// More than this is not kept in memory: something as large isn't deleted by accident either.
const MOST: usize = 64 << 20;
/// Windows allows no deeper tree.
const DEEPEST: usize = 512;

/// A key: which of `ROOTS`, and the way from there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Place {
    pub root: usize,
    pub path: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Value {
    /// Empty for the key's own value.
    pub name: String,
    pub kind: u32,
    pub data: Vec<u8>,
}

/// A key with everything in it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tree {
    pub values: Vec<Value>,
    pub keys: Vec<(String, Tree)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// Windows doesn't let this user do that.
    Closed,
    Other(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Closed => f.write_str("Windows only lets an administrator do that, or nobody."),
            Error::Other(words) => f.write_str(words),
        }
    }
}

fn check(code: WIN32_ERROR) -> Result<()> {
    match code {
        ERROR_ACCESS_DENIED => Err(Error::Closed),
        code => code.ok().map_err(|e| Error::Other(e.message().trim().into())),
    }
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(ROOTS[self.root].0)?;
        if self.path.is_empty() { Ok(()) } else { write!(f, "\\{}", self.path) }
    }
}

impl Place {
    pub fn new(root: usize, path: &str) -> Self {
        Place { root, path: path.trim_matches('\\').into() }
    }

    /// As people write it: `HKCU\Software`, `Computer\HKEY_CURRENT_USER\Software`, or a line of a .reg file.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().trim_matches(['[', ']', '"']).trim_matches('\\');
        let text = text.strip_prefix("Computer\\").unwrap_or(text);
        let (first, rest) = text.split_once('\\').unwrap_or((text, ""));
        let first = first.trim_end_matches(':');
        let known = |r: &(&str, &str, HKEY)| r.0.eq_ignore_ascii_case(first) || r.1.eq_ignore_ascii_case(first);
        Some(Place::new(ROOTS.iter().position(known)?, rest))
    }

    pub fn join(&self, name: &str) -> Self {
        let path = if self.path.is_empty() { name.into() } else { format!("{}\\{name}", self.path) };
        Place { root: self.root, path }
    }

    pub fn parent(&self) -> Option<Self> {
        if self.path.is_empty() {
            return None;
        }
        Some(Place { root: self.root, path: self.path.rsplit_once('\\').map_or("", |p| p.0).into() })
    }

    pub fn name(&self) -> &str {
        if self.path.is_empty() { ROOTS[self.root].0 } else { self.path.rsplit('\\').next().unwrap_or("") }
    }
}

/// An open key.
struct Open(HKEY);

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn open(place: &Place, access: REG_SAM_FLAGS) -> Result<Open> {
    open_in(ROOTS[place.root].2, &place.path, access, 0)
}

fn open_in(above: HKEY, path: &str, access: REG_SAM_FLAGS, options: u32) -> Result<Open> {
    let mut key = HKEY::default();
    let access = access | KEY_WOW64_64KEY;
    check(unsafe { RegOpenKeyExW(above, &HSTRING::from(path), Some(options), access, &mut key) })?;
    Ok(Open(key))
}

/// How many keys and values are in it, how long the longest of each is, and when it was changed.
#[derive(Default)]
struct Info {
    keys: u32,
    values: u32,
    longest_value: u32,
    longest_data: u32,
    changed: FILETIME,
}

fn info(key: &Open) -> Result<Info> {
    let mut i = Info::default();
    check(unsafe {
        RegQueryInfoKeyW(
            key.0,
            None,
            None,
            None,
            Some(&mut i.keys),
            None,
            None,
            Some(&mut i.values),
            Some(&mut i.longest_value),
            Some(&mut i.longest_data),
            None,
            Some(&mut i.changed),
        )
    })?;
    Ok(i)
}

/// Names can be anything, also what is no text. Those can't be asked for again, so nothing with them is touched.
fn name_of(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn strange(name: &str) -> bool {
    name.contains(['\0', '\u{FFFD}'])
}

fn keys_in(key: &Open) -> Vec<String> {
    let mut found = Vec::new();
    let mut name = [0u16; 256];
    for at in 0.. {
        let mut length = name.len() as u32;
        let to = Some(PWSTR(name.as_mut_ptr()));
        if unsafe { RegEnumKeyExW(key.0, at, to, &mut length, None, None, None, None) }.is_err() {
            break;
        }
        found.push(name_of(&name[..length as usize]));
    }
    found
}

fn values_in(key: &Open) -> Result<Vec<Value>> {
    let size = info(key)?;
    let mut name = vec![0u16; size.longest_value as usize + 1];
    let mut data = vec![0u8; size.longest_data as usize];
    let mut found = Vec::with_capacity(size.values as usize);
    let mut at = 0;
    loop {
        let (mut length, mut bytes, mut kind) = (name.len() as u32, data.len() as u32, 0u32);
        let (to, into) = (Some(PWSTR(name.as_mut_ptr())), Some(data.as_mut_ptr()));
        let code = unsafe { RegEnumValueW(key.0, at, to, &mut length, None, Some(&mut kind), into, Some(&mut bytes)) };
        match code {
            windows::Win32::Foundation::ERROR_NO_MORE_ITEMS => return Ok(found),
            // it has grown since
            windows::Win32::Foundation::ERROR_MORE_DATA if name.len() < 1 << 15 || data.len() < MOST => {
                name.resize((name.len() * 2).clamp(256, 1 << 15), 0);
                data.resize((data.len() * 2).clamp(256, MOST), 0);
                continue;
            }
            code => check(code)?,
        }
        let data = data[..(bytes as usize).min(data.len())].to_vec();
        found.push(Value { name: name_of(&name[..length as usize]), kind, data });
        at += 1;
    }
}

/// The keys in a key, as Windows lists them.
pub fn keys(place: &Place) -> Result<Vec<String>> {
    Ok(keys_in(&open(place, KEY_READ)?))
}

pub fn values(place: &Place) -> Result<Vec<Value>> {
    values_in(&open(place, KEY_READ)?)
}

/// Both at once, and if it can be changed.
pub fn read(place: &Place) -> Result<(Vec<String>, Vec<Value>)> {
    let key = open(place, KEY_READ)?;
    Ok((keys_in(&key), values_in(&key)?))
}

pub fn exists(place: &Place) -> bool {
    !matches!(open(place, KEY_READ), Err(Error::Other(_)))
}

pub fn can_change(place: &Place) -> bool {
    open(place, KEY_READ | KEY_WRITE | REG_SAM_FLAGS(0x10000)).is_ok()
}

/// Is there anything below it? Costs less than asking for the names.
pub fn has_keys(place: &Place) -> bool {
    open(place, KEY_READ).and_then(|k| info(&k)).is_ok_and(|i| i.keys > 0)
}

/// When something in the key itself was changed last, in 100 ns since 1601.
pub fn changed(place: &Place) -> Option<u64> {
    let time = info(&open(place, KEY_READ).ok()?).ok()?.changed;
    Some((time.dwHighDateTime as u64) << 32 | time.dwLowDateTime as u64)
}

/// Everything in a key. An error if a part of it can't be read, or if it is a link to another key.
pub fn read_tree(place: &Place) -> Result<Tree> {
    let mut room = MOST;
    let key = open_in(ROOTS[place.root].2, &place.path, KEY_READ, REG_OPTION_OPEN_LINK.0)?;
    tree_of(&key, &mut room, DEEPEST)
}

fn tree_of(key: &Open, room: &mut usize, deep: usize) -> Result<Tree> {
    let values = values_in(key)?;
    let other = |words: &str| Err(Error::Other(words.into()));
    if values.iter().any(|v| v.kind == REG_LINK.0) {
        return other("A key in it is a link to somewhere else.");
    }
    let size: usize = 64 + values.iter().map(|v| v.data.len() + v.name.len() + 64).sum::<usize>();
    if size > *room || deep == 0 {
        return other("It is too large.");
    }
    *room -= size;
    let mut keys = Vec::new();
    for name in keys_in(key) {
        if strange(&name) {
            return other("A key in it has a name that no program can use.");
        }
        let below = open_in(key.0, &name, KEY_READ, REG_OPTION_OPEN_LINK.0)?;
        keys.push((name, tree_of(&below, room, deep - 1)?));
    }
    if values.iter().any(|v| strange(&v.name)) {
        return other("A value in it has a name that no program can use.");
    }
    Ok(Tree { values, keys })
}

/// Goes through a key and everything below it, for a search. What can't be read is left out, and so are links, which
/// would show the same twice. `each` gets a key and its values.
pub fn walk(place: &Place, stop: &AtomicBool, each: &mut dyn FnMut(&Place, &[Value])) {
    if let Ok(key) = open(place, KEY_READ) {
        walk_in(&key, place, stop, each, DEEPEST);
    }
}

fn walk_in(key: &Open, place: &Place, stop: &AtomicBool, each: &mut dyn FnMut(&Place, &[Value]), deep: usize) {
    if stop.load(Relaxed) || deep == 0 {
        return;
    }
    each(place, &values_in(key).unwrap_or_default());
    for name in keys_in(key) {
        let Ok(below) = open_in(key.0, &name, KEY_READ, REG_OPTION_OPEN_LINK.0) else { continue };
        if !is_link(&below) {
            walk_in(&below, &place.join(&name), stop, each, deep - 1);
        }
    }
}

fn is_link(key: &Open) -> bool {
    let mut kind = REG_NONE;
    let name = windows::core::w!("SymbolicLinkValue");
    unsafe { RegQueryValueExW(key.0, name, None, Some(&mut kind), None, None) }.is_ok() && kind == REG_LINK
}

/// Does this key only lead to another one?
pub fn leads_away(place: &Place) -> bool {
    let key = open_in(ROOTS[place.root].2, &place.path, KEY_READ, REG_OPTION_OPEN_LINK.0);
    key.is_ok_and(|k| is_link(&k))
}

/// Makes a key. An error if there is one already.
pub fn create(place: &Place) -> Result<()> {
    let (mut key, mut how) = (HKEY::default(), REG_CREATE_KEY_DISPOSITION::default());
    let (path, access, options) = (HSTRING::from(&place.path), KEY_WRITE | KEY_WOW64_64KEY, REG_OPTION_NON_VOLATILE);
    let root = ROOTS[place.root].2;
    let made =
        unsafe { RegCreateKeyExW(root, &path, None, PCWSTR::null(), options, access, None, &mut key, Some(&mut how)) };
    check(made)?;
    let _key = Open(key);
    if how == REG_CREATED_NEW_KEY { Ok(()) } else { check(ERROR_ALREADY_EXISTS) }
}

/// Puts a key back as it was. An error if there is one by now: nothing is overwritten.
pub fn write_tree(place: &Place, tree: &Tree) -> Result<()> {
    create(place)?;
    for value in &tree.values {
        set(place, value)?;
    }
    tree.keys.iter().try_for_each(|(name, tree)| write_tree(&place.join(name), tree))
}

pub fn set(place: &Place, value: &Value) -> Result<()> {
    let key = open(place, KEY_SET_VALUE)?;
    let kind = REG_VALUE_TYPE(value.kind);
    check(unsafe { RegSetValueExW(key.0, &HSTRING::from(&value.name), None, kind, Some(&value.data)) })
}

pub fn value(place: &Place, name: &str) -> Option<Value> {
    values(place).ok()?.into_iter().find(|v| v.name.eq_ignore_ascii_case(name))
}

pub fn delete_value(place: &Place, name: &str) -> Result<()> {
    let key = open(place, KEY_SET_VALUE)?;
    check(unsafe { RegDeleteValueW(key.0, &HSTRING::from(name)) })
}

/// Deletes a key and what is in it, and gives what it was. Nothing is deleted that could not be read before.
pub fn delete_key(place: &Place) -> Result<Tree> {
    let (Some(above), false) = (place.parent(), place.path.is_empty()) else {
        return Err(Error::Other("Windows can't do without this one.".into()));
    };
    let tree = read_tree(place)?;
    let above = open(&above, KEY_READ | KEY_WRITE | REG_SAM_FLAGS(0x10000))?;
    check(unsafe { RegDeleteTreeW(above.0, &HSTRING::from(place.name())) })?;
    Ok(tree)
}

pub fn rename_key(place: &Place, name: &str) -> Result<()> {
    if name.is_empty() || name.contains('\\') {
        return Err(Error::Other("A key’s name can’t be empty or have a \\ in it.".into()));
    }
    let key = open(place, KEY_WRITE)?;
    check(unsafe { RegRenameKey(key.0, PCWSTR::null(), &HSTRING::from(name)) })
}

// ---- .reg files ----

pub const HEAD: &str = "Windows Registry Editor Version 5.00\r\n";

/// The text in a REG_SZ or REG_EXPAND_SZ, if it is a proper one.
pub fn text_in(data: &[u8]) -> Option<String> {
    let (units, rest) = data.as_chunks::<2>();
    let units: Vec<u16> = units.iter().map(|u| u16::from_le_bytes(*u)).collect();
    let (last, units) = units.split_last()?;
    (rest.is_empty() && *last == 0 && !units.contains(&0)).then(|| String::from_utf16(units).ok()).flatten()
}

pub fn text_data(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// One value as a line of a .reg file.
fn write_value(value: &Value, out: &mut String) {
    let name = if value.name.is_empty() { "@".into() } else { quoted(&value.name) };
    out.push_str(&name);
    out.push('=');
    let text = text_in(&value.data).filter(|t| value.kind == REG_SZ.0 && !t.contains(['\r', '\n']));
    if let Some(text) = text {
        out.push_str(&quoted(&text));
    } else if let (true, Ok(four)) = (value.kind == REG_DWORD.0, <[u8; 4]>::try_from(&value.data[..])) {
        out.push_str(&format!("dword:{:08x}", u32::from_le_bytes(four)));
    } else {
        let kind = if value.kind == REG_BINARY.0 { "hex:".into() } else { format!("hex({:x}):", value.kind) };
        out.push_str(&kind);
        for (at, byte) in value.data.iter().enumerate() {
            if at > 0 {
                out.push_str(if at % 25 == 0 { ",\\\r\n  " } else { "," });
            }
            out.push_str(&format!("{byte:02x}"));
        }
    }
    out.push_str("\r\n");
}

/// A key with everything in it, as Windows' own editor writes it.
pub fn write_out(place: &Place, tree: &Tree, out: &mut String) {
    out.push_str(&format!("\r\n[{place}]\r\n"));
    for value in &tree.values {
        write_value(value, out);
    }
    for (name, tree) in &tree.keys {
        write_out(&place.join(name), tree, out);
    }
}

/// Saves what `write_out` wrote, and makes sure that it is on the disk.
pub fn save(file: &Path, text: &str) -> io::Result<()> {
    use std::io::Write;
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let bytes: Vec<u8> = std::iter::once(0xfeff).chain(text.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    let mut file = std::fs::File::create_new(file)?;
    file.write_all(&bytes)?;
    file.sync_all()
}

/// Has Windows read a .reg file. What it says there replaces what is there now.
pub fn load(file: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    let system = crate::shell::known_folder(&windows::Win32::UI::Shell::FOLDERID_System).unwrap_or_default();
    let mut command = std::process::Command::new(system.join("reg.exe"));
    let done = command.arg("import").arg(file).arg("/reg:64").creation_flags(NO_WINDOW).status();
    match done {
        Ok(code) if code.success() => Ok(()),
        _ => Err(Error::Other("Windows could not read all of it. Parts of it may need an administrator.".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> Place {
        Place::new(USER, &format!("Software\\Akulav\\Test {name} {}", std::process::id()))
    }

    fn sample() -> Tree {
        let value = |name: &str, kind: REG_VALUE_TYPE, data: Vec<u8>| Value { name: name.into(), kind: kind.0, data };
        Tree {
            values: vec![
                value("", REG_SZ, text_data("the key's own")),
                value("C:\\a \"b\"", REG_SZ, text_data("D:\\x \"y\" ż")),
                value("lines", REG_SZ, text_data("one\r\ntwo")),
                value("broken", REG_BINARY, vec![65, 0, 66]),
                value("number", REG_DWORD, 0xfeed_u32.to_le_bytes().to_vec()),
                value("short number", REG_DWORD, vec![1]),
                value("large", REG_QWORD, u64::MAX.to_le_bytes().to_vec()),
                value("bytes", REG_BINARY, (0..=255).collect()),
                value("nothing", REG_BINARY, vec![]),
                value("path", REG_EXPAND_SZ, text_data("%TEMP%\\x")),
                value("many", REG_MULTI_SZ, [text_data("a"), text_data("b"), vec![0, 0]].concat()),
            ],
            keys: vec![("below".into(), Tree { values: vec![], keys: vec![("deeper".into(), Tree::default())] })],
        }
    }

    #[test]
    fn places() {
        let place = Place::new(USER, "Software\\Akulav");
        for text in [
            "HKCU\\Software\\Akulav",
            "hkey_current_user\\Software\\Akulav\\",
            "Computer\\HKEY_CURRENT_USER\\Software\\Akulav",
            "[HKEY_CURRENT_USER\\Software\\Akulav]",
            "HKCU:\\Software\\Akulav",
        ] {
            assert_eq!(Place::parse(text).as_ref(), Some(&place), "{text}");
        }
        assert_eq!(Place::parse("Software\\Akulav"), None);
        assert_eq!(
            (place.name(), place.parent().unwrap().to_string()),
            ("Akulav", "HKEY_CURRENT_USER\\Software".into())
        );
        let root = Place::new(MACHINE, "");
        assert_eq!((root.name(), root.parent(), root.join("a").path), ("HKEY_LOCAL_MACHINE", None, "a".into()));
    }

    #[test]
    fn there_and_back() {
        let place = scratch("back");
        let _ = delete_key(&place);
        let tree = sample();
        write_tree(&place, &tree).unwrap();
        assert!(write_tree(&place, &tree).is_err(), "it must not be written over");
        let mut read = read_tree(&place).unwrap();
        read.values.sort_by(|a, b| a.name.cmp(&b.name));
        let mut wanted = tree.clone();
        wanted.values.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(read, wanted);
        // what the file says is what was there
        let mut text = HEAD.to_string();
        let gone = delete_key(&place).unwrap();
        assert!(!exists(&place));
        write_out(&place, &gone, &mut text);
        let file = std::env::temp_dir().join(format!("fast-hive-{}.reg", std::process::id()));
        save(&file, &text).unwrap();
        assert!(save(&file, &text).is_err(), "a file must not be written over");
        load(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let mut again = delete_key(&place).unwrap();
        again.values.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(again, wanted);
    }

    #[test]
    fn small_changes() {
        let place = scratch("small");
        let _ = delete_key(&place);
        create(&place).unwrap();
        assert!(create(&place).is_err() && !has_keys(&place) && can_change(&place));
        create(&place.join("a")).unwrap();
        rename_key(&place.join("a"), "b").unwrap();
        assert!(rename_key(&place.join("b"), "x\\y").is_err());
        assert_eq!(keys(&place).unwrap(), ["b"]);
        let one = Value { name: "one".into(), kind: REG_SZ.0, data: text_data("1") };
        set(&place, &one).unwrap();
        assert_eq!(value(&place, "ONE"), Some(one));
        delete_value(&place, "one").unwrap();
        assert!(values(&place).unwrap().is_empty() && delete_value(&place, "one").is_err());
        assert!(changed(&place).unwrap() > 0);
        let mut seen = Vec::new();
        walk(&place, &AtomicBool::new(false), &mut |p, _| seen.push(p.clone()));
        assert_eq!(seen, [place.clone(), place.join("b")]);
        walk(&place, &AtomicBool::new(true), &mut |_, _| panic!("it was told to stop"));
        assert!(leads_away(&Place::new(MACHINE, "SYSTEM\\CurrentControlSet")) && !leads_away(&place));
        delete_key(&place).unwrap();
        for root in 0..ROOTS.len() {
            assert!(delete_key(&Place::new(root, "")).is_err());
        }
    }
}
