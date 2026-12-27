//! How warm the processor is. Windows doesn't tell: reading it takes a driver in its kernel, and a small app shouldn't
//! bring one. Programs that have one share what they read, and we look there: MSI Afterburner, HWiNFO and Core Temp.

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::*;
use windows::core::{PCWSTR, w};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sensors {
    /// In °C.
    pub cpu: Option<f32>,
    /// In watts.
    pub cpu_power: Option<f32>,
    /// Who told us.
    pub from: &'static str,
}

/// Memory another program shares.
struct Shared {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    size: usize,
}

impl Shared {
    fn open(name: PCWSTR) -> Option<Self> {
        unsafe {
            let handle = OpenFileMappingW(FILE_MAP_READ.0, false, name).ok()?;
            let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 0);
            if view.Value.is_null() {
                let _ = CloseHandle(handle);
                return None;
            }
            let mut info = MEMORY_BASIC_INFORMATION::default();
            VirtualQuery(Some(view.Value), &mut info, size_of::<MEMORY_BASIC_INFORMATION>());
            Some(Shared { handle, view, size: info.RegionSize })
        }
    }

    /// A copy: the other program can write at any moment.
    fn copy(&self) -> Vec<u8> {
        let mut data = vec![0u8; self.size.min(8 << 20)];
        unsafe { std::ptr::copy_nonoverlapping(self.view.Value.cast::<u8>(), data.as_mut_ptr(), data.len()) };
        data
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.handle);
        }
    }
}

fn number(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn text(data: &[u8], at: usize, room: usize) -> Option<&str> {
    let text = data.get(at..at.checked_add(room)?)?;
    std::str::from_utf8(&text[..text.iter().position(|b| *b == 0)?]).ok()
}

/// Something a processor can have. Anything else is a sensor that isn't there.
fn warm(t: &f32) -> bool {
    (1.0..150.0).contains(t)
}

fn afterburner(data: &[u8]) -> Option<Sensors> {
    // zero while the program is about to end
    (number(data, 0)? == u32::from_be_bytes(*b"MAHM")).then_some(())?;
    let (start, count, size) = (number(data, 8)? as usize, number(data, 12)?, number(data, 16)? as usize);
    let mut found = Sensors { from: "MSI Afterburner", ..Default::default() };
    for i in 0..count.min(4096) as usize {
        let at = start.checked_add(i.checked_mul(size)?)?;
        // five texts of 260 characters, then the value
        let (Some(name), Some(value)) = (text(data, at, 260), number(data, at + 1300).map(f32::from_bits)) else {
            continue;
        };
        match name {
            "CPU temperature" => found.cpu = Some(value).filter(warm),
            "CPU power" => found.cpu_power = Some(value).filter(|p| (0.1..2000.0).contains(p)),
            _ => {}
        }
    }
    found.cpu.is_some().then_some(found)
}

fn hwinfo(data: &[u8]) -> Option<Sensors> {
    (number(data, 0)? == u32::from_le_bytes(*b"HWiS")).then_some(())?;
    let (start, size, count) = (number(data, 32)? as usize, number(data, 36)? as usize, number(data, 40)?);
    let mut found = Sensors { from: "HWiNFO", ..Default::default() };
    for i in 0..count.min(4096) as usize {
        let at = start.checked_add(i.checked_mul(size)?)?;
        // kind, sensor, number, two names of 128, a unit of 16, then the value
        let (Some(kind), Some(name)) = (number(data, at), text(data, at + 12, 128)) else { continue };
        let value = data.get(at + 284..at + 292)?.try_into().ok().map(f64::from_le_bytes)? as f32;
        const TEMPERATURE: u32 = 1;
        const POWER: u32 = 5;
        match (kind, name) {
            (TEMPERATURE, "CPU (Tctl/Tdie)" | "CPU Package" | "CPU Die (average)") if found.cpu.is_none() => {
                found.cpu = Some(value).filter(warm);
            }
            (POWER, "CPU Package Power") if found.cpu_power.is_none() => found.cpu_power = Some(value),
            _ => {}
        }
    }
    found.cpu.is_some().then_some(found)
}

fn core_temp(data: &[u8]) -> Option<Sensors> {
    // loads and limits of 256 and 128 cores, the number of cores and of processors, then a temperature per core
    let cores = number(data, 1536)?.checked_mul(number(data, 1540)?.max(1))?.min(256) as usize;
    let fahrenheit = *data.get(2684)? != 0;
    let to_limit = *data.get(2685)? != 0;
    let each = (0..cores).filter_map(|i| Some(f32::from_bits(number(data, 1544 + i * 4)?)));
    let warmest = each.fold(0.0, f32::max);
    let cpu = Some(if fahrenheit { (warmest - 32.0) / 1.8 } else { warmest }).filter(|t| warm(t) && !to_limit)?;
    Some(Sensors { cpu: Some(cpu), cpu_power: None, from: "Core Temp" })
}

type Source = (PCWSTR, fn(&[u8]) -> Option<Sensors>);

const SOURCES: [Source; 3] = [
    (w!("MAHMSharedMemory"), afterburner),
    (w!("Global\\HWiNFO_SENS_SM2"), hwinfo),
    (w!("CoreTempMappingObjectEx"), core_temp),
];

/// What the first of them that runs says.
pub fn read() -> Sensors {
    SOURCES.iter().find_map(|(name, read)| read(&Shared::open(*name)?.copy())).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn afterburner_memory() {
        let mut data = vec![0u8; 32 + 2 * 1324];
        for (at, value) in [(0, u32::from_be_bytes(*b"MAHM")), (8, 32), (12, 2), (16, 1324)] {
            data[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        data[32..32 + 15].copy_from_slice(b"GPU temperature");
        data[32 + 1324..32 + 1324 + 15].copy_from_slice(b"CPU temperature");
        let value = 32 + 1324 + 1300;
        data[value..value + 4].copy_from_slice(&61.5f32.to_le_bytes());
        assert_eq!(afterburner(&data).unwrap().cpu, Some(61.5));
        // another program's memory can hold anything
        for length in 0..data.len() {
            let _ = (afterburner(&data[..length]), hwinfo(&data[..length]), core_temp(&data[..length]));
        }
        data[12..20].fill(255);
        assert_eq!(afterburner(&data), None);
    }
}
