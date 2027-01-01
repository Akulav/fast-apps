//! Reading a file as text, whatever it was written with, and writing it back the same way. A file is only replaced by a
//! new one that is complete.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::SystemTime;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Globalization::*;
use windows::Win32::Storage::FileSystem::*;
use windows::core::{BOOL, HSTRING, PCWSTR};

use crate::text::Text;

/// Every byte is a letter in it: nothing is lost.
const LATIN: u32 = 28591;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    /// With three bytes at the beginning that say so.
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    /// What Windows used before, one for each part of the world.
    Page(u32),
}

/// The ones to choose from.
pub const ENCODINGS: &[(Encoding, &str)] = &[
    (Encoding::Utf8, "UTF-8"),
    (Encoding::Utf8Bom, "UTF-8 with BOM"),
    (Encoding::Utf16Le, "UTF-16 LE"),
    (Encoding::Utf16Be, "UTF-16 BE"),
    (Encoding::Page(1252), "Western (1252)"),
    (Encoding::Page(1250), "Central European (1250)"),
    (Encoding::Page(1251), "Cyrillic (1251)"),
    (Encoding::Page(1253), "Greek (1253)"),
    (Encoding::Page(1254), "Turkish (1254)"),
    (Encoding::Page(932), "Japanese (Shift-JIS)"),
    (Encoding::Page(936), "Chinese (GBK)"),
    (Encoding::Page(949), "Korean (949)"),
];

impl Encoding {
    pub fn name(self) -> String {
        let known = ENCODINGS.iter().find(|e| e.0 == self).map(|e| e.1.to_string());
        known.unwrap_or_else(|| match self {
            Encoding::Page(LATIN) => "Latin-1".into(),
            Encoding::Page(page) => format!("Code page {page}"),
            _ => String::new(),
        })
    }

    /// For the file with the unsaved tabs.
    pub fn number(self) -> u32 {
        match self {
            Encoding::Utf8 => 0,
            Encoding::Utf8Bom => 1,
            Encoding::Utf16Le => 2,
            Encoding::Utf16Be => 3,
            Encoding::Page(page) => page,
        }
    }

    pub fn from_number(number: u32) -> Encoding {
        [Encoding::Utf8, Encoding::Utf8Bom, Encoding::Utf16Le, Encoding::Utf16Be]
            .get(number as usize)
            .copied()
            .unwrap_or(Encoding::Page(number))
    }
}

/// What a line ends with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ends {
    CrLf,
    Lf,
    /// As old Macs did. In memory it is `Lf`.
    Cr,
}

impl Ends {
    pub const ALL: [(Ends, &str); 3] =
        [(Ends::CrLf, "Windows (CRLF)"), (Ends::Lf, "Linux and Mac (LF)"), (Ends::Cr, "Old Mac (CR)")];

    pub fn name(self) -> &'static str {
        ["CRLF", "LF", "CR"][self as usize]
    }

    /// In memory.
    pub fn mark(self) -> &'static str {
        if self == Ends::CrLf { "\r\n" } else { "\n" }
    }

    /// A text with these ends, whatever it had.
    pub fn apply(self, text: &str) -> String {
        let plain = if text.contains('\r') { text.replace("\r\n", "\n").replace('\r', "\n") } else { text.to_string() };
        if self == Ends::CrLf { plain.replace('\n', "\r\n") } else { plain }
    }
}

/// Tells if a file was changed by somebody else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    written: u64,
    len: u64,
}

impl Stamp {
    pub fn of(path: &Path) -> Option<Stamp> {
        fs::metadata(path).ok().filter(|m| m.is_file()).map(|m| Stamp { written: m.last_write_time(), len: m.len() })
    }

    pub fn numbers(self) -> (u64, u64) {
        (self.written, self.len)
    }

    pub fn from_numbers(written: u64, len: u64) -> Stamp {
        Stamp { written, len }
    }
}

pub struct Loaded {
    pub text: Text,
    pub encoding: Encoding,
    pub ends: Ends,
    /// Not every line ends the same way.
    pub mixed: bool,
    pub damaged: bool,
    pub stamp: Option<Stamp>,
}

/// Reads a file. `encoding`: the user knows better.
pub fn read(path: &Path, encoding: Option<Encoding>) -> io::Result<Loaded> {
    let stamp = Stamp::of(path);
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len as usize + 1)
        .map_err(|_| io::Error::other("It is too large for the memory of this PC."))?;
    file.read_to_end(&mut bytes)?;
    Ok(Loaded { stamp, ..from_bytes(bytes, encoding) })
}

