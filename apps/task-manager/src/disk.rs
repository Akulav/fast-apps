//! Disks: how busy they are, how warm, and how much of their life is used up. Their handles can neither read nor write:
//! they only answer questions, and need no administrator.

use std::ffi::c_void;
use std::mem::offset_of;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::Storage::Nvme::NVME_HEALTH_INFO_LOG;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::*;
use windows::core::HSTRING;

/// What an SSD writes down about itself.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Health {
    pub temperature: Option<f32>,
    /// How much of what the maker promises is written already, in percent. Can go beyond 100.
    pub used: Option<u8>,
    /// Blocks in reserve, in percent.
    pub spare: Option<u8>,
    pub written: Option<u64>,
    pub read: Option<u64>,
    pub hours: Option<u64>,
    pub starts: Option<u64>,
    /// Data that could not be read or written.
    pub errors: Option<u64>,
    /// The disk itself says that something is wrong.
    pub warning: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Disk {
    pub number: u32,
    pub name: String,
    /// "C:, D:"
    pub letters: String,
    pub size: u64,
    pub ssd: bool,
    /// "NVMe", "SATA", "USB"
    pub bus: &'static str,
    /// The part of the time it had something to do, in percent.
    pub active: f32,
    /// Bytes per second.
    pub read: f64,
    pub written: f64,
    /// How long it took to answer, in milliseconds.
    pub response: f32,
    pub health: Health,
}

struct Handle(HANDLE);

unsafe impl Send for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn open(name: &str) -> Option<Handle> {
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    let none = FILE_FLAGS_AND_ATTRIBUTES(0);
    // access 0: only for questions
    unsafe { CreateFileW(&HSTRING::from(name), 0, share, None, OPEN_EXISTING, none, None) }.ok().map(Handle)
}

/// Asks, with `question` as the input. Returns how many bytes of `answer` were filled.
fn ask<Q>(handle: &Handle, code: u32, question: Option<&Q>, answer: &mut [u64]) -> Option<usize> {
    let mut returned = 0;
    let input = question.map(|q| (q as *const Q).cast::<c_void>());
    let (input_size, size) = (if question.is_some() { size_of::<Q>() as u32 } else { 0 }, size_of_val(answer) as u32);
    let to = Some(answer.as_mut_ptr().cast());
    unsafe { DeviceIoControl(handle.0, code, input, input_size, to, size, Some(&mut returned), None) }.ok()?;
    Some(returned as usize)
}

fn property(id: STORAGE_PROPERTY_ID) -> STORAGE_PROPERTY_QUERY {
    STORAGE_PROPERTY_QUERY { PropertyId: id, QueryType: PropertyStandardQuery, ..Default::default() }
}

struct Watched {
    handle: Handle,
    before: Option<DISK_PERFORMANCE>,
    disk: Disk,
}

pub struct Disks {
    disks: Vec<Watched>,
    /// The drive letters when the disks were listed: others mean that a disk came or went.
    letters: u32,
    looks: u32,
}

/// Which disk each drive letter is on.
fn letters() -> Vec<(u32, String)> {
    let mask = unsafe { GetLogicalDrives() };
    let letters = (0..26u8).filter(|i| mask >> i & 1 == 1).map(|i| format!("{}:", (b'A' + i) as char));
    let mut found = Vec::new();
    for letter in letters {
        const FIXED_OR_REMOVABLE: std::ops::RangeInclusive<u32> = 2..=3;
        // a network drive that sleeps would hold everything up
        if !FIXED_OR_REMOVABLE.contains(&unsafe { GetDriveTypeW(&HSTRING::from(format!("{letter}\\"))) }) {
            continue;
        }
        let Some(handle) = open(&format!(r"\\.\{letter}")) else { continue };
        let mut answer = [0u64; 64];
        let length = ask::<()>(&handle, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, None, &mut answer).unwrap_or(0);
        if length >= size_of::<VOLUME_DISK_EXTENTS>() {
            let extents = unsafe { &*answer.as_ptr().cast::<VOLUME_DISK_EXTENTS>() };
            found.push((extents.Extents[0].DiskNumber, letter));
        }
    }
    found
}

fn text_at(answer: &[u64], length: usize, offset: u32) -> String {
    let bytes = unsafe { std::slice::from_raw_parts(answer.as_ptr().cast::<u8>(), length) };
    let text = bytes.get(offset as usize..).filter(|_| offset > 0).unwrap_or_default();
    let end = text.iter().position(|b| *b == 0).unwrap_or(text.len());
    String::from_utf8_lossy(&text[..end]).trim().to_string()
}

