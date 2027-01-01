//! What this PC has and uses, to say for a switch what it would mean here: no printer, a cable instead of Wi-Fi. It only
//! looks. What is in use right now can't be ticked at all: nobody should lose the network or the mouse by a click.

use fast_common::hive::{self, MACHINE, Place, USER};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::AF_UNSPEC;
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
use windows::core::GUID;

use fast_common::text::plural;

/// A kind of device: how Windows calls it.
const BLUETOOTH: GUID = GUID::from_u128(0xe0cbf06c_cd8b_4647_bb8a_263b43f0f974);
const SCANNERS: GUID = GUID::from_u128(0x6bdd1fc6_810f_11d0_bec7_08002be2092f);
const CARDS: GUID = GUID::from_u128(0x50dd5230_ba8a_11d1_bf5d_0000f805f530);
const FINGERS: GUID = GUID::from_u128(0x53d29ef7_377c_4d14_864b_eb3a85769359);
const SENSORS: GUID = GUID::from_u128(0x5175d334_c371_4806_b3ba_71fd53c9258d);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Radio {
    #[default]
    None,
    /// It is there, and not connected.
    Idle,
    Connected,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// Real ones, not those that write files.
    pub printers: Vec<String>,
    pub wifi: Radio,
    pub mobile: Radio,
    /// The internet comes over a cable.
    pub cable: bool,
    pub bluetooth: bool,
    /// How many devices were paired.
    pub paired: usize,
    pub scanners: bool,
    pub cards: bool,
    pub fingers: bool,
    pub sensors: bool,
    /// Folders this PC shares with others.
    pub shares: Vec<String>,
    /// Somebody works on this PC from another one.
    pub remote: bool,
    /// This Windows is a virtual machine of Hyper-V.
    pub guest: bool,
    /// It belongs to a company's network.
    pub company: bool,
    pub windows_11: bool,
}

fn is_there(kind: &GUID) -> bool {
    unsafe {
        let Ok(list) = SetupDiGetClassDevsW(Some(kind), None, None, DIGCF_PRESENT) else { return false };
        let mut device = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        let found = SetupDiEnumDeviceInfo(list, 0, &mut device).is_ok();
        let _ = SetupDiDestroyDeviceInfoList(list);
        found
    }
}

/// Wi-Fi, mobile data, and is there a cable that leads somewhere?
fn network() -> (Radio, Radio, bool) {
    const CABLE: u32 = 6;
    const WIFI: u32 = 71;
    const MOBILE: [u32; 2] = [243, 244];
    let (mut wifi, mut mobile, mut cable) = (Radio::None, Radio::None, false);
    let mut room = vec![0u64; 8 << 10];
    let mut size = (room.len() * 8) as u32;
    let first = room.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    if unsafe { GetAdaptersAddresses(AF_UNSPEC.0 as u32, flags, None, Some(first), &mut size) } != 0 {
        // not known: nothing may be called unused then
        return (Radio::Connected, Radio::Idle, false);
    }
    let mut next = first.cast_const();
    while let Some(adapter) = unsafe { next.as_ref() } {
        next = adapter.Next;
        let up = adapter.OperStatus == IfOperStatusUp;
        let now = if up { Radio::Connected } else { Radio::Idle };
        let radio = match adapter.IfType {
            WIFI => &mut wifi,
            kind if MOBILE.contains(&kind) => &mut mobile,
            kind => {
                // those of a VPN or of a virtual machine look like a cable, and may lie over Wi-Fi
                let mut row = MIB_IF_ROW2 { InterfaceLuid: adapter.Luid, ..Default::default() };
                let real =
                    unsafe { GetIfEntry2(&mut row) }.0 == 0 && row.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
                cable |= kind == CABLE && up && !adapter.FirstGatewayAddress.is_null() && real;
                continue;
            }
        };
        if *radio != Radio::Connected {
            *radio = now;
        }
    }
    (wifi, mobile, cable)
}

