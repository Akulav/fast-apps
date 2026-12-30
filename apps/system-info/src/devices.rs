//! Every device Windows knows and that is there, with its driver.

use fast_common::text;
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::Devices::Properties::*;
use windows::Win32::Foundation::DEVPROPKEY;

use crate::facts::{Fact, Section, group};

#[derive(Clone, Debug, Default)]
pub struct Device {
    pub name: String,
    /// Windows' own name for its kind, such as "Net".
    pub class: String,
    pub maker: String,
    pub driver: String,
    /// "2024-05-01"
    pub date: String,
    pub hardware: String,
    /// Where it hangs, such as "PCI\VEN_10EC&DEV_8125\01".
    pub id: String,
    /// Windows' number for what is wrong with it.
    pub problem: u32,
}

impl Device {
    /// Something one can touch, and not made up by a program.
    pub fn is_real(&self) -> bool {
        ["PCI\\", "USB\\", "SDIO\\"].iter().any(|b| self.id.starts_with(b))
    }

    /// "10.0.1 of 2024-05-01"
    pub fn driver(&self) -> String {
        match (self.driver.is_empty(), self.date.is_empty()) {
            (true, _) => String::new(),
            (false, true) => self.driver.clone(),
            _ => format!("{} of {}", self.driver, self.date),
        }
    }
}

/// A list of devices, closed when dropped.
struct List(HDEVINFO);

impl Drop for List {
    fn drop(&mut self) {
        let _ = unsafe { SetupDiDestroyDeviceInfoList(self.0) };
    }
}

pub fn list() -> Vec<Device> {
    let Ok(list) = (unsafe { SetupDiGetClassDevsW(None, None, None, DIGCF_ALLCLASSES | DIGCF_PRESENT) }) else {
        return Vec::new();
    };
    let list = List(list);
    let mut buffer = vec![0u8; 8192];
    let mut all = Vec::new();
    for at in 0.. {
        let mut data = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        if unsafe { SetupDiEnumDeviceInfo(list.0, at, &mut data) }.is_err() {
            break;
        }
        let mut get = |key: &DEVPROPKEY| -> Vec<u8> {
            let (mut kind, mut size) = (DEVPROPTYPE::default(), 0);
            let into = Some(&mut buffer[..]);
            let done = unsafe { SetupDiGetDevicePropertyW(list.0, &data, key, &mut kind, into, Some(&mut size), 0) };
            if done.is_ok() { buffer[..(size as usize).min(buffer.len())].to_vec() } else { Vec::new() }
        };
        // the first one, where there are several
        let words = |bytes: Vec<u8>| {
            let wide: Vec<u16> = bytes.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b)).collect();
            String::from_utf16_lossy(wide.split(|c| *c == 0).next().unwrap_or_default()).trim().to_string()
        };
        let name = words(get(&DEVPKEY_Device_FriendlyName));
        let name = if name.is_empty() { words(get(&DEVPKEY_Device_DeviceDesc)) } else { name };
        let date = get(&DEVPKEY_Device_DriverDate).try_into().map(u64::from_le_bytes).unwrap_or(0);
        all.push(Device {
            name,
            class: words(get(&DEVPKEY_Device_Class)),
            maker: words(get(&DEVPKEY_Device_Manufacturer)),
            driver: words(get(&DEVPKEY_Device_DriverVersion)),
            date: if date > 0 { text::date(date).split(' ').next().unwrap_or_default().into() } else { String::new() },
            hardware: words(get(&DEVPKEY_Device_HardwareIds)),
            id: words(get(&DEVPKEY_Device_InstanceId)),
            problem: get(&DEVPKEY_Device_ProblemCode).try_into().map(u32::from_le_bytes).unwrap_or(0),
        });
    }
    all
}

/// The kinds in plain words, and more words for the search.
fn kind(class: &str) -> (&str, &'static str) {
    match class {
        "" => ("Without a driver", "unknown other"),
        "Net" => ("Network", "nic adapter controller lan wifi"),
        "Display" => ("Graphics cards", "gpu video"),
        "MEDIA" | "AudioProcessingObject" => ("Sound", "audio soundcard"),
        "AudioEndpoint" => ("Speakers and microphones", "audio sound headset"),
        "Monitor" => ("Screens", "display"),
        "USB" => ("USB", "controller hub"),
        "USBDevice" => ("USB devices", ""),
        "HIDClass" => ("Input devices", "hid controller gamepad"),
        "Keyboard" => ("Keyboards", ""),
        "Mouse" => ("Mice and touchpads", "pointer"),
        "Camera" | "Image" => ("Cameras and scanners", "webcam"),
        "Bluetooth" => ("Bluetooth", ""),
        "DiskDrive" => ("Disks", "drive ssd hdd"),
        "CDROM" => ("CD and DVD drives", "optical"),
        "HDC" | "SCSIAdapter" => ("Disk controllers", "sata nvme raid ahci storage"),
        "Processor" => ("Processors", "cpu threads"),
        "Firmware" => ("Firmware", "bios uefi"),
        "SecurityDevices" => ("Security", "tpm"),
        "System" => ("System", "chipset pci"),
        "SoftwareComponent" | "SoftwareDevice" => ("Software", ""),
        "Volume" | "VolumeSnapshot" => ("Volumes", ""),
        "PrintQueue" | "Printer" => ("Printers", ""),
        "Ports" => ("Serial and parallel ports", "com lpt"),
        "Battery" => ("Batteries", "power"),
        "Biometric" => ("Fingerprint and face", ""),
        "WPD" => ("Phones and players", "portable"),
        other => (other, ""),
    }
}

/// What Windows' numbers mean, as far as one meets them.
fn trouble(problem: u32) -> &'static str {
    match problem {
        10 => "It can’t start",
        12 => "It can’t get the resources it needs",
        14 => "It needs a restart of the PC",
        18 | 28 => "It has no driver",
        22 => "It is turned off",
        31 | 32 | 37 | 39 => "Its driver doesn’t load",
        43 => "It reported a fault",
        45 => "It isn’t plugged in",
        52 => "Its driver isn’t signed",
        _ => "It doesn’t work",
    }
}

/// One line for each, by kind; what is in trouble comes first.
pub fn facts(devices: &[Device]) -> Vec<Fact> {
    let mut all = Vec::new();
    let mut sorted: Vec<_> = devices.iter().filter(|d| !d.name.is_empty() || d.problem != 0).collect();
    sorted.sort_by_cached_key(|d| (d.problem == 0, kind(&d.class).0.to_lowercase(), d.name.to_lowercase()));
    for d in sorted {
        let (class, words) = kind(&d.class);
        let bad = d.problem != 0;
        let name = if d.name.is_empty() { "A device without a name" } else { &d.name };
        let value = if bad {
            format!("{} (code {}). {}", trouble(d.problem), d.problem, d.hardware)
        } else {
            let driver = d.driver();
            let parts = [d.maker.as_str(), &if driver.is_empty() { String::new() } else { format!("driver {driver}") }];
            parts.iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(", ")
        };
        let value = if value.is_empty() { "There".into() } else { value };
        let mut to = group(&mut all, Section::Devices, if bad { "Something is wrong with these" } else { class });
        // the numbers by which one finds a driver, and the kind for those in trouble
        to.add(name, value)
            .also(name, &format!("{words} {} {}", if bad { class } else { "" }, d.hardware.replace(['\\', '&'], " ")));
    }
    all
}
