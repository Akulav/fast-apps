//! Settings in `HKEY_CURRENT_USER`. Nothing here fails loudly: a setting that can't be read is at its default.

use windows::Win32::System::Registry::*;
use windows::core::{HSTRING, PWSTR};

/// What all apps share: the theme and the updates.
pub const SUITE: &str = "Software\\Akulav\\Fast Apps";

pub fn read_number(key: &str, name: &str) -> Option<u32> {
    number_of(HKEY_CURRENT_USER, key, name)
}

pub fn number_of(root: HKEY, key: &str, name: &str) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    let (key, name, target) = (HSTRING::from(key), HSTRING::from(name), Some((&raw mut value).cast()));
    let read = unsafe { RegGetValueW(root, &key, &name, RRF_RT_REG_DWORD, None, target, Some(&mut size)) };
    read.is_ok().then_some(value)
}

pub fn write_number(key: &str, name: &str, value: u32) {
    set(key, name, REG_DWORD, &value.to_le_bytes());
}

pub fn read_flag(key: &str, name: &str, default: bool) -> bool {
    read_number(key, name).map_or(default, |v| v != 0)
}

pub fn read_text(key: &str, name: &str) -> Option<String> {
    text_of(HKEY_CURRENT_USER, key, name)
}

/// The same from another part of the registry, such as `HKEY_LOCAL_MACHINE`. Names in `%…%` are filled in.
pub fn text_of(root: HKEY, key: &str, name: &str) -> Option<String> {
    let bytes = read(root, key, name, RRF_RT_REG_SZ)?;
    let text: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
    Some(String::from_utf16_lossy(&text).trim_end_matches('\0').into())
}

pub fn write_text(key: &str, name: &str, text: &str) {
    let data: Vec<u8> = text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    set(key, name, REG_SZ, &data);
}

pub fn read_bytes(key: &str, name: &str) -> Option<Vec<u8>> {
    bytes_of(HKEY_CURRENT_USER, key, name)
}

pub fn bytes_of(root: HKEY, key: &str, name: &str) -> Option<Vec<u8>> {
    read(root, key, name, RRF_RT_REG_BINARY)
}

/// Writes outside of the user's own part: false if Windows doesn't allow it.
pub fn set_bytes_of(root: HKEY, key: &str, name: &str, data: &[u8]) -> bool {
    let (key, name, size) = (HSTRING::from(key), HSTRING::from(name), data.len() as u32);
    unsafe { RegSetKeyValueW(root, &key, &name, REG_BINARY.0, Some(data.as_ptr().cast()), size) }.is_ok()
}

pub fn write_bytes(key: &str, name: &str, data: &[u8]) {
    set(key, name, REG_BINARY, data);
}

pub fn delete_value(key: &str, name: &str) {
    let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name)) };
}

/// Deletes a key and everything in it.
pub fn delete_key(key: &str) {
    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) };
}

/// Deletes a key that has nothing in it any more.
pub fn delete_if_empty(key: &str) {
    if names(key).is_empty() {
        let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, &HSTRING::from(key)) }; // refuses if there are keys in it
    }
}

fn read(root: HKEY, key: &str, name: &str, kind: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let (key, name, mut size) = (HSTRING::from(key), HSTRING::from(name), 0u32);
    unsafe {
        RegGetValueW(root, &key, &name, kind, None, None, Some(&mut size)).ok().ok()?;
        let mut data = vec![0u8; size as usize];
        let target = Some(data.as_mut_ptr().cast());
        RegGetValueW(root, &key, &name, kind, None, target, Some(&mut size)).ok().ok()?;
        data.truncate(size as usize);
        Some(data)
    }
}

fn set(key: &str, name: &str, kind: REG_VALUE_TYPE, data: &[u8]) {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let size = data.len() as u32;
    let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &key, &name, kind.0, Some(data.as_ptr().cast()), size) };
}

/// The names of a key's values.
pub fn names(key: &str) -> Vec<String> {
    names_of(HKEY_CURRENT_USER, key, false)
}

/// The names of a key's values, or of the keys in it.
pub fn names_of(root: HKEY, key: &str, keys: bool) -> Vec<String> {
    let mut found = Vec::new();
    let mut open = HKEY::default();
    unsafe {
        if RegOpenKeyExW(root, &HSTRING::from(key), None, KEY_READ, &mut open).is_err() {
            return found;
        }
        // the longest name Windows allows, and a zero
        let mut name = vec![0u16; 16384];
        for at in 0.. {
            let (mut length, to) = (name.len() as u32, PWSTR(name.as_mut_ptr()));
            let next = if keys {
                RegEnumKeyExW(open, at, Some(to), &mut length, None, None, None, None)
            } else {
                RegEnumValueW(open, at, Some(to), &mut length, None, None, None, None)
            };
            if next.is_err() {
                break;
            }
            found.push(String::from_utf16_lossy(&name[..length as usize]));
        }
        let _ = RegCloseKey(open);
    }
    found
}