#[allow(non_upper_case_globals)] // Windows' names
fn describe(number: u32, handle: &Handle, letters: &[(u32, String)]) -> Disk {
    let mut disk = Disk { number, ..Default::default() };
    let mine: Vec<&str> = letters.iter().filter(|l| l.0 == number).map(|l| l.1.as_str()).collect();
    disk.letters = mine.join(", ");
    let mut answer = [0u64; 256];
    if let Some(length) = ask(handle, IOCTL_STORAGE_QUERY_PROPERTY, Some(&property(StorageDeviceProperty)), &mut answer)
        && length >= size_of::<STORAGE_DEVICE_DESCRIPTOR>()
    {
        let d = unsafe { &*answer.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>() };
        let (maker, model) = (text_at(&answer, length, d.VendorIdOffset), text_at(&answer, length, d.ProductIdOffset));
        disk.name = format!("{maker} {model}").trim().to_string();
        disk.bus = match d.BusType {
            BusTypeNvme => "NVMe",
            BusTypeSata | BusTypeAta => "SATA",
            BusTypeUsb => "USB",
            BusTypeSd | BusTypeMmc => "Card",
            BusTypeVirtual | BusTypeFileBackedVirtual => "Virtual",
            _ => "",
        };
    }
    let seek = property(StorageDeviceSeekPenaltyProperty);
    if ask(handle, IOCTL_STORAGE_QUERY_PROPERTY, Some(&seek), &mut answer).is_some() {
        disk.ssd = unsafe { &*answer.as_ptr().cast::<DEVICE_SEEK_PENALTY_DESCRIPTOR>() }.IncursSeekPenalty == 0;
    }
    if ask::<()>(handle, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, None, &mut answer).is_some() {
        disk.size = unsafe { &*answer.as_ptr().cast::<DISK_GEOMETRY_EX>() }.DiskSize as u64;
    }
    if disk.name.is_empty() {
        disk.name = format!("Disk {number}");
    }
    disk
}

/// The health page every NVMe disk has.
fn nvme_health(handle: &Handle) -> Option<Health> {
    // the question goes in front of the room for the answer, which the disk's own page follows
    #[repr(C)]
    struct Ask {
        id: STORAGE_PROPERTY_ID,
        kind: STORAGE_QUERY_TYPE,
        protocol: STORAGE_PROTOCOL_SPECIFIC_DATA,
    }
    let start = offset_of!(STORAGE_PROTOCOL_DATA_DESCRIPTOR, ProtocolSpecificData);
    const HEALTH_PAGE: u32 = 2;
    const EVERYTHING: u32 = 0xffff_ffff;
    let question = Ask {
        id: StorageDeviceProtocolSpecificProperty,
        kind: PropertyStandardQuery,
        protocol: STORAGE_PROTOCOL_SPECIFIC_DATA {
            ProtocolType: ProtocolTypeNvme,
            DataType: NVMeDataTypeLogPage.0 as u32,
            ProtocolDataRequestValue: HEALTH_PAGE,
            ProtocolDataRequestSubValue: 0,
            ProtocolDataOffset: size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>() as u32,
            ProtocolDataLength: size_of::<NVME_HEALTH_INFO_LOG>() as u32,
            ProtocolDataRequestSubValue3: EVERYTHING,
            ..Default::default()
        },
    };
    let mut answer = [0u64; 128];
    let length = ask(handle, IOCTL_STORAGE_QUERY_PROPERTY, Some(&question), &mut answer)?;
    let page = start + size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>();
    (length >= page + size_of::<NVME_HEALTH_INFO_LOG>()).then_some(())?;
    let log = unsafe { answer.as_ptr().cast::<u8>().add(page).cast::<NVME_HEALTH_INFO_LOG>().read_unaligned() };
    let number = |b: [u8; 16]| u64::try_from(u128::from_le_bytes(b)).unwrap_or(u64::MAX);
    // counted in thousands of 512 bytes
    let bytes = |b: [u8; 16]| number(b).saturating_mul(512_000);
    let kelvin = u16::from_le_bytes(log.Temperature) as f32;
    let warnings = unsafe { log.CriticalWarning.Anonymous._bitfield };
    Some(Health {
        temperature: Some(kelvin - 273.0).filter(|t| (-20.0..150.0).contains(t)),
        used: Some(log.PercentageUsed),
        spare: Some(log.AvailableSpare),
        written: Some(bytes(log.DataUnitWritten)),
        read: Some(bytes(log.DataUnitRead)),
        hours: Some(number(log.PowerOnHours)),
        starts: Some(number(log.PowerCycle)),
        errors: Some(number(log.MediaErrors)),
        warning: warnings != 0,
    })
}

