//! Asks Windows about everything else. Nothing here needs an administrator, writes anything or uses the network.

use std::ffi::c_void;
use std::net::{Ipv4Addr, Ipv6Addr};

use fast_common::{registry, shell, text};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Globalization::GetUserDefaultLocaleName;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::*;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::HKEY_LOCAL_MACHINE;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::TpmBaseServices::Tbsi_GetDeviceInfo;
use windows::core::{HSTRING, PCWSTR};

use crate::devices::Device;
use crate::facts::{Fact, Section, group};
use crate::{devices, smbios};

/// Everything, in the order of the sections. Takes about a tenth of a second.
pub fn all() -> Vec<Fact> {
    let mut all = Vec::new();
    std::thread::scope(|scope| {
        let parts = [
            scope.spawn(|| [windows(), processor(), board(), memory()].concat()),
            scope.spawn(disks),
            scope.spawn(|| {
                let found = devices::list();
                [graphics(&found), screens(), network(&found), devices::facts(&found)].concat()
            }),
        ];
        for part in parts {
            all.extend(part.join().unwrap_or_default());
        }
    });
    all.sort_by_key(|f| f.section); // keeps the order within a section
    all
}

fn wide(text: &[u16]) -> String {
    String::from_utf16_lossy(text.split(|c| *c == 0).next().unwrap_or_default()).trim().to_string()
}

fn number(key: &str, name: &str) -> Option<u32> {
    registry::number_of(HKEY_LOCAL_MACHINE, key, name)
}

fn words(key: &str, name: &str) -> String {
    registry::text_of(HKEY_LOCAL_MACHINE, key, name).unwrap_or_default().trim().to_string()
}

fn on(state: Option<bool>) -> &'static str {
    match state {
        Some(true) => "On",
        Some(false) => "Off",
        None => "",
    }
}

/// Seconds since 1970 as a day and an hour here.
fn day(seconds: u64) -> String {
    text::date((seconds + 11_644_473_600) * 10_000_000)
}

// ---- Windows ----

fn windows() -> Vec<Fact> {
    const VERSION: &str = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion";
    let mut all = Vec::new();
    let build = words(VERSION, "CurrentBuildNumber");
    let mut name = words(VERSION, "ProductName");
    if build.parse::<u32>().is_ok_and(|b| b >= 22000) {
        name = name.replace("Windows 10", "Windows 11"); // Windows never corrected this itself
    }
    let up = unsafe { GetTickCount64() } / 1000;
    let now = std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_secs());
    let up_words = match (up / 86400, up / 3600 % 24, up / 60 % 60) {
        (0, 0, m) => format!("{m} min"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, h, _) => format!("{} {h} h", text::plural(d, "day")),
    };
    let mut locale = [0u16; 85];
    unsafe { GetUserDefaultLocaleName(&mut locale) };
    let version =
        format!("{} (build {build}.{})", words(VERSION, "DisplayVersion"), number(VERSION, "UBR").unwrap_or(0));
    let kind = if cfg!(target_arch = "x86_64") { "64-bit (x64)" } else { "64-bit (ARM)" };
    group(&mut all, Section::Windows, "Windows")
        .top("Windows", "Edition", name)
        .also("Edition", "os name product")
        .top("Windows version", "Version", version)
        .also("Version", "os build number release")
        .add("Kind", kind)
        .also("Kind", "architecture bit x64")
        .add("Installed", number(VERSION, "InstallDate").map(|s| day(s.into())).unwrap_or_default())
        .also("Installed", "install date setup")
        .add("On since", format!("{} ({up_words})", day(now.saturating_sub(up))))
        .also("On since", "uptime boot started restart")
        .add("Language", wide(&locale))
        .also("Language", "locale region")
        .add("Time zone", words("SYSTEM\\CurrentControlSet\\Control\\TimeZoneInformation", "TimeZoneKeyName"));
    let variable = |name| std::env::var(name).unwrap_or_default();
    group(&mut all, Section::Windows, "Names")
        .private("PC name", variable("COMPUTERNAME"))
        .also("PC name", "computer hostname host")
        .private("User name", variable("USERNAME"))
        .also("User name", "account login")
        .private("User folder", variable("USERPROFILE"))
        .also("User folder", "home profile");
    let mut firmware = FIRMWARE_TYPE::default();
    let _ = unsafe { GetFirmwareType(&mut firmware) };
    let firmware = match firmware {
        f if f == FirmwareTypeUefi => "UEFI",
        f if f == FirmwareTypeBios => "BIOS (legacy)",
        _ => "",
    };
    let flag = |key, name| number(key, name).map(|n| n != 0);
    let secure = flag("SYSTEM\\CurrentControlSet\\Control\\SecureBoot\\State", "UEFISecureBootEnabled");
    let guard = "SYSTEM\\CurrentControlSet\\Control\\DeviceGuard\\Scenarios\\HypervisorEnforcedCodeIntegrity";
    group(&mut all, Section::Windows, "Security")
        .top("Secure Boot", "Secure Boot", on(secure))
        .add("Start mode", firmware)
        .also("Start mode", "boot bios uefi firmware type")
        .add("TPM", tpm())
        .also("TPM", "trusted platform module chip")
        .add("Memory integrity", on(flag(guard, "Enabled")))
        .also("Memory integrity", "core isolation hvci vbs");
    let net = words("SOFTWARE\\Microsoft\\NET Framework Setup\\NDP\\v4\\Full", "Version");
    group(&mut all, Section::Windows, "Parts").add(".NET Framework", net).also(".NET Framework", "dotnet version");
    battery(&mut all);
    all
}

