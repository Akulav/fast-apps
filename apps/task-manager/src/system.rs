//! The processor, the memory and the network as a whole.

use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::{AF_INET, AF_UNSPEC, SOCKADDR_IN};
use windows::Win32::System::Performance::*;
use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::SystemInformation::*;
use windows::core::w;

use fast_common::registry;

use crate::nt::{self, Times};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cpu {
    pub name: String,
    /// In percent.
    pub load: f32,
    /// The part of `load` Windows itself takes.
    pub kernel: f32,
    pub cores: Vec<f32>,
    /// In MHz, now and as the maker says.
    pub speed: f32,
    pub base: f32,
    pub sockets: u32,
    pub physical: u32,
    /// Bytes of the first, second and third cache.
    pub caches: [u64; 3],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Memory {
    pub total: u64,
    pub available: u64,
    pub cached: u64,
    pub committed: u64,
    pub limit: u64,
    pub paged: u64,
    pub nonpaged: u64,
    pub handles: u32,
    pub threads: u32,
    pub processes: u32,
    /// "DDR5, 6000 MT/s", and how many of the slots are in use.
    pub kind: String,
    pub slots: (u32, u32),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Network {
    pub id: u64,
    pub name: String,
    pub device: String,
    pub address: String,
    /// Bits per second.
    pub speed: u64,
    pub wireless: bool,
    /// Bytes per second.
    pub received: f64,
    pub sent: f64,
    totals: (u64, u64),
}

pub struct Machine {
    cpu: Cpu,
    memory: Memory,
    networks: Vec<Network>,
    times: Vec<Times>,
    looks: u32,
    counter: Option<(PDH_HQUERY, PDH_HCOUNTER)>,
}

#[allow(non_upper_case_globals)] // Windows' names
fn topology(cpu: &mut Cpu) {
    let mut size = 0;
    unsafe {
        let _ = GetLogicalProcessorInformationEx(RelationAll, None, &mut size);
        // an entry is often shorter than the structure for all kinds: room for a whole one behind the last
        let room = size as usize + size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
        let mut data = vec![0u64; room / 8 + 1];
        if GetLogicalProcessorInformationEx(RelationAll, Some(data.as_mut_ptr().cast()), &mut size).is_err() {
            return;
        }
        let mut at = 0;
        while at + 8 <= size as usize {
            let entry = &*data.as_ptr().cast::<u8>().add(at).cast::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX>();
            match entry.Relationship {
                RelationProcessorCore => cpu.physical += 1,
                RelationProcessorPackage => cpu.sockets += 1,
                RelationCache => {
                    let cache = &entry.Anonymous.Cache;
                    if let Some(sum) = cpu.caches.get_mut((cache.Level as usize).wrapping_sub(1)) {
                        *sum += cache.CacheSize as u64;
                    }
                }
                _ => {}
            }
            if entry.Size == 0 {
                break;
            }
            at += entry.Size as usize;
        }
    }
}

/// What the mainboard says about the memory modules (SMBIOS, structure 17).
fn modules(memory: &mut Memory) {
    let mut data = Vec::new();
    unsafe {
        let size = GetSystemFirmwareTable(RSMB, 0, None);
        data.resize(size as usize, 0u8);
        GetSystemFirmwareTable(RSMB, 0, Some(&mut data));
    }
    read_modules(data.get(8..).unwrap_or_default(), memory);
}

fn read_modules(table: &[u8], memory: &mut Memory) {
    let (mut at, mut kind, mut speed) = (0, "", 0);
    while let Some(&[number, length]) = table.get(at..at + 2).and_then(|h| h.first_chunk()) {
        let Some(s) = table.get(at..at + length as usize).filter(|_| length >= 4) else { break };
        let word = |i: usize| s.get(i..i + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
        if number == 17 {
            memory.slots.1 += 1;
            if word(0x0c) != 0 {
                memory.slots.0 += 1;
                kind = match s.get(0x12) {
                    Some(0x18) => "DDR3",
                    Some(0x1a) => "DDR4",
                    Some(0x1b..=0x1e) => "LPDDR",
                    Some(0x22) => "DDR5",
                    Some(0x23) => "LPDDR5",
                    _ => kind,
                };
                // what it runs at, or else what it could
                speed = speed.max(if word(0x20) != 0 { word(0x20) } else { word(0x15) });
            }
        }
        // the texts of a structure end with an empty one
        let texts = at + length as usize;
        let Some(end) = table[texts..].windows(2).position(|w| w == [0, 0]) else { break };
        at = texts + end + 2;
    }
    let speed = if speed > 0 { format!("{speed} MT/s") } else { String::new() };
    memory.kind = [kind, &speed].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(", ");
}

/// The address each network card has, by its number.
fn addresses() -> Vec<(u64, String)> {
    let mut found = Vec::new();
    let mut size = 32_768u32;
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    unsafe {
        let mut data = vec![0u64; size as usize / 8];
        while GetAdaptersAddresses(AF_UNSPEC.0 as u32, flags, None, Some(data.as_mut_ptr().cast()), &mut size) == 111 {
            data.resize(size as usize / 8 + 1024, 0);
            size = data.len() as u32 * 8;
        }
        let mut next = data.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while let Some(adapter) = next.as_ref() {
            let mut address = adapter.FirstUnicastAddress;
            while let Some(a) = address.as_ref() {
                if let Some(socket) = a.Address.lpSockaddr.as_ref().filter(|s| s.sa_family == AF_INET) {
                    let v4 = &*(&raw const *socket).cast::<SOCKADDR_IN>();
                    let bytes = v4.sin_addr.S_un.S_addr.to_ne_bytes();
                    found.push((adapter.Luid.Value, std::net::Ipv4Addr::from(bytes).to_string()));
                }
                address = a.Next;
            }
            next = adapter.Next;
        }
    }
    found
}

fn wide(text: &[u16]) -> String {
    String::from_utf16_lossy(&text[..text.iter().position(|c| *c == 0).unwrap_or(text.len())])
}

/// The network cards that are connected.
fn networks() -> Vec<Network> {
    let addresses = addresses();
    let mut found = Vec::new();
    unsafe {
        let mut table = std::ptr::null_mut();
        if GetIfTable2(&mut table).is_err() {
            return found;
        }
        let rows =
            std::slice::from_raw_parts((&raw const (*table).Table).cast::<MIB_IF_ROW2>(), (*table).NumEntries as usize);
        for row in rows {
            // bit 0: a real card; bit 1: only a filter on top of one
            let real = row.InterfaceAndOperStatusFlags._bitfield & 3 == 1;
            // a tunnel (VPN) with an address counts too
            let address = addresses.iter().find(|a| a.0 == row.InterfaceLuid.Value).map(|a| a.1.clone());
            const LOOPBACK: u32 = 24;
            const WIFI: u32 = 71;
            if row.OperStatus != IfOperStatusUp || row.Type == LOOPBACK || !(real || address.is_some()) {
                continue;
            }
            found.push(Network {
                id: row.InterfaceLuid.Value,
                name: wide(&row.Alias),
                device: wide(&row.Description),
                address: address.unwrap_or_default(),
                speed: row.TransmitLinkSpeed,
                wireless: row.Type == WIFI,
                totals: (row.InOctets, row.OutOctets),
                ..Default::default()
            });
        }
        FreeMibTable(table.cast());
    }
    found
}

impl Machine {
    pub fn new() -> Self {
        let mut cpu = Cpu::default();
        let key = "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0";
        let name = registry::text_of(HKEY_LOCAL_MACHINE, key, "ProcessorNameString").unwrap_or_default();
        cpu.name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        cpu.base = registry::number_of(HKEY_LOCAL_MACHINE, key, "~MHz").unwrap_or(0) as f32;
        topology(&mut cpu);
        let mut memory = Memory::default();
        modules(&mut memory);
        Machine { cpu, memory, networks: Vec::new(), times: nt::processor_times(), looks: 0, counter: None }
    }

    /// How fast the processor really runs is only told by a performance counter, and opening one takes a while.
    pub fn watch_speed(&mut self) {
        unsafe {
            let (mut query, mut counter) = Default::default();
            if PdhOpenQueryW(None, 0, &mut query) == 0 {
                let path = w!("\\Processor Information(_Total)\\% Processor Performance");
                if PdhAddEnglishCounterW(query, path, 0, &mut counter) == 0 {
                    PdhCollectQueryData(query);
                    self.counter = Some((query, counter));
                } else {
                    PdhCloseQuery(query);
                }
            }
        }
    }

    fn speed(&self) -> Option<f32> {
        let (query, counter) = self.counter?;
        let mut value = PDH_FMT_COUNTERVALUE::default();
        unsafe {
            (PdhCollectQueryData(query) == 0).then_some(())?;
            (PdhGetFormattedCounterValue(counter, PDH_FMT_DOUBLE, None, &mut value) == 0).then_some(())?;
            Some(value.Anonymous.doubleValue as f32 / 100.0 * self.cpu.base).filter(|s| *s > 0.0)
        }
    }

    pub fn cpu(&mut self) -> Cpu {
        let now = nt::processor_times();
        let (mut all, mut idle, mut kernel) = (0, 0, 0);
        self.cpu.cores.clear();
        for (n, b) in now.iter().zip(&self.times) {
            let whole = (n.kernel - b.kernel) + (n.user - b.user);
            let rest = (n.idle - b.idle).clamp(0, whole.max(0));
            self.cpu.cores.push(if whole > 0 { 100.0 * (whole - rest) as f32 / whole as f32 } else { 0.0 });
            (all, idle, kernel) = (all + whole, idle + rest, kernel + (n.kernel - b.kernel - rest).max(0));
        }
        self.times = now;
        if all > 0 {
            self.cpu.load = 100.0 * (all - idle) as f32 / all as f32;
            self.cpu.kernel = 100.0 * kernel as f32 / all as f32;
        }
        self.cpu.speed = self.speed().unwrap_or(self.cpu.base);
        self.cpu.clone()
    }

    pub fn memory(&mut self) -> Memory {
        let mut info = PERFORMANCE_INFORMATION::default();
        let size = size_of::<PERFORMANCE_INFORMATION>() as u32;
        if unsafe { GetPerformanceInfo(&mut info, size) }.is_ok() {
            let bytes = |pages: usize| (pages * info.PageSize) as u64;
            let m = &mut self.memory;
            (m.total, m.available) = (bytes(info.PhysicalTotal), bytes(info.PhysicalAvailable));
            (m.committed, m.limit) = (bytes(info.CommitTotal), bytes(info.CommitLimit));
            (m.cached, m.paged, m.nonpaged) =
                (bytes(info.SystemCache), bytes(info.KernelPaged), bytes(info.KernelNonpaged));
            (m.handles, m.threads, m.processes) = (info.HandleCount, info.ThreadCount, info.ProcessCount);
        }
        self.memory.clone()
    }

    /// `seconds` since the last time.
    pub fn networks(&mut self, seconds: f64) -> Vec<Network> {
        // which cards there are changes seldom; how much went through them is asked one by one
        if self.looks.is_multiple_of(5) {
            let fresh = networks();
            let old = std::mem::replace(&mut self.networks, fresh);
            for n in &mut self.networks {
                if let Some(o) = old.iter().find(|o| o.id == n.id) {
                    n.totals = o.totals;
                }
            }
        }
        self.looks = self.looks.wrapping_add(1);
        for n in &mut self.networks {
            let mut row = MIB_IF_ROW2::default();
            row.InterfaceLuid.Value = n.id;
            if unsafe { GetIfEntry2(&mut row) }.is_ok() {
                let rate = |now: u64, before: u64| now.saturating_sub(before) as f64 / seconds.max(0.001);
                (n.received, n.sent) = (rate(row.InOctets, n.totals.0), rate(row.OutOctets, n.totals.1));
                (n.totals, n.speed) = ((row.InOctets, row.OutOctets), row.TransmitLinkSpeed);
            }
        }
        self.networks.clone()
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        if let Some((query, _)) = self.counter {
            unsafe { PdhCloseQuery(query) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_modules() {
        let module = |size: u16, kind: u8, speed: u16| {
            let mut s = vec![0u8; 0x22];
            (s[0], s[1], s[0x12]) = (17, 0x22, kind);
            s[0x0c..0x0e].copy_from_slice(&size.to_le_bytes());
            s[0x20..0x22].copy_from_slice(&speed.to_le_bytes());
            s.extend(b"DIMM\0\0");
            s
        };
        let table = [module(16384, 0x22, 6000), module(0, 2, 0), vec![127, 4, 0, 0, 0, 0]].concat();
        let mut memory = Memory::default();
        read_modules(&table, &mut memory);
        assert_eq!((memory.kind.as_str(), memory.slots), ("DDR5, 6000 MT/s", (1, 2)));
        // cut off anywhere, or nonsense: no panic, no endless loop
        (0..table.len()).for_each(|n| read_modules(&table[..n], &mut Memory::default()));
        read_modules(&[17, 0, 0, 0, 0, 0], &mut Memory::default());
    }
}
