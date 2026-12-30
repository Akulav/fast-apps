//! Talking to the search service over a named pipe. Each message is its length (4 bytes) and then its fields.

use std::fs::File;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Pipes::{GetNamedPipeServerSessionId, PeekNamedPipe, WaitNamedPipeW};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::core::HSTRING;

use crate::text;

/// A copy built with FAST_SEARCH_PIPE set has its own, to try things out next to the installed service.
pub const PIPE: &str = match option_env!("FAST_SEARCH_PIPE") {
    Some(name) => name,
    None => r"\\.\pipe\Akulav.FastSearch",
};
/// In place of a percentage nobody knows.
pub const UNKNOWN: u8 = 255;
/// No question is longer than this, and no answer than that.
pub const MAX_REQUEST: usize = 1 << 17;
const MAX_REPLY: usize = 64 << 20;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sort {
    /// The best match first.
    Rank,
    Name,
    Path,
    Size,
    Modified,
}

#[derive(Debug, PartialEq)]
pub enum Request {
    Status,
    /// `folder`: only below it; empty for everywhere.
    Search {
        query: String,
        folder: String,
        sort: Sort,
        descending: bool,
        limit: u32,
    },
    /// How large the folders in a folder are.
    Sizes {
        folder: String,
    },
    /// What fills a folder: its largest contents, at most `limit` files and folders.
    Tree {
        folder: String,
        limit: u32,
    },
    /// Since 2.2: everything in a folder, counted. An older service hangs up instead of answering.
    Count {
        folder: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub version: String,
    pub files: u64,
    pub folders: u64,
    /// The memory the service keeps for itself, in bytes.
    pub memory: u64,
    /// The drives that can be searched, and those still being read.
    pub ready: Vec<String>,
    pub reading: Vec<String>,
    /// How long reading them took, in milliseconds.
    pub took: u32,
    // ---- since 2.1. A service that was not updated yet leaves these out. ----
    /// How far each drive in `reading` is, in percent, or UNKNOWN.
    pub progress: Vec<u8>,
    /// The processor time the service used so far, in milliseconds.
    pub processor: u64,
    /// Not sent: the part of the whole processor it uses now, in percent, once it was asked twice.
    pub load: Option<f32>,
}

impl Status {
    /// "281 MB of memory and 0.1 % of the processor"
    pub fn uses(&self) -> String {
        let memory = format!("{} of memory", text::size(self.memory));
        self.load.map_or(memory.clone(), |l| format!("{memory} and {l:.1} % of the processor"))
    }

    pub fn describe(&self) -> String {
        let reading = self.reading.join(", ");
        if self.ready.is_empty() {
            return if reading.is_empty() { "On, but found no drive.".into() } else { format!("Reading {reading}…") };
        }
        let mut words = format!(
            "On. {} files and {} folders on {}, using {}.",
            text::count(self.files),
            text::count(self.folders),
            self.ready.join(", "),
            self.uses()
        );
        if !reading.is_empty() {
            words += &format!(" Still reading {reading}…");
        }
        words
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub path: String,
    pub folder: bool,
    pub size: u64,
    /// 100 ns since 1601.
    pub modified: u64,
    pub attributes: u32,
}

/// A file or folder and the space it takes on the disk.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    pub name: String,
    pub folder: bool,
    pub size: u64,
    pub files: u64,
    /// The largest ones, by size. What is left out makes up the rest of `size`.
    pub children: Vec<Node>,
}

#[derive(Debug, PartialEq)]
pub enum Reply {
    Status(Status),
    Found {
        total: u64,
        items: Vec<Item>,
    },
    /// Names of folders, and the bytes in them.
    Sizes(Vec<(String, u64)>),
    Tree(Node),
    /// Every name counts, as in Explorer: a file with two names in the folder counts twice.
    Count {
        files: u64,
        folders: u64,
        size: u64,
    },
    /// Said to the user as it is.
    Failed(String),
}

// ---- fields ----

#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn byte(&mut self, v: u8) {
        self.0.push(v);
    }
    fn number(&mut self, v: u64) {
        self.0.extend(v.to_le_bytes());
    }
    fn text(&mut self, v: &str) {
        self.0.extend((v.len() as u32).to_le_bytes());
        self.0.extend(v.as_bytes());
    }
    fn many<T>(&mut self, items: &[T], write: impl Fn(&mut Out, &T)) {
        self.0.extend((items.len() as u32).to_le_bytes());
        items.iter().for_each(|i| write(self, i));
    }
}