pub fn from_bytes(bytes: Vec<u8>, encoding: Option<Encoding>) -> Loaded {
    let encoding = encoding.unwrap_or_else(|| guess(&bytes));
    let (mut text, encoding, damaged) = decode(bytes, encoding);
    let (crlf, lf) = count_ends(text.as_bytes());
    let mut ends = if lf > crlf { Ends::Lf } else { Ends::CrLf };
    if crlf + lf == 0 && text.contains('\r') {
        ends = Ends::Cr;
        text = text.replace('\r', "\n");
    }
    Loaded { text: Text::new(text), encoding, ends, mixed: crlf > 0 && lf > 0, damaged, stamp: None }
}

/// How many lines end with CRLF, and how many with LF alone.
fn count_ends(bytes: &[u8]) -> (usize, usize) {
    memchr::memchr_iter(b'\n', bytes)
        .fold((0, 0), |(crlf, lf), at| if at > 0 && bytes[at - 1] == b'\r' { (crlf + 1, lf) } else { (crlf, lf + 1) })
}

fn guess(bytes: &[u8]) -> Encoding {
    match bytes {
        [0xef, 0xbb, 0xbf, ..] => return Encoding::Utf8Bom,
        [0xff, 0xfe, ..] => return Encoding::Utf16Le,
        [0xfe, 0xff, ..] => return Encoding::Utf16Be,
        _ => {}
    }
    // UTF-16 without a mark: nearly every second byte of a western text is nothing
    let part = &bytes[..bytes.len().min(4096) & !1];
    if part.len() >= 4 && bytes.len().is_multiple_of(2) {
        let nothing = |odd: usize| part.iter().skip(odd).step_by(2).filter(|b| **b == 0).count() * 10;
        let (even, odd, half) = (nothing(0), nothing(1), part.len() / 2);
        if odd > half * 7 && even < half {
            return Encoding::Utf16Le;
        }
        if even > half * 7 && odd < half {
            return Encoding::Utf16Be;
        }
    }
    if std::str::from_utf8(bytes).is_ok() { Encoding::Utf8 } else { Encoding::Page(own_page()) }
}

/// The one Windows uses for old programs here.
fn own_page() -> u32 {
    match unsafe { GetACP() } {
        CP_UTF8 => 1252,
        page => page,
    }
}

/// The text, what it was read as, and if something in it could not be read.
fn decode(bytes: Vec<u8>, encoding: Encoding) -> (String, Encoding, bool) {
    match encoding {
        Encoding::Utf8 | Encoding::Utf8Bom => {
            let mut bytes = bytes;
            let marked = bytes.starts_with(&[0xef, 0xbb, 0xbf]);
            if marked {
                bytes.drain(..3);
            }
            let encoding = if marked { Encoding::Utf8Bom } else { Encoding::Utf8 };
            match String::from_utf8(bytes) {
                Ok(text) => (text, encoding, false),
                Err(e) => (String::from_utf8_lossy(e.as_bytes()).into_owned(), encoding, true),
            }
        }
        Encoding::Utf16Le | Encoding::Utf16Be => {
            let big = encoding == Encoding::Utf16Be;
            let (pairs, rest) = bytes.as_chunks::<2>();
            let units = pairs.iter().map(|p| if big { u16::from_be_bytes(*p) } else { u16::from_le_bytes(*p) });
            let mut damaged = !rest.is_empty();
            let skip = units.clone().next() == Some(0xfeff);
            let text = char::decode_utf16(units.skip(skip as usize))
                .map(|c| {
                    c.unwrap_or_else(|_| {
                        damaged = true;
                        char::REPLACEMENT_CHARACTER
                    })
                })
                .collect();
            (text, encoding, damaged)
        }
        Encoding::Page(page) => {
            if let Some(text) = from_page(&bytes, page) {
                // the same must come out again, or saving would change what nobody touched
                if to_page(&text, page).is_some_and(|again| again == bytes) {
                    return (text, encoding, false);
                }
            }
            (bytes.iter().map(|b| *b as char).collect(), Encoding::Page(LATIN), false)
        }
    }
}

/// Windows takes no more than two gigabytes at once.
fn from_page(bytes: &[u8], page: u32) -> Option<String> {
    if page == LATIN {
        return Some(bytes.iter().map(|b| *b as char).collect());
    }
    if bytes.is_empty() {
        return Some(String::new());
    }
    i32::try_from(bytes.len()).ok()?;
    unsafe {
        let long = MultiByteToWideChar(page, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, None);
        let mut units = vec![0u16; usize::try_from(long).ok().filter(|l| *l > 0)?];
        (MultiByteToWideChar(page, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, Some(&mut units)) == long).then_some(())?;
        String::from_utf16(&units).ok()
    }
}