/// Others only tell how warm they are, if at all.
fn temperature(handle: &Handle) -> Option<f32> {
    let mut answer = [0u64; 64];
    let question = property(StorageDeviceTemperatureProperty);
    let length = ask(handle, IOCTL_STORAGE_QUERY_PROPERTY, Some(&question), &mut answer)?;
    (length >= size_of::<STORAGE_TEMPERATURE_DATA_DESCRIPTOR>()).then_some(())?;
    let d = unsafe { &*answer.as_ptr().cast::<STORAGE_TEMPERATURE_DATA_DESCRIPTOR>() };
    (d.InfoCount > 0).then_some(d.TemperatureInfo[0].Temperature as f32).filter(|t| (1.0..150.0).contains(t))
}

impl Disks {
    pub fn new() -> Self {
        let mut disks = Disks { disks: Vec::new(), letters: 0, looks: 0 };
        disks.list();
        disks
    }

    fn list(&mut self) {
        self.letters = unsafe { GetLogicalDrives() };
        let letters = letters();
        let old = std::mem::take(&mut self.disks);
        for number in 0..32 {
            let Some(handle) = open(&format!(r"\\.\PhysicalDrive{number}")) else { continue };
            let disk = describe(number, &handle, &letters);
            let before =
                old.iter().find(|o| (o.disk.number, &o.disk.name) == (number, &disk.name)).and_then(|o| o.before);
            self.disks.push(Watched { handle, before, disk });
        }
    }

    pub fn measure(&mut self) -> Vec<Disk> {
        if self.letters != unsafe { GetLogicalDrives() } {
            (self.looks, _) = (0, self.list());
        }
        // the health changes slowly, and asking for it keeps the disk from resting
        let health = self.looks.is_multiple_of(10);
        self.looks = self.looks.wrapping_add(1);
        for w in &mut self.disks {
            let mut answer = [0u64; 16];
            if ask::<()>(&w.handle, IOCTL_DISK_PERFORMANCE, None, &mut answer).is_some() {
                let now = unsafe { *answer.as_ptr().cast::<DISK_PERFORMANCE>() };
                if let Some(b) = w.before.replace(now) {
                    rates(&mut w.disk, &b, &now);
                }
            }
            if health {
                w.disk.health = (w.disk.bus == "NVMe")
                    .then(|| nvme_health(&w.handle))
                    .flatten()
                    .unwrap_or_else(|| Health { temperature: temperature(&w.handle), ..Default::default() });
            }
        }
        self.disks.iter().map(|w| w.disk.clone()).collect()
    }
}

/// What happened between two looks.
fn rates(disk: &mut Disk, before: &DISK_PERFORMANCE, now: &DISK_PERFORMANCE) {
    let time = (now.QueryTime - before.QueryTime) as f64; // in 100 ns
    if time <= 0.0 {
        return;
    }
    let idle = (now.IdleTime - before.IdleTime).max(0) as f64;
    disk.active = (100.0 * (1.0 - idle / time)).clamp(0.0, 100.0) as f32;
    disk.read = (now.BytesRead - before.BytesRead).max(0) as f64 * 1e7 / time;
    disk.written = (now.BytesWritten - before.BytesWritten).max(0) as f64 * 1e7 / time;
    let count = now.ReadCount.wrapping_sub(before.ReadCount) + now.WriteCount.wrapping_sub(before.WriteCount);
    let busy = (now.ReadTime - before.ReadTime) + (now.WriteTime - before.WriteTime);
    disk.response = if count == 0 { 0.0 } else { busy.max(0) as f32 / count as f32 / 10_000.0 };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn between_two_looks() {
        let before = DISK_PERFORMANCE { QueryTime: 0, ..Default::default() };
        let now = DISK_PERFORMANCE {
            QueryTime: 20_000_000,
            IdleTime: 15_000_000,
            BytesRead: 4000,
            ReadCount: 2,
            ReadTime: 40_000,
            ..Default::default()
        };
        let mut disk = Disk::default();
        rates(&mut disk, &before, &now);
        assert_eq!((disk.active, disk.read, disk.written, disk.response), (25.0, 2000.0, 0.0, 2.0));
        // asked twice at the same moment: nothing changes, and nothing is divided by zero
        rates(&mut disk, &now, &now);
        assert_eq!(disk.active, 25.0);
    }
}