struct In<'a>(&'a [u8]);

impl<'a> In<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }
    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn number(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn count(&mut self) -> Option<usize> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?) as usize)
    }
    fn text(&mut self) -> Option<String> {
        let count = self.count()?;
        String::from_utf8(self.take(count)?.into()).ok()
    }
    fn many<T>(&mut self, read: impl Fn(&mut In<'a>) -> Option<T>) -> Option<Vec<T>> {
        // grows as items arrive: a wrong count can't ask for memory
        let count = self.count()?;
        (0..count).map(|_| read(self)).collect()
    }
}

const SORTS: [Sort; 5] = [Sort::Rank, Sort::Name, Sort::Path, Sort::Size, Sort::Modified];

impl Request {
    pub fn encode(&self) -> Vec<u8> {
        let mut o = Out::default();
        match self {
            Request::Status => o.byte(0),
            Request::Search { query, folder, sort, descending, limit } => {
                o.byte(1);
                o.text(query);
                o.text(folder);
                o.byte(*sort as u8);
                o.byte(*descending as u8);
                o.number(*limit as u64);
            }
            Request::Sizes { folder } => {
                o.byte(2);
                o.text(folder);
            }
            Request::Tree { folder, limit } => {
                o.byte(3);
                o.text(folder);
                o.number(*limit as u64);
            }
            Request::Count { folder } => {
                o.byte(4);
                o.text(folder);
            }
        }
        o.0
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        let mut i = In(data);
        Some(match i.byte()? {
            0 => Request::Status,
            1 => Request::Search {
                query: i.text()?,
                folder: i.text()?,
                sort: *SORTS.get(i.byte()? as usize)?,
                descending: i.byte()? != 0,
                limit: i.number()? as u32,
            },
            2 => Request::Sizes { folder: i.text()? },
            3 => Request::Tree { folder: i.text()?, limit: i.number()? as u32 },
            4 => Request::Count { folder: i.text()? },
            _ => return None,
        })
    }
}

fn write_node(o: &mut Out, n: &Node) {
    o.text(&n.name);
    o.byte(n.folder as u8);
    o.number(n.size);
    o.number(n.files);
    o.many(&n.children, write_node);
}

fn read_node(i: &mut In, depth: u32) -> Option<Node> {
    if depth > 200 {
        return None;
    }
    let (name, folder, size, files) = (i.text()?, i.byte()? != 0, i.number()?, i.number()?);
    Some(Node { name, folder, size, files, children: i.many(|i| read_node(i, depth + 1))? })
}

impl Reply {
    pub fn encode(&self) -> Vec<u8> {
        let mut o = Out::default();
        match self {
            Reply::Status(s) => {
                o.byte(0);
                o.text(&s.version);
                [s.files, s.folders, s.memory, s.took as u64].into_iter().for_each(|n| o.number(n));
                o.many(&s.ready, |o, d| o.text(d));
                o.many(&s.reading, |o, d| o.text(d));
                // new things only at the end: apps and service can be of different versions
                o.many(&s.progress, |o, p| o.byte(*p));
                o.number(s.processor);
            }
            Reply::Found { total, items } => {
                o.byte(1);
                o.number(*total);
                o.many(items, |o, i| {
                    o.text(&i.path);
                    o.byte(i.folder as u8);
                    [i.size, i.modified, i.attributes as u64].into_iter().for_each(|n| o.number(n));
                });
            }
            Reply::Sizes(sizes) => {
                o.byte(2);
                o.many(sizes, |o, (name, size)| {
                    o.text(name);
                    o.number(*size);
                });
            }
            Reply::Tree(node) => {
                o.byte(3);
                write_node(&mut o, node);
            }
            Reply::Failed(why) => {
                o.byte(4);
                o.text(why);
            }
            Reply::Count { files, folders, size } => {
                o.byte(5);
                [files, folders, size].into_iter().for_each(|n| o.number(*n));
            }
        }
        o.0
    }