/// None if a letter doesn't exist there.
fn to_page(text: &str, page: u32) -> Option<Vec<u8>> {
    if page == LATIN {
        return text.chars().map(|c| u8::try_from(c as u32).ok()).collect();
    }
    if text.is_empty() {
        return Some(Vec::new());
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    i32::try_from(units.len()).ok()?;
    let mut wrong = BOOL(0);
    unsafe {
        let long = WideCharToMultiByte(page, WC_NO_BEST_FIT_CHARS, &units, None, None, None);
        let mut bytes = vec![0u8; usize::try_from(long).ok().filter(|l| *l > 0)?];
        let done =
            WideCharToMultiByte(page, WC_NO_BEST_FIT_CHARS, &units, Some(&mut bytes), None, Some(&raw mut wrong));
        (done == long && !wrong.as_bool()).then_some(bytes)
    }
}

pub enum Fault {
    /// Letters that don't exist in the encoding.
    Letters,
    Io(io::Error),
}

impl From<io::Error> for Fault {
    fn from(e: io::Error) -> Fault {
        Fault::Io(e)
    }
}

/// What is written for a text: in parts, as most of a large one is there already.
fn encode<'a>(text: &'a Text, encoding: Encoding, ends: Ends) -> Result<Vec<std::borrow::Cow<'a, [u8]>>, Fault> {
    let plain = matches!(encoding, Encoding::Utf8 | Encoding::Utf8Bom);
    if plain && ends != Ends::Cr {
        let mark: &[u8] = if encoding == Encoding::Utf8Bom { &[0xef, 0xbb, 0xbf] } else { &[] };
        return Ok([mark].into_iter().chain(text.parts()).map(Into::into).collect());
    }
    let mut words = text.string(0..text.len());
    if ends == Ends::Cr {
        words = words.replace("\r\n", "\r").replace('\n', "\r");
    }
    let units = || "\u{feff}".encode_utf16().chain(words.encode_utf16());
    let bytes = match encoding {
        Encoding::Utf8 => words.into_bytes(),
        Encoding::Utf8Bom => [&[0xef, 0xbb, 0xbf], words.as_bytes()].concat(),
        Encoding::Utf16Le => units().flat_map(u16::to_le_bytes).collect(),
        Encoding::Utf16Be => units().flat_map(u16::to_be_bytes).collect(),
        Encoding::Page(page) => to_page(&words, page).ok_or(Fault::Letters)?,
    };
    Ok(vec![bytes.into()])
}

/// Writes a text into a file. Until all of it is on the disk, the old one stays as it is.
pub fn write(path: &Path, text: &Text, encoding: Encoding, ends: Ends) -> Result<Option<Stamp>, Fault> {
    let parts = encode(text, encoding, ends)?;
    // a link leads to the file that is meant
    let target = match fs::canonicalize(path) {
        Ok(real) if fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()) => real,
        _ => path.to_path_buf(),
    };
    let fill = |mut file: File| -> io::Result<()> {
        let mut long = 0;
        for part in &parts {
            file.write_all(part)?;
            long += part.len() as u64;
        }
        file.set_len(long)?;
        file.sync_all()
    };
    let new = |place: &Path| File::options().write(true).create_new(true).open(place);
    if !target.exists() {
        fill(new(&target)?)?;
        return Ok(Stamp::of(path));
    }
    if fs::metadata(&target)?.permissions().readonly() {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
    }
    let over = || File::options().write(true).open(&target);
    let beside = beside(&target);
    let Ok(file) = new(&beside) else {
        // a folder in which no new file may be made, such as that of the hosts file
        fill(over()?)?;
        return Ok(Stamp::of(path));
    };
    if let Err(e) = fill(file) {
        // no room: writing over the old one would lose both
        let _ = fs::remove_file(&beside);
        return Err(e.into());
    }
    // other names of the same file would go on showing the old one
    if links(&target) > 1 || replace(&target, &beside).is_err() {
        let file = over().inspect_err(|_| {
            let _ = fs::remove_file(&beside);
        })?;
        fill(file).map_err(|e| io::Error::other(format!("{e} What you wrote is in {}.", beside.display())))?;
        let _ = fs::remove_file(&beside);
    }
    Ok(Stamp::of(path))
}

/// A name for the new file until it takes the old one's place.
fn beside(target: &Path) -> PathBuf {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |t| t.subsec_nanos());
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{:x}{time:x}{}.tmp", std::process::id(), COUNT.fetch_add(1, Relaxed)));
    target.with_file_name(name)
}

/// The new file takes the old one's place, with its permissions and everything else Windows knows about it.
fn replace(target: &Path, new: &Path) -> windows::core::Result<()> {
    let (target, new) = (HSTRING::from(target), HSTRING::from(new));
    unsafe { ReplaceFileW(&target, &new, PCWSTR::null(), REPLACE_FILE_FLAGS(0), None, None) }
}

