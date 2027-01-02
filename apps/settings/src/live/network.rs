//! The network: whom it asks for names, whether others may see this PC, the radios, and a proxy.

use std::net::IpAddr;

use fast_common::hive::{self, MACHINE, Place};
use fast_common::registry;
use windows::Devices::Radios::{Radio, RadioAccessStatus, RadioKind, RadioState};
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::Networking::NetworkListManager::*;
use windows::Win32::Networking::WinInet::{
    INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED, InternetSetOptionW,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{GUID, PWSTR};

use super::{Done, Kind, Live, choices, is_ok, plain, wide, with_now};

const GROUP: &str = "Network";
const PROXY: &str = "Proxy";
const INTERNET: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

/// Who answers, as Windows writes it: the old addresses, then the new ones.
const DNS: [(&str, &str, &str); 6] = [
    ("auto", "Automatic, from the router", ""),
    ("cloudflare", "Cloudflare (1.1.1.1)", "1.1.1.1,1.0.0.1|2606:4700:4700::1111,2606:4700:4700::1001"),
    ("cloudflare-safe", "Cloudflare, without malware", "1.1.1.2,1.0.0.2|2606:4700:4700::1112,2606:4700:4700::1002"),
    ("quad9", "Quad9, without malware", "9.9.9.9,149.112.112.112|2620:fe::fe,2620:fe::9"),
    ("google", "Google (8.8.8.8)", "8.8.8.8,8.8.4.4|2001:4860:4860::8888,2001:4860:4860::8844"),
    ("adguard", "AdGuard, without ads", "94.140.14.14,94.140.15.15|2a10:50c0::ad1:ff,2a10:50c0::ad2:ff"),
];

/// The cards that lead somewhere: what Windows calls them, and their names.
fn cards() -> Vec<(GUID, String)> {
    let mut table = std::ptr::null_mut();
    let mut found = Vec::new();
    unsafe {
        if GetIfTable2(&mut table).is_err() {
            return found;
        }
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), (*table).NumEntries as usize);
        for row in rows {
            // bit 0: a real device, bit 1: only a filter
            let bits = row.InterfaceAndOperStatusFlags._bitfield;
            if bits & 1 != 0 && bits & 2 == 0 && matches!(row.Type, 6 | 71 | 243 | 244) {
                found.push((row.InterfaceGuid, wide(&row.Alias)));
            }
        }
        FreeMibTable(table.cast());
    }
    found
}

fn written(card: &GUID, new: bool) -> String {
    let part = if new { "Tcpip6" } else { "Tcpip" };
    let key = format!(r"SYSTEM\CurrentControlSet\Services\{part}\Parameters\Interfaces\{{{card:?}}}");
    let text = hive::value(&Place::new(MACHINE, &key), "NameServer").and_then(|v| hive::text_in(&v.data));
    text.unwrap_or_default().replace(' ', ",")
}

/// One of ours, or as it is written.
fn dns_of(card: &GUID) -> String {
    let (old, new) = (written(card, false), written(card, true));
    let same = format!("{old}|{new}");
    match DNS.iter().find(|d| if d.2.is_empty() { same == "|" } else { d.2 == same }) {
        Some(known) => known.0.into(),
        None => [old, new].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(","),
    }
}

/// Addresses somebody has typed, in two kinds. None if one of them is none.
fn sorted(text: &str) -> Option<(String, String)> {
    let all: Option<Vec<IpAddr>> =
        text.split([',', ' ', ';']).filter(|t| !t.is_empty()).map(|t| t.parse().ok()).collect();
    let (new, old): (Vec<IpAddr>, Vec<IpAddr>) = all?.into_iter().partition(IpAddr::is_ipv6);
    let list = |all: Vec<IpAddr>| all.iter().map(IpAddr::to_string).collect::<Vec<_>>().join(",");
    Some((list(old), list(new)))
}

/// The same addresses, however they are written.
pub fn same(a: &str, b: &str) -> bool {
    sorted(a).is_some_and(|a| Some(a) == sorted(b))
}

fn write_dns(card: GUID, servers: &str, new: bool) -> Done {
    let mut text: Vec<u16> = servers.encode_utf16().chain([0]).collect();
    let settings = DNS_INTERFACE_SETTINGS {
        Version: DNS_INTERFACE_SETTINGS_VERSION1,
        Flags: (DNS_SETTING_NAMESERVER | if new { DNS_SETTING_IPV6 } else { 0 }) as u64,
        NameServer: PWSTR(text.as_mut_ptr()),
        ..Default::default()
    };
    unsafe { SetInterfaceDnsSettings(card, &settings) }.ok().map_err(plain)
}

fn connection(card: &GUID) -> Option<INetwork> {
    unsafe {
        let all: INetworkListManager = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL).ok()?;
        let list = all.GetNetworkConnections().ok()?;
        for _ in 0..100 {
            let mut one = [None];
            list.Next(&mut one, None).ok()?;
            let one = one[0].take()?;
            if one.GetAdapterId().ok()? == *card {
                return one.GetNetwork().ok();
            }
        }
        None
    }
}

fn radios() -> Vec<Radio> {
    let all = Radio::GetRadiosAsync().and_then(|r| r.join());
    all.map(|all| all.into_iter().collect()).unwrap_or_default()
}