    pub fn decode(data: &[u8]) -> Option<Self> {
        let mut i = In(data);
        Some(match i.byte()? {
            0 => {
                let version = i.text()?;
                let (files, folders, memory, took) = (i.number()?, i.number()?, i.number()?, i.number()? as u32);
                let (ready, reading) = (i.many(In::text)?, i.many(In::text)?);
                let progress = i.many(In::byte).unwrap_or_default();
                let processor = i.number().unwrap_or(0);
                Reply::Status(Status {
                    version,
                    files,
                    folders,
                    memory,
                    took,
                    ready,
                    reading,
                    progress,
                    processor,
                    load: None,
                })
            }
            1 => Reply::Found {
                total: i.number()?,
                items: i.many(|i| {
                    Some(Item {
                        path: i.text()?,
                        folder: i.byte()? != 0,
                        size: i.number()?,
                        modified: i.number()?,
                        attributes: i.number()? as u32,
                    })
                })?,
            },
            2 => Reply::Sizes(i.many(|i| Some((i.text()?, i.number()?)))?),
            3 => Reply::Tree(read_node(&mut i, 0)?),
            4 => Reply::Failed(i.text()?),
            5 => Reply::Count { files: i.number()?, folders: i.number()?, size: i.number()? },
            _ => return None,
        })
    }
}

// ---- messages ----

pub fn send(to: &mut impl Write, message: &[u8]) -> Result<()> {
    let mut data = Vec::with_capacity(message.len() + 4);
    data.extend((message.len() as u32).to_le_bytes());
    data.extend(message);
    to.write_all(&data)
}