/// How many names a file has.
fn links(path: &Path) -> u32 {
    let Ok(file) = File::open(path) else { return 1 };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    match unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) } {
        Ok(()) => info.nNumberOfLinks,
        Err(_) => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(text: &str, encoding: Encoding, ends: Ends) -> Option<Vec<u8>> {
        let text = Text::from(text);
        encode(&text, encoding, ends).ok().map(|parts| parts.concat())
    }

    /// What is read and written again is the same, byte for byte.
    #[test]
    fn nothing_changes() {
        let utf16: Vec<u8> = "\u{feff}ä\r\nb\u{1F600}".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let big: Vec<u8> = "\u{feff}one\n".encode_utf16().flat_map(u16::to_be_bytes).collect();
        let all: [(&[u8], Encoding, Ends); 9] = [
            (b"", Encoding::Utf8, Ends::CrLf),
            (b"a\r\nb\r\n", Encoding::Utf8, Ends::CrLf),
            (b"a\nb\r\nc\n", Encoding::Utf8, Ends::Lf),
            (b"a\rb\r", Encoding::Utf8, Ends::Cr),
            (b"\xef\xbb\xbfx\n", Encoding::Utf8Bom, Ends::Lf),
            (&utf16, Encoding::Utf16Le, Ends::CrLf),
            (&big, Encoding::Utf16Be, Ends::Lf),
            (b"caf\xe9 \x81\x8d\n", Encoding::Page(own_page()), Ends::Lf),
            (b"\x00\x01\xff\xfe\x80", Encoding::Page(own_page()), Ends::CrLf),
        ];
        for (bytes, encoding, ends) in all {
            let read = from_bytes(bytes.to_vec(), None);
            assert!(
                (read.encoding, read.ends, read.damaged) == (encoding, ends, false)
                    || read.encoding == Encoding::Page(LATIN),
                "{bytes:?} {:?}",
                read.encoding
            );
            let words = read.text.string(0..read.text.len());
            assert_eq!(written(&words, read.encoding, read.ends).unwrap(), bytes, "{encoding:?}");
        }
    }

    #[test]
    fn guessing() {
        let plain: Vec<u8> = "no mark here".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(guess(&plain), Encoding::Utf16Le);
        let big: Vec<u8> = "no mark here".encode_utf16().flat_map(u16::to_be_bytes).collect();
        assert_eq!(guess(&big), Encoding::Utf16Be);
        assert!(from_bytes(b"\xff\xfea\0b".to_vec(), None).damaged);
        assert!(from_bytes(b"a\xffb".to_vec(), Some(Encoding::Utf8)).damaged);
        assert!(from_bytes(b"a\nb\r\n".to_vec(), None).mixed);
        for encoding in ENCODINGS {
            assert_eq!(Encoding::from_number(encoding.0.number()), encoding.0);
        }
        assert_eq!(written("日本", Encoding::Page(932), Ends::Lf).unwrap(), b"\x93\xfa\x96\x7b");
        assert!(written("日本", Encoding::Page(1252), Ends::Lf).is_none());
    }

    #[test]
    fn saving() {
        let folder = std::env::temp_dir().join(format!("fast-notepad-test-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let (path, other) = (folder.join("a.txt"), folder.join("b.txt"));
        let save = |words: &str| write(&path, &Text::from(words), Encoding::Utf8, Ends::Lf).is_ok();
        assert!(save("first, and longer"));
        fs::write(folder.join("a.txt:note"), "kept").unwrap();
        let stamp = Stamp::of(&path);
        assert!(save("second"));
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_ne!(Stamp::of(&path), stamp);
        assert_eq!(fs::read_to_string(folder.join("a.txt:note")).unwrap(), "kept");
        // another name of the same file says the same afterwards
        fs::hard_link(&path, &other).unwrap();
        assert!(save("third"));
        assert_eq!(fs::read(&other).unwrap(), b"third");
        // protected: nothing happens to it, and nothing is left behind
        let mut rights = fs::metadata(&path).unwrap().permissions();
        rights.set_readonly(true);
        fs::set_permissions(&path, rights.clone()).unwrap();
        assert!(!save("fourth"));
        assert_eq!(fs::read(&path).unwrap(), b"third");
        #[allow(clippy::permissions_set_readonly_false)]
        rights.set_readonly(false);
        fs::set_permissions(&path, rights).unwrap();
        // somebody has it open and lets nobody write
        use std::os::windows::fs::OpenOptionsExt;
        let held = File::options().read(true).share_mode(1).open(&path).unwrap();
        assert!(!save("fifth"));
        drop(held);
        assert_eq!(fs::read(&path).unwrap(), b"third");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        fs::remove_dir_all(&folder).unwrap();
    }
}
