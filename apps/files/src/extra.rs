//! What a file explorer is also asked for: shortcuts, ejecting a stick, pictures from the clipboard, checksums, the
//! shares of another PC, and the folders inside one while an address is being typed.

use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use fast_common::query::fold;
use fast_common::shell;
use windows::Win32::NetworkManagement::NetManagement::{MAX_PREFERRED_LENGTH, NetApiBufferFree};
use windows::Win32::Security::Cryptography::*;
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, NetShareEnum, SHARE_INFO_1};
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Ole::CF_DIB;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{HSTRING, Interface, Result, w};

use crate::listing::{HIDDEN, Item};
use crate::ops::{free_name, halves};

/// Makes a shortcut next to each of these. Returns the names of the new files.
pub fn shortcuts(files: &[PathBuf]) -> std::result::Result<Vec<String>, String> {
    let make = |file: &PathBuf| unsafe {
        let inside = file.parent().ok_or("A drive has no folder for a shortcut.")?;
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let stem = if file.is_dir() { &name } else { halves(&name).0 };
        let new = free_name(inside, stem, ".lnk");
        let save = || -> Result<()> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            link.SetPath(&HSTRING::from(file.as_path()))?;
            link.SetWorkingDirectory(&HSTRING::from(inside))?;
            link.cast::<IPersistFile>()?.Save(&HSTRING::from(inside.join(&new).as_path()), true)
        };
        save().map_err(|e| e.message())?;
        Ok(new)
    };
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    files.iter().map(make).collect()
}

// ---- a picture on the clipboard ----

fn png_format() -> u32 {
    unsafe { RegisterClipboardFormatW(w!("PNG")) }
}

pub fn has_picture() -> bool {
    shell::on_clipboard(png_format()) || shell::on_clipboard(CF_DIB.0 as u32)
}

/// A bitmap from the clipboard as a file: Windows leaves out the first 14 bytes.
fn bmp(dib: &[u8]) -> Option<Vec<u8>> {
    let number = |at: usize| Some(u32::from_le_bytes(dib.get(at..at + 4)?.try_into().ok()?));
    let (head, compression, colours) = (number(0)?, number(16)?, number(32)?);
    let bits = u16::from_le_bytes(dib.get(14..16)?.try_into().ok()?);
    let palette = if bits <= 8 && colours == 0 { 1 << bits } else { colours };
    // the old, short header is followed by the masks of its colours
    let masks = if head == 40 && compression == 3 { 12 } else { 0 };
    let start = 14u32.checked_add(head)?.checked_add(masks)?.checked_add(palette.checked_mul(4)?)?;
    let all = 14 + dib.len() as u32;
    (start < all).then(|| {
        let mut file = b"BM".to_vec();
        [all, 0, start].iter().for_each(|n| file.extend(n.to_le_bytes()));
        file.extend(dib);
        file
    })
}

/// Saves the picture on the clipboard into a folder. Returns its name.
pub fn paste_picture(inside: &Path) -> std::result::Result<String, String> {
    let (data, end) = match shell::clipboard(png_format()).filter(|d| d.starts_with(b"\x89PNG")) {
        Some(png) => (png, ".png"),
        None => {
            let dib = shell::clipboard(CF_DIB.0 as u32).and_then(|d| bmp(&d));
            (dib.ok_or("There is no picture on the clipboard.")?, ".bmp")
        }
    };
    let name = free_name(inside, "Picture", end);
    let mut file = std::fs::File::create_new(inside.join(&name)).map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut file, &data).map_err(|e| e.to_string())?;
    Ok(name)
}

// ---- checksums ----

/// The SHA-256 of a file. None if `go_on` says that nobody waits for it anymore.
pub fn checksum(path: &Path, go_on: impl Fn() -> bool) -> std::result::Result<Option<String>, String> {
    struct Hash(BCRYPT_HASH_HANDLE);
    impl Drop for Hash {
        fn drop(&mut self) {
            let _ = unsafe { BCryptDestroyHash(self.0) };
        }
    }
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hash = Hash(Default::default());
    let failed = |e: windows::core::Error| e.message();
    unsafe { BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut hash.0, None, None, 0) }.ok().map_err(failed)?;
    let mut some = vec![0; 4 << 20];
    loop {
        let count = file.read(&mut some).map_err(|e| e.to_string())?;
        if !go_on() {
            return Ok(None);
        }
        if count == 0 {
            break;
        }
        unsafe { BCryptHashData(hash.0, &some[..count], 0) }.ok().map_err(failed)?;
    }
    let mut sum = [0; 32];
    unsafe { BCryptFinishHash(hash.0, &mut sum, 0) }.ok().map_err(failed)?;
    Ok(Some(sum.iter().map(|b| format!("{b:02x}")).collect()))
}

/// The checksum on the clipboard, if one was copied, from a download page for example.
pub fn copied_checksum() -> Option<String> {
    let text = shell::clipboard_text()?.trim().to_lowercase();
    (text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())).then_some(text)
}

// ---- folders ----