pub fn receive(from: &mut impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut length = [0; 4];
    from.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > limit {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut data = Vec::new();
    from.take(length as u64).read_to_end(&mut data)?;
    if data.len() < length { Err(ErrorKind::UnexpectedEof.into()) } else { Ok(data) }
}

/// A connection to the service. One question at a time.
pub struct Client {
    pipe: File,
}

impl Client {
    pub fn connect() -> Result<Self> {
        let name = HSTRING::from(PIPE);
        let open = || unsafe {
            let access = (GENERIC_READ | GENERIC_WRITE).0;
            // the service acts as this user to find out which folders they may see
            let flags = SECURITY_SQOS_PRESENT | SECURITY_IMPERSONATION;
            CreateFileW(&name, access, FILE_SHARE_NONE, None, OPEN_EXISTING, flags, None)
        };
        let handle = open().or_else(|e| {
            // all taken: wait for one a moment
            unsafe { WaitNamedPipeW(&name, 500) }.ok().map_err(|_| e)?;
            open()
        });
        let pipe = unsafe { File::from_raw_handle(handle.map_err(Error::other)?.0) };
        // another user's program can't pose as the service: it runs in session 0, where users have no programs
        // (asked of the pipe: users may not look at a process of the system)
        let (mut theirs, mut ours) = (u32::MAX, 0);
        unsafe {
            let _ = GetNamedPipeServerSessionId(HANDLE(pipe.as_raw_handle()), &mut theirs);
            let _ = ProcessIdToSessionId(GetCurrentProcessId(), &mut ours);
        }
        if theirs != 0 && theirs != ours {
            return Err(ErrorKind::PermissionDenied.into());
        }
        Ok(Client { pipe })
    }

    pub fn ask(&mut self, request: &Request) -> Result<Reply> {
        self.ask_within(request, Duration::from_secs(20))
    }

    /// Gives up after a while. The connection is of no use then.
    fn ask_within(&mut self, request: &Request, most: Duration) -> Result<Reply> {
        send(&mut self.pipe, &request.encode())?;
        answered(&self.pipe, most)?;
        let reply = receive(&mut self.pipe, MAX_REPLY)?;
        Reply::decode(&reply).ok_or_else(|| ErrorKind::InvalidData.into())
    }
}

/// Waits until something can be read. Reading alone would wait for ever if the service hangs.
fn answered(pipe: &File, most: Duration) -> Result<()> {
    let (started, mut there) = (Instant::now(), 0);
    loop {
        unsafe { PeekNamedPipe(HANDLE(pipe.as_raw_handle()), None, 0, None, Some(&mut there), None) }
            .map_err(Error::other)?;
        match started.elapsed() {
            _ if there > 0 => return Ok(()),
            e if e > most => return Err(ErrorKind::TimedOut.into()),
            // most answers take a fraction of a millisecond
            e if e.as_micros() < 500 => std::thread::yield_now(),
            e => std::thread::sleep((e / 16).min(Duration::from_millis(50))),
        }
    }
}

/// Asks once, on a new connection.
pub fn ask(request: &Request) -> Result<Reply> {
    Client::connect()?.ask(request)
}

pub fn status() -> Option<Status> {
    static LAST: Mutex<Option<(Instant, u64, Option<f32>)>> = Mutex::new(None);
    // the tray icon asks this on its window's thread
    let asked = Client::connect().and_then(|mut c| c.ask_within(&Request::Status, Duration::from_secs(2)));
    let Ok(Reply::Status(mut status)) = asked else { return None };
    if status.processor > 0 {
        let mut last = LAST.lock().unwrap();
        match &*last {
            // two questions right after each other say nothing
            Some((at, _, load)) if at.elapsed().as_millis() < 500 => status.load = *load,
            before => {
                status.load = before.filter(|b| b.1 <= status.processor).map(|(at, used, _)| {
                    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
                    (status.processor - used) as f32 / at.elapsed().as_millis() as f32 / cores * 100.0
                });
                *last = Some((Instant::now(), status.processor, status.load));
            }
        }
    }
    Some(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_that_hangs() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        let reader = File::from(std::os::windows::io::OwnedHandle::from(reader));
        let short = Duration::from_millis(30);
        assert_eq!(answered(&reader, short).unwrap_err().kind(), ErrorKind::TimedOut);
        writer.write_all(b"x").unwrap();
        answered(&reader, short).unwrap();
        drop((writer, (&reader).read(&mut [0]).unwrap()));
        assert_ne!(answered(&reader, short).unwrap_err().kind(), ErrorKind::TimedOut);
    }

    #[test]
    fn messages_survive() {
        let folder = "C:\\Ü".to_string();
        for request in [
            Request::Status,
            Request::Search { query: "a".into(), folder: folder.clone(), sort: Sort::Size, descending: true, limit: 9 },
            Request::Sizes { folder: folder.clone() },
            Request::Tree { folder: folder.clone(), limit: 7 },
            Request::Count { folder },
        ] {
            assert_eq!(Request::decode(&request.encode()), Some(request));
        }
        let leaf = Node { name: "x".into(), size: 5, files: 1, ..Default::default() };
        let item = Item { path: "C:\\a".into(), size: 1, modified: 2, attributes: 3, folder: true };
        for reply in [
            Reply::Status(Status { reading: vec!["C:".into()], progress: vec![7, UNKNOWN], ..Default::default() }),
            Reply::Found { total: 5, items: vec![item] },
            Reply::Sizes(vec![("a".into(), 1)]),
            Reply::Tree(Node { children: vec![leaf.clone(), leaf], folder: true, ..Default::default() }),
            Reply::Failed("no".into()),
            Reply::Count { files: 1, folders: 2, size: 3 },
        ] {
            let data = reply.encode();
            // cut off anywhere it is refused, not misread
            let old = if matches!(reply, Reply::Status(_)) { data.len() - 14 } else { data.len() };
            assert!((0..old).all(|n| Reply::decode(&data[..n]).is_none()));
            assert_eq!(Reply::decode(&data), Some(reply));
        }
    }

    /// An app that was updated must still understand the older service, to offer its update.
    #[test]
    fn the_service_of_2_0() {
        let status = Status { version: "2.0.0".into(), files: 7, ready: vec!["C:".into()], ..Default::default() };
        let data = Reply::Status(status.clone()).encode();
        assert_eq!(Reply::decode(&data[..data.len() - 12]), Some(Reply::Status(status)));
    }

    #[test]
    fn wrong_lengths() {
        assert!(receive(&mut &[255, 255, 255, 255, 0][..], 100).is_err());
        assert!(receive(&mut &[5, 0, 0, 0, 1][..], 100).is_err());
        // a count of four billion items, and none there
        assert!(Reply::decode(&[2, 255, 255, 255, 255]).is_none());
    }
}