pub fn list() -> Vec<Live> {
    let mut found = Vec::new();
    for radio in radios() {
        let (Ok(kind), Ok(state), Ok(name)) = (radio.Kind(), radio.State(), radio.Name()) else { continue };
        let words = match kind {
            RadioKind::WiFi => "Wi-Fi",
            RadioKind::Bluetooth => "Bluetooth",
            RadioKind::MobileBroadband => "Mobile data",
            _ => continue,
        };
        let id = format!("radio {words} {}", name.to_string_lossy());
        let kind = Kind::Switch(state == RadioState::On);
        found.push(Live::new(id, GROUP, words, "wireless radio airplane flight mode wifi wlan", kind).head("Wireless"));
    }
    for (card, name) in cards() {
        let add = |what: &str, title: &str, words: &str, kind: Kind| {
            Live::new(format!("{what} {card:?}"), GROUP, title, words, kind).head(&name).machine()
        };
        let now = dns_of(&card);
        let ways = DNS.iter().map(|d| (d.0.to_string(), d.1.to_string())).collect();
        let kind = with_now(ways, &now, || format!("By hand: {now}"));
        found.push(add("dns", "DNS server", "dns name server resolver internet ethernet wifi", kind).free());
        let hand = [written(&card, false), written(&card, true)];
        let kind = Kind::Words(hand.into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(","));
        found.push(add("dns-hand", "DNS servers by hand", "dns custom ip address manual", kind));
        if let Some(category) = connection(&card).and_then(|c| unsafe { c.GetCategory() }.ok())
            && category != NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED
        {
            let ways = choices([("1", "At home: PCs can find this one"), ("0", "Elsewhere: nobody finds it")]);
            let kind = with_now(ways, &category.0.to_string(), || "Something else".into());
            found.push(add("place", "This network is", "private public profile discovery firewall", kind));
        }
    }
    let text = |name: &str| registry::read_text(INTERNET, name).unwrap_or_default();
    let on = registry::read_number(INTERNET, "ProxyEnable") == Some(1);
    found.extend([
        Live::new("proxy", PROXY, "Go to the internet through a proxy", "server company", Kind::Switch(on)),
        Live::new("proxy-server", PROXY, "Address of the proxy", "server port", Kind::Words(text("ProxyServer"))),
        Live::new("proxy-not", PROXY, "But not for", "bypass exceptions local", Kind::Words(text("ProxyOverride"))),
        Live::new(
            "proxy-script",
            PROXY,
            "Address of a setup script",
            "pac automatic configuration url",
            Kind::Words(text("AutoConfigURL")),
        ),
    ]);
    found
}

fn set_proxy(name: &str, value: &str) -> Done {
    if value.is_empty() {
        registry::delete_value(INTERNET, name);
    } else {
        registry::write_text(INTERNET, name, value);
    }
    tell_internet();
    is_ok(registry::read_text(INTERNET, name).unwrap_or_default() == value)
}

/// What is open now takes it over.
fn tell_internet() {
    for what in [INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_OPTION_REFRESH] {
        let _ = unsafe { InternetSetOptionW(None, what, None, 0) };
    }
}

pub fn set(id: &str, value: &str) -> Done {
    match id {
        "proxy" => {
            registry::write_number(INTERNET, "ProxyEnable", (value == "1") as u32);
            tell_internet();
            return is_ok(registry::read_number(INTERNET, "ProxyEnable") == Some((value == "1") as u32));
        }
        "proxy-server" => return set_proxy("ProxyServer", value),
        "proxy-not" => return set_proxy("ProxyOverride", value),
        "proxy-script" => return set_proxy("AutoConfigURL", value),
        _ => {}
    }
    let (what, rest) = id.split_once(' ').ok_or("There is no such setting.")?;
    if what == "radio" {
        let name = rest.split_once(' ').map_or("", |r| r.1);
        let access = Radio::RequestAccessAsync().and_then(|a| a.join()).map_err(plain)?;
        if access != RadioAccessStatus::Allowed {
            return Err(
                "Windows doesn’t allow apps to switch radios. Its privacy settings have a switch for that.".into()
            );
        }
        let radio = radios().into_iter().find(|r| r.Name().is_ok_and(|n| n == *name));
        let to = if value == "1" { RadioState::On } else { RadioState::Off };
        let done = radio.ok_or("It is gone.")?.SetStateAsync(to).and_then(|s| s.join()).map_err(plain)?;
        return is_ok(done == RadioAccessStatus::Allowed);
    }
    let (card, _) = cards().into_iter().find(|c| format!("{:?}", c.0) == rest).ok_or("It is gone.")?;
    match what {
        "dns" | "dns-hand" => {
            let known = DNS.iter().find(|d| d.0 == value).map(|d| d.2.split_once('|').unwrap_or_default());
            let (old, new) = match known {
                Some((old, new)) => (old.to_string(), new.to_string()),
                None => {
                    sorted(value).ok_or("These are no addresses. They look like 1.1.1.1, with commas between them.")?
                }
            };
            write_dns(card, &old, false)?;
            write_dns(card, &new, true)
        }
        "place" => {
            let category = NLM_NETWORK_CATEGORY(value.parse().map_err(|_| "It can’t be set to this.")?);
            let network = connection(&card).ok_or("It is not connected.")?;
            unsafe { network.SetCategory(category) }.map_err(plain)
        }
        _ => Err("There is no such setting.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses() {
        for (_, _, servers) in &DNS[1..] {
            let (old, new) = servers.split_once('|').unwrap();
            assert_eq!(sorted(&format!("{new} {old}")), Some((old.to_string(), new.to_string())), "{servers}");
        }
        assert_eq!(sorted("1.1.1.1; 8.8.8.8"), Some(("1.1.1.1,8.8.8.8".into(), "".into())));
        assert!(same("2606:4700:4700:0::1111 1.1.1.1", "1.1.1.1,2606:4700:4700::1111") && !same("x", "x"));
        assert_eq!(sorted(""), Some(Default::default()), "nothing: automatic");
        assert!(sorted("1.1.1").is_none() && sorted("dns.example").is_none() && sorted("1.1.1.1\" & x").is_none());
    }
}