/// "nas" for `\\nas`: another PC, not one of its shares.
pub fn server(folder: &Path) -> Option<String> {
    let text = folder.to_string_lossy();
    let name = text.strip_prefix(r"\\")?.trim_end_matches('\\');
    (!name.is_empty() && !name.contains(['\\', '/', '?']) && name != ".").then(|| name.into())
}

/// What another PC shares, apart from what is only there for administrators.
pub fn shares(folder: &Path, server: &str) -> std::result::Result<Vec<Item>, String> {
    let (mut data, mut count, mut all) = (std::ptr::null_mut(), 0, 0);
    let name = HSTRING::from(format!(r"\\{server}"));
    let code = unsafe { NetShareEnum(&name, 1, &mut data, MAX_PREFERRED_LENGTH, &mut count, &mut all, None) };
    let mut found = Vec::new();
    if !data.is_null() {
        let shares = unsafe { std::slice::from_raw_parts(data.cast::<SHARE_INFO_1>(), count as usize) };
        for share in shares {
            let name = unsafe { share.shi1_netname.to_string() }.unwrap_or_default();
            // the lowest bits: 0 is a folder, others are printers and the like
            if share.shi1_type.0 & 0xff == 0 && !name.is_empty() && !name.ends_with('$') {
                found.push(Item {
                    name,
                    folder_path: format!(r"\\{server}").into(),
                    folder: true,
                    size: None,
                    modified: 0,
                    attributes: FILE_ATTRIBUTE_DIRECTORY.0,
                    deleted: None,
                });
            }
        }
        unsafe { NetApiBufferFree(Some(data.cast_const().cast())) };
    }
    if code != 0 && found.is_empty() {
        let why =
            windows::core::Error::from_hresult(windows::Win32::Foundation::WIN32_ERROR(code).to_hresult()).message();
        return Err(format!("{} does not tell what it shares. {why}", folder.display()));
    }
    Ok(found)
}

/// The folders in one whose names begin like this, sorted, at most so many.
pub fn folders(inside: &Path, start: &str, most: usize) -> Vec<PathBuf> {
    let start = fold(start);
    let wanted = |e: &std::fs::DirEntry| {
        let is_folder = e.metadata().is_ok_and(|m| {
            let attributes = m.file_attributes();
            attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 && (attributes & HIDDEN == 0 || !start.is_empty())
        });
        is_folder && fold(&e.file_name().to_string_lossy()).starts_with(&start)
    };
    let entries = std::fs::read_dir(inside).into_iter().flatten().flatten();
    let mut found: Vec<PathBuf> = entries.filter(wanted).map(|e| e.path()).collect();
    shell::sort_by_name(&mut found, |p| p.file_name().unwrap_or_default());
    found.truncate(most);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksums_and_folders() {
        let top = std::env::temp_dir().join(format!("fast-files-extra-{}", std::process::id()));
        for name in ["Alpha 10", "alpha 2", "beta"] {
            std::fs::create_dir_all(top.join(name)).unwrap();
        }
        let file = top.join("alpha.txt");
        std::fs::write(&file, "abc").unwrap();
        let sum = checksum(&file, || true).unwrap().unwrap();
        assert_eq!(sum, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(checksum(&file, || false), Ok(None));
        assert!(checksum(&top.join("no"), || true).is_err());
        assert_eq!(folders(&top, "ALPHA", 9), [top.join("alpha 2"), top.join("Alpha 10")]);
        assert_eq!(folders(&top, "", 2).len(), 2);
        assert_eq!(shortcuts(&[file.clone(), top.join("beta")]).unwrap(), ["alpha.lnk", "beta.lnk"]);
        assert_eq!(shortcuts(std::slice::from_ref(&file)).unwrap(), ["alpha (2).lnk"]);
        // Windows may write the path with long names where ours has short ones
        let linked = crate::ops::linked_folder(&top.join("beta.lnk")).unwrap();
        assert_eq!(linked.canonicalize().unwrap(), top.join("beta").canonicalize().unwrap());
        std::fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn bitmaps() {
        let mut dib = vec![0u8; 40 + 16];
        dib[0] = 40;
        dib[14] = 32;
        let file = bmp(&dib).unwrap();
        assert_eq!((&file[..2], file[2] as usize, file[10], file.len()), (&b"BM"[..], 70, 54, 70));
        dib[16] = 3; // with masks
        assert_eq!(bmp(&dib).unwrap()[10], 66);
        dib[32..36].fill(255); // more colours than there are bytes
        assert!(bmp(&dib).is_none() && bmp(&dib[..20]).is_none());
    }

    #[test]
    fn servers() {
        assert_eq!(server(Path::new(r"\\nas")).as_deref(), Some("nas"));
        assert_eq!(server(Path::new(r"\\nas\")).as_deref(), Some("nas"));
        for no in [r"\\nas\films", r"\\?\C:\", r"\\.\", r"C:\", r"\\"] {
            assert!(server(Path::new(no)).is_none(), "{no}");
        }
    }
}