fn text(place: &Place, name: &str) -> String {
    hive::value(place, name).and_then(|v| hive::text_in(&v.data)).unwrap_or_default()
}

/// Is it a printer, and not a program that writes files?
fn prints(port: &str, driver: &str) -> bool {
    let (port, driver) = (port.to_lowercase(), driver.to_lowercase());
    let files = ["portprompt:", "nul:", "file:", "shrfax:", "xpsport:"].iter().any(|p| port.starts_with(p));
    !files && !["print to pdf", "xps document", "onenote", "fax", "pdf"].iter().any(|d| driver.contains(d))
}

fn printers() -> Vec<String> {
    let list = Place::new(MACHINE, r"SYSTEM\CurrentControlSet\Control\Print\Printers");
    let real = |name: &String| {
        let printer = list.join(name);
        prints(&text(&printer, "Port"), &text(&printer, "Printer Driver"))
    };
    let mut all: Vec<String> = hive::keys(&list).unwrap_or_default().into_iter().filter(real).collect();
    // those of other PCs: ",,server,name"
    let others = hive::keys(&Place::new(USER, r"Printers\Connections")).unwrap_or_default();
    all.extend(others.iter().filter_map(|n| Some(n.rsplit(',').next()?.to_string())));
    all
}

pub fn look() -> Facts {
    let machine = |key: &str| Place::new(MACHINE, key);
    let (wifi, mobile, cable) = network();
    let paired = hive::keys(&machine(r"SYSTEM\CurrentControlSet\Services\BTHPORT\Parameters\Devices"));
    let shares = hive::values(&machine(r"SYSTEM\CurrentControlSet\Services\LanmanServer\Shares")).unwrap_or_default();
    let tcp = machine(r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters");
    let build = text(&machine(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"), "CurrentBuildNumber");
    Facts {
        printers: printers(),
        wifi,
        mobile,
        cable,
        bluetooth: is_there(&BLUETOOTH),
        paired: paired.map_or(0, |p| p.len()),
        scanners: is_there(&SCANNERS),
        cards: is_there(&CARDS),
        fingers: is_there(&FINGERS),
        sensors: is_there(&SENSORS),
        shares: shares.into_iter().map(|v| v.name).filter(|n| !n.is_empty()).collect(),
        remote: unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0,
        guest: hive::exists(&machine(r"SOFTWARE\Microsoft\Virtual Machine\Guest\Parameters")),
        company: !text(&tcp, "Domain").is_empty(),
        windows_11: build.parse().is_ok_and(|b: u32| b >= 22000),
    }
}

/// What a switch means on this PC.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Here {
    /// How it is now, in words.
    pub now: Option<String>,
    /// Nobody misses it here, whatever the list says. Or: somebody would.
    pub advised: Option<bool>,
    /// It is needed right now.
    pub used: bool,
    /// It does nothing in this Windows.
    pub pointless: bool,
}

fn names(all: &[String]) -> String {
    match all {
        [] => String::new(),
        [one] => one.clone(),
        [one, rest @ ..] => format!("{one} and {} more", rest.len()),
    }
}

/// For a device that is not there, nobody misses what runs for it.
fn device(there: bool, no: &str) -> Here {
    let now = (!there).then(|| no.to_string());
    Here { now, advised: Some(!there), ..Here::default() }
}

pub fn here(id: &str, f: &Facts) -> Here {
    let say = |now: String| Here { now: Some(now), ..Here::default() };
    let radio = |radio: Radio, no: &str, idle: &str, used: &str| match radio {
        Radio::None => device(false, no),
        Radio::Idle => say(idle.into()),
        Radio::Connected => Here { used: !f.cable, ..say(used.into()) },
    };
    match id {
        "printing" if f.printers.is_empty() => say("No printer is set up here.".into()),
        "printing" => say(format!("You have {}.", names(&f.printers))),
        "wifi" if f.cable => radio(
            f.wifi,
            "This PC has no Wi-Fi.",
            "You are on a cable, and Wi-Fi is not connected.",
            "You are on a cable, and on Wi-Fi as well.",
        ),
        "wifi" => radio(f.wifi, "This PC has no Wi-Fi.", "Not connected.", "You are on the internet with it."),
        "wireless-screens" | "hotspot" | "wifi-button" if f.wifi == Radio::None => {
            device(false, "This PC has no Wi-Fi.")
        }
        "mobile-data" => radio(
            f.mobile,
            "This PC has no place for a SIM card.",
            "Not connected.",
            "You are on the internet with it.",
        ),
        "bluetooth" if !f.bluetooth => device(false, "This PC has no Bluetooth, or it is switched off."),
        "bluetooth" if f.paired > 0 => {
            let devices = plural(f.paired as u64, "device");
            Here { used: true, ..say(format!("{devices} paired. Remove them in Windows’ settings first.")) }
        }
        "bluetooth" => say("Nothing is paired.".into()),
        "scanners" => device(f.scanners, "There is none."),
        "smart-cards" => device(f.cards, "There is no reader."),
        "fingerprint" => device(f.fingers, "This PC can’t do it."),
        "sensors" => device(f.sensors, "There are none."),
        "sharing" if f.shares.is_empty() => say("You share nothing.".into()),
        "sharing" => say(format!("You share {}.", names(&f.shares))),
        "remote-desktop" if f.remote => Here { used: true, ..say("Somebody works here over it.".into()) },
        "hyper-v-guest" if f.guest => Here { used: true, ..say("This Windows is such a machine.".into()) },
        "hyper-v-guest" => device(false, "This Windows is none."),
        "virtual-apps" | "roaming-settings" | "work-folders" | "shared-downloads" | "offline-files" if f.company => {
            Here { advised: Some(false), ..say("This PC belongs to a company’s network: ask there first.".into()) }
        }
        "short-menu" | "snap-box" if !f.windows_11 => Here { pointless: true, ..Here::default() },
        _ => Here::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tweaks;

    #[test]
    fn what_is_in_use_stays() {
        let wireless = Facts { wifi: Radio::Connected, bluetooth: true, paired: 2, ..Facts::default() };
        assert!(here("wifi", &wireless).used && here("bluetooth", &wireless).used);
        // on a cable as well: nothing is lost
        let both = Facts { cable: true, ..wireless.clone() };
        assert!(!here("wifi", &both).used && here("wifi", &both).advised.is_none());
        let none = Facts { cable: true, ..Facts::default() };
        assert_eq!(here("wifi", &none).advised, Some(true), "nobody misses what isn't there");
        assert!(here("remote-desktop", &Facts { remote: true, ..Facts::default() }).used);
        // files that are printed into are no printer, but somebody may miss them
        assert_eq!(here("printing", &none).advised, None);
    }

    #[test]
    fn real_printers() {
        assert!(prints("USB001", "HP LaserJet") && prints("192.168.1.20", "Brother Generic"));
        assert!(
            !prints("PORTPROMPT:", "Microsoft Print To PDF") && !prints("nul:", "Send to Microsoft OneNote 16 Driver")
        );
    }

    /// Only looks, and every name that is asked for is in the list.
    #[test]
    fn this_pc() {
        let facts = look();
        println!("{facts:#?}");
        let source = include_str!("facts.rs").split("#[cfg(test)]").next().unwrap();
        let body = source.split("match id {").nth(1).unwrap();
        for id in body.lines().filter(|l| l.trim_start().starts_with('"')) {
            for name in id.split("=>").next().unwrap().split(" if ").next().unwrap().split('|') {
                let name = name.trim().trim_matches('"');
                if !name.contains(' ') && !name.ends_with(',') {
                    assert!(tweaks::find(name).is_some(), "{name}");
                }
            }
        }
    }
}