fn tpm() -> String {
    let mut info = [0u32; 4]; // its own version, the TPM's, how it is connected, how it is made
    match unsafe { Tbsi_GetDeviceInfo(size_of_val(&info) as u32, info.as_mut_ptr().cast()) } {
        0 if info[1] == 2 => "2.0".into(),
        0 => "1.2".into(),
        _ => "None, or turned off".into(),
    }
}

fn battery(all: &mut Vec<Fact>) {
    let mut status = SYSTEM_POWER_STATUS::default();
    // 128: there is none, 255: nobody knows
    if unsafe { GetSystemPowerStatus(&mut status) }.is_err() || status.BatteryFlag >= 128 {
        return;
    }
    let left = match status.BatteryLifeTime {
        u32::MAX => String::new(),
        s => format!("{} h {} min", s / 3600, s / 60 % 60),
    };
    group(all, Section::Windows, "Battery")
        .add(
            "Charge",
            if status.BatteryLifePercent <= 100 { format!("{} %", status.BatteryLifePercent) } else { String::new() },
        )
        .also("Charge", "battery level power")
        .add("Plugged in", if status.ACLineStatus == 1 { "Yes" } else { "No" })
        .add("Time left", left);
}

// ---- the firmware's table and the processor ----

fn board() -> Vec<Fact> {
    let provider = FIRMWARE_TABLE_PROVIDER(u32::from_be_bytes(*b"RSMB"));
    let size = unsafe { GetSystemFirmwareTable(provider, 0, None) } as usize;
    let mut raw = vec![0u8; size];
    let size = unsafe { GetSystemFirmwareTable(provider, 0, Some(&mut raw)) } as usize;
    smbios::read(raw.get(..size).unwrap_or_default())
}

fn processor() -> Vec<Fact> {
    const FIRST: &str = "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0";
    let mut all = Vec::new();
    let threads = std::thread::available_parallelism().map_or(0, |n| n.get());
    let mut has = Vec::new();
    #[cfg(target_arch = "x86_64")]
    {
        macro_rules! look {
            ($($feature:tt $name:literal),*) => { $(if std::is_x86_feature_detected!($feature) { has.push($name); })* };
        }
        look!("sse4.2" "SSE4.2", "avx" "AVX", "avx2" "AVX2", "avx512f" "AVX-512", "fma" "FMA", "aes" "AES", "sha" "SHA");
    }
    // in one half of the eight bytes, depending on the maker
    let revision = registry::bytes_of(HKEY_LOCAL_MACHINE, FIRST, "Update Revision").unwrap_or_default();
    let microcode = [4, 0].into_iter().filter_map(|at| long(&revision, at)).find(|m| *m != 0);
    group(&mut all, Section::Processor, "Processor")
        .top("Processor", "Model", words(FIRST, "ProcessorNameString"))
        .also("Model", "cpu name")
        .add("Maker", words(FIRST, "VendorIdentifier"))
        .also("Maker", "cpu vendor manufacturer")
        .add("Threads for programs", threads.to_string())
        .add("Family", words(FIRST, "Identifier"))
        .also("Family", "stepping model identifier")
        .add("Microcode", microcode.map(|m| format!("0x{m:X}")).unwrap_or_default())
        .add("Knows", has.join(", "))
        .also("Knows", "instructions features sets");
    all
}

fn memory() -> Vec<Fact> {
    let mut all = Vec::new();
    let mut memory = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    if unsafe { GlobalMemoryStatusEx(&mut memory) }.is_ok() {
        group(&mut all, Section::Memory, "In Windows")
            .add("For programs", text::size(memory.ullTotalPhys))
            .also("For programs", "ram usable total")
            .add("Free now", text::size(memory.ullAvailPhys))
            .also("Free now", "ram available unused");
    }
    all
}

// ---- graphics and screens ----

fn graphics(devices: &[Device]) -> Vec<Fact> {
    let mut all = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return all };
    let mut seen = Vec::new();
    for at in 0.. {
        let Ok(card) = (unsafe { factory.EnumAdapters1(at) }) else { break };
        let Ok(about) = (unsafe { card.GetDesc1() }) else { continue };
        // one that only calculates, and cards that are listed once for each way to them
        if about.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || seen.contains(&about.AdapterLuid) {
            continue;
        }
        seen.push(about.AdapterLuid);
        let name = wide(&about.Description);
        let device = devices.iter().find(|d| d.class == "Display" && d.name == name);
        let mut to = group(&mut all, Section::Graphics, &*name);
        to.top("Graphics", "Model", &*name)
            .also("Model", "gpu graphics card name")
            .add("Own memory", text::size(about.DedicatedVideoMemory as u64))
            .also("Own memory", "vram gpu size")
            .add("Shared memory", text::size(about.SharedSystemMemory as u64));
        if let Some(d) = device {
            to.top("Graphics driver", "Driver", d.driver())
                .also("Driver", "gpu version date")
                .add("Maker", &*d.maker)
                .add("Hardware number", &*d.hardware)
                .also("Hardware number", "id pci vendor device");
        }
    }
    all
}

fn screens() -> Vec<Fact> {
    let mut all = Vec::new();
    let device = |of: Option<&HSTRING>, at: u32, flags: u32| {
        let mut found = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        let of = of.map_or(PCWSTR::null(), |o| PCWSTR(o.as_ptr()));
        unsafe { EnumDisplayDevicesW(of, at, &mut found, flags) }.as_bool().then_some(found)
    };
    let outputs = (0..).map_while(|i| device(None, i, 0));
    let on = outputs.filter(|o| o.StateFlags.contains(DISPLAY_DEVICE_ATTACHED_TO_DESKTOP));
    for (at, output) in on.enumerate() {
        const INTERFACE_NAME: u32 = 1;
        let name = HSTRING::from(wide(&output.DeviceName));
        let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        let known = unsafe { EnumDisplaySettingsW(&name, ENUM_CURRENT_SETTINGS, &mut mode) }.as_bool();
        // \\?\DISPLAY#GSM5B09#5&1&0&UID1#{...}
        let id = device(Some(&name), 0, INTERFACE_NAME).map(|m| wide(&m.DeviceID)).unwrap_or_default();
        let place: Vec<&str> = id.split('#').collect();
        let edid = place.get(1).zip(place.get(2)).and_then(|(model, one)| {
            let key = format!("SYSTEM\\CurrentControlSet\\Enum\\DISPLAY\\{model}\\{one}\\Device Parameters");
            registry::bytes_of(HKEY_LOCAL_MACHINE, &key, "EDID")
        });
        let about = edid.as_deref().and_then(Edid::read).unwrap_or_default();
        let number = at + 1;
        let title =
            if about.name.is_empty() { format!("Screen {number}") } else { format!("Screen {number}: {}", about.name) };
        let first = output.StateFlags.contains(DISPLAY_DEVICE_PRIMARY_DEVICE);
        let mut to = group(&mut all, Section::Graphics, title);
        to.add("Model", about.name).also("Model", "screen monitor display name");
        if known {
            let how = format!("{} × {} at {} Hz", mode.dmPelsWidth, mode.dmPelsHeight, mode.dmDisplayFrequency);
            if first { to.top("Screen", "Picture", how) } else { to.add("Picture", how) }
                .also("Picture", "resolution refresh rate hz pixels size");
        }
        to.add("Size", about.size)
            .also("Size", "inch diagonal cm")
            .add("Made in", about.year)
            .also("Made in", "year age")
            .add("Main screen", if first { "Yes" } else { "No" })
            .private("Serial number", about.serial);
    }
    all
}

/// What a screen says about itself.
#[derive(Debug, Default, PartialEq)]
struct Edid {
    name: String,
    serial: String,
    size: String,
    year: String,
}

impl Edid {
    fn read(data: &[u8]) -> Option<Self> {
        let data = data.get(..128).filter(|d| d.starts_with(&[0, 255, 255, 255, 255, 255, 255, 0]))?;
        let mut about = Edid::default();
        for part in data[54..126].as_chunks::<18>().0 {
            let words = || {
                String::from_utf8_lossy(part[5..].split(|b| *b == b'\n').next().unwrap_or_default()).trim().to_string()
            };
            match part[..4] {
                [0, 0, 0, 0xFC] => about.name = words(),
                [0, 0, 0, 0xFF] => about.serial = words(),
                _ => {}
            }
        }
        let (width, height) = (data[21] as f32, data[22] as f32);
        if width > 0.0 && height > 0.0 {
            about.size = format!("{:.1} inches ({width} × {height} cm)", width.hypot(height) / 2.54);
        }
        if data[17] > 0 {
            about.year = (1990 + data[17] as u32).to_string();
        }
        Some(about)
    }
}

// ---- disks ----

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Only for questions: it can neither read nor write.
fn open(name: &str) -> Option<Handle> {
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    let none = FILE_FLAGS_AND_ATTRIBUTES(0);
    unsafe { CreateFileW(&HSTRING::from(name), 0, share, None, OPEN_EXISTING, none, None) }.ok().map(Handle)
}

/// Asks a disk. The answer has as many bytes as came back.
fn ask(disk: &Handle, code: u32, question: Option<STORAGE_PROPERTY_ID>) -> Option<Vec<u8>> {
    let query = question.map(|q| STORAGE_PROPERTY_QUERY {
        PropertyId: q,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    });
    let input = query.as_ref().map(|q| (&raw const *q).cast::<c_void>());
    let (mut answer, mut size) = (vec![0u8; 4096], 0);
    let length = if query.is_some() { size_of::<STORAGE_PROPERTY_QUERY>() as u32 } else { 0 };
    let into = Some(answer.as_mut_ptr().cast());
    unsafe { DeviceIoControl(disk.0, code, input, length, into, 4096, Some(&mut size), None) }.ok()?;
    answer.truncate(size as usize);
    Some(answer)
}

fn long(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// The text a place in the answer points to.
fn text_at(data: &[u8], at: usize) -> String {
    let from = long(data, at).filter(|f| *f > 0).unwrap_or(u32::MAX) as usize;
    let text = data.get(from..).unwrap_or_default().split(|b| *b == 0).next().unwrap_or_default();
    String::from_utf8_lossy(text).trim().to_string()
}

fn disks() -> Vec<Fact> {
    let mut all = Vec::new();
    let mut missing = 0;
    for at in 0..64 {
        let Some(disk) = open(&format!(r"\\.\PhysicalDrive{at}")) else {
            // numbers can be left out, but not many
            missing += 1;
            if missing > 8 {
                break;
            }
            continue;
        };
        // STORAGE_DEVICE_DESCRIPTOR: maker, model, firmware and serial number at 12, 16, 20 and 24, the bus at 28
        let about = ask(&disk, IOCTL_STORAGE_QUERY_PROPERTY, Some(StorageDeviceProperty)).unwrap_or_default();
        let bus = match long(&about, 28).map(|b| STORAGE_BUS_TYPE(b as i32)) {
            Some(b) if b == BusTypeNvme => "NVMe",
            Some(b) if b == BusTypeSata || b == BusTypeAta => "SATA",
            Some(b) if b == BusTypeUsb => "USB",
            Some(b) if b == BusTypeSd || b == BusTypeMmc => "Memory card",
            Some(b) if b == BusTypeVirtual || b == BusTypeFileBackedVirtual => "Virtual",
            _ => "",
        };
        // whether its heads have to move: the byte at 8
        let turns = ask(&disk, IOCTL_STORAGE_QUERY_PROPERTY, Some(StorageDeviceSeekPenaltyProperty));
        let kind = match turns.and_then(|t| t.get(8).copied()) {
            Some(0) => "SSD",
            Some(_) => "Hard disk",
            None => "",
        };
        // DISK_GEOMETRY_EX: the size in bytes at 24
        let size = ask(&disk, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, None)
            .and_then(|g| Some(u64::from_le_bytes(g.get(24..32)?.try_into().ok()?)));
        let model = format!("{} {}", text_at(&about, 12), text_at(&about, 16));
        let title = if model.trim().is_empty() { format!("Disk {at}") } else { format!("Disk {at}: {}", model.trim()) };
        group(&mut all, Section::Disks, title)
            .add("Model", model)
            .also("Model", "disk drive ssd hdd nvme name")
            .add("Kind", format!("{kind} {bus}"))
            .also("Kind", "type bus interface")
            .add("Size", size.map(text::size).unwrap_or_default())
            .also("Size", "capacity")
            .add("Firmware", text_at(&about, 20))
            .also("Firmware", "version revision")
            .private("Serial number", text_at(&about, 24));
    }
    for drive in shell::own_drives() {
        let mut kind = [0u16; 32];
        let path = HSTRING::from(&*drive.path);
        let _ = unsafe { GetVolumeInformationW(&path, None, None, None, None, Some(&mut kind)) };
        let letter = drive.path.to_string_lossy().trim_end_matches('\\').to_string();
        group(&mut all, Section::Disks, "Drives")
            .add(
                &format!("{} ({letter})", drive.label),
                format!("{}, {} free of {}", wide(&kind), text::size(drive.free), text::size(drive.total)),
            )
            .also(&format!("{} ({letter})", drive.label), "partition volume file system format space");
    }
    all
}

// ---- network ----

#[derive(Default)]
struct Card {
    model: String,
    /// "Ethernet 2"
    name: String,
    up: bool,
    wireless: bool,
    speed: u64,
    own: Vec<String>,
    gateways: Vec<String>,
    servers: Vec<String>,
    mac: String,
}

fn address(socket: &SOCKET_ADDRESS) -> Option<String> {
    unsafe {
        let one = socket.lpSockaddr.as_ref()?;
        match one.sa_family {
            AF_INET => {
                let v4 = &*socket.lpSockaddr.cast::<SOCKADDR_IN>();
                Some(Ipv4Addr::from(v4.sin_addr.S_un.S_addr.to_ne_bytes()).to_string())
            }
            AF_INET6 => {
                let v6 = &*socket.lpSockaddr.cast::<SOCKADDR_IN6>();
                Some(Ipv6Addr::from(v6.sin6_addr.u.Byte).to_string())
            }
            _ => None,
        }
    }
}

fn cards() -> Vec<Card> {
    const TOO_SMALL: u32 = 111;
    const LOOPBACK: u32 = 24;
    const WIRELESS: u32 = 71;
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_INCLUDE_GATEWAYS;
    let mut size = 32 * 1024u32;
    let mut data = vec![0u64; size as usize / 8];
    let mut all = Vec::new();
    unsafe {
        loop {
            let into = Some(data.as_mut_ptr().cast());
            match GetAdaptersAddresses(AF_UNSPEC.0 as u32, flags, None, into, &mut size) {
                0 => break,
                TOO_SMALL => {
                    data.resize(size as usize / 8 + 1024, 0);
                    size = data.len() as u32 * 8;
                }
                _ => return all,
            }
        }
        let mut next = data.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while let Some(a) = next.as_ref() {
            next = a.Next;
            if a.IfType == LOOPBACK {
                continue;
            }
            let mut card = Card {
                model: a.Description.to_string().unwrap_or_default(),
                name: a.FriendlyName.to_string().unwrap_or_default(),
                up: a.OperStatus == IfOperStatusUp,
                wireless: a.IfType == WIRELESS,
                speed: a.ReceiveLinkSpeed,
                ..Default::default()
            };
            let mac = &a.PhysicalAddress[..(a.PhysicalAddressLength as usize).min(a.PhysicalAddress.len())];
            card.mac = mac.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join("-");
            let mut one = a.FirstUnicastAddress;
            while let Some(u) = one.as_ref() {
                card.own.extend(address(&u.Address));
                one = u.Next;
            }
            let mut one = a.FirstGatewayAddress;
            while let Some(g) = one.as_ref() {
                card.gateways.extend(address(&g.Address));
                one = g.Next;
            }
            let mut one = a.FirstDnsServerAddress;
            while let Some(s) = one.as_ref() {
                card.servers.extend(address(&s.Address));
                one = s.Next;
            }
            all.push(card);
        }
    }
    all
}

fn network(devices: &[Device]) -> Vec<Fact> {
    let mut all = Vec::new();
    let mut cards = cards();
    let device = |c: &Card| devices.iter().find(|d| d.class == "Net" && d.name == c.model);
    // real ones first, and among them those that are connected; of the others only those in use
    cards.retain(|c| c.up || device(c).is_some_and(Device::is_real));
    cards.sort_by_key(|c| (!device(c).is_some_and(Device::is_real), !c.up));
    for (i, card) in cards.iter().enumerate() {
        let device = device(card);
        let real = device.is_some_and(Device::is_real);
        let kind = match (real, card.wireless) {
            (_, true) => "Wi-Fi",
            (true, _) if card.model.to_lowercase().contains("bluetooth") => "Bluetooth",
            (true, _) => "Ethernet",
            _ => "Made by a program",
        };
        let speed = match card.speed {
            _ if !card.up => "Not connected".into(),
            0 | u64::MAX => "Connected".into(),
            s if s >= 1_000_000_000 => format!("Connected, {} Gbit/s", s as f64 / 1e9),
            s => format!("Connected, {} Mbit/s", s / 1_000_000),
        };
        let (v6, v4): (Vec<&String>, Vec<&String>) = card.own.iter().partition(|a| a.contains(':'));
        let join = |all: Vec<&String>| all.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ");
        let first = i == 0;
        let mut to = group(&mut all, Section::Network, &*card.model);
        if first { to.top("Network card", "Model", &*card.model) } else { to.add("Model", &*card.model) }
            .also("Model", "network controller card adapter nic name lan ethernet wifi")
            .add("Kind", kind)
            .also("Kind", "type wifi wireless lan ethernet vpn")
            .add("State", speed)
            .also("State", "speed link connected status");
        to.private("IP address", join(v4)).also("IP address", "ipv4 ip local address");
        if first && let Some(ip) = to.to.last_mut().filter(|f| f.name == "IP address") {
            ip.top = Some("IP address");
        }
        to.private("IPv6 address", join(v6))
            .also("IPv6 address", "ip")
            .private("Router", join(card.gateways.iter().collect()))
            .also("Router", "gateway")
            .private("DNS servers", join(card.servers.iter().collect()))
            .also("DNS servers", "nameserver name")
            .private("MAC address", &*card.mac)
            .also("MAC address", "physical hardware")
            .add("Name in Windows", &*card.name);
        if let Some(d) = device {
            to.add("Driver", d.driver())
                .also("Driver", "network version date")
                .add("Maker", &*d.maker)
                .add("Hardware number", &*d.hardware)
                .also("Hardware number", "id pci usb vendor device");
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::find;

    #[test]
    fn a_screen() {
        let mut data = vec![0u8; 128];
        data[..8].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 0]);
        (data[17], data[21], data[22]) = (33, 60, 34);
        data[54..72].copy_from_slice(b"\0\0\0\xFC\0LG ULTRA\n    ");
        let about = Edid::read(&data).unwrap();
        assert_eq!((&*about.name, &*about.size, &*about.year), ("LG ULTRA", "27.2 inches (60 × 34 cm)", "2023"));
        assert_eq!(Edid::read(&data[..127]), None);
    }

    #[test]
    fn this_pc() {
        let all = all();
        assert!(all.iter().all(|f| !f.name.is_empty() && !f.value.is_empty()));
        assert!(all.is_sorted_by_key(|f| f.section));
        for question in ["windows version", "cpu", "devices"] {
            assert!(!find(&all, question).is_empty(), "{question}");
        }
    }
}
