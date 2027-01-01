//! What stands on the right: the volume, the network, the battery and the language of the keyboard.

use std::cell::RefCell;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, HANDLE, NO_ERROR};
use windows::Win32::Globalization::*;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::AF_UNSPEC;
use windows::Win32::System::Com::*;
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, GetKeyboardLayoutList};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::{PCWSTR, Result};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Network {
    #[default]
    None,
    Cable,
    Wireless,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// In percent, and if it is off. None without anything to hear it with.
    pub volume: Option<(u32, bool)>,
    pub network: Network,
    /// In percent, and if it is being charged.
    pub battery: Option<(u8, bool)>,
    /// Only where there is more than one: "DE".
    pub language: Option<String>,
}

thread_local! {
    /// The device that plays sound can change: it is asked for again now and then.
    static SOUND: RefCell<Option<(IAudioEndpointVolume, Instant)>> = const { RefCell::new(None) };
}

/// Does something with the volume of what plays sound now. Needs COM.
pub fn with_sound<R>(what: impl Fn(&IAudioEndpointVolume) -> Result<R>) -> Option<R> {
    SOUND.with_borrow_mut(|sound| {
        if sound.as_ref().is_none_or(|s| s.1.elapsed() > Duration::from_secs(15)) {
            let find = || unsafe {
                let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                all.GetDefaultAudioEndpoint(eRender, eConsole)?.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
            };
            *sound = find().ok().map(|s| (s, Instant::now()));
        }
        let result = what(&sound.as_ref()?.0);
        if result.is_err() {
            *sound = None; // it was pulled out
        }
        result.ok()
    })
}

pub fn change_volume(by: f32) {
    with_sound(|s| unsafe {
        let now = s.GetMasterVolumeLevelScalar()?;
        if by > 0.0 {
            s.SetMute(false, std::ptr::null())?;
        }
        s.SetMasterVolumeLevelScalar((now + by).clamp(0.0, 1.0), std::ptr::null())
    });
}

pub fn mute() {
    with_sound(|s| unsafe { s.SetMute(!s.GetMute()?.as_bool(), std::ptr::null()) });
}

/// The network as it was last, when that was, and when Windows said that something about it changed.
static NETWORK: Mutex<(Network, Option<Instant>, Option<Instant>)> = Mutex::new((Network::None, None, None));

/// Windows says when a network or an address comes or goes.
pub fn listen() {
    unsafe extern "system" fn news(
        _: *const core::ffi::c_void,
        _: *const MIB_IPINTERFACE_ROW,
        _: MIB_NOTIFICATION_TYPE,
    ) {
        NETWORK.lock().unwrap().2 = Some(Instant::now());
        crate::watch::look_now();
    }
    let mut handle = HANDLE::default();
    let _ = unsafe { NotifyIpInterfaceChange(AF_UNSPEC, Some(news), None, 0, &mut handle) };
}

/// Looking is a lot of work for Windows, and hardly ever anything is different. The way out can come a little after the
/// news, so it is looked at for a while then.
fn network() -> Network {
    let (known, looked, news) = *NETWORK.lock().unwrap();
    let within = |at: Option<Instant>, seconds| at.is_some_and(|a| a.elapsed() < Duration::from_secs(seconds));
    if within(looked, 30) && !within(news, 10) {
        return known;
    }
    let now = look_at_network();
    let mut known = NETWORK.lock().unwrap();
    (known.0, known.1) = (now, Some(Instant::now()));
    now
}

/// The best way out: something that is up and leads further.
fn look_at_network() -> Network {
    let mut data = vec![0u64; 4 << 10];
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_DNS_SERVER | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_ANYCAST;
    for _ in 0..3 {
        let mut size = data.len() as u32 * 8;
        let first = data.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        match unsafe { GetAdaptersAddresses(AF_UNSPEC.0 as u32, flags, None, Some(first), &mut size) } {
            code if code == ERROR_BUFFER_OVERFLOW.0 => data = vec![0; size as usize / 8 + 512],
            code if code == NO_ERROR.0 => {
                let mut best = Network::None;
                let mut next = first.cast_const();
                while let Some(adapter) = unsafe { next.as_ref() } {
                    if adapter.OperStatus == IfOperStatusUp && !adapter.FirstGatewayAddress.is_null() {
                        if adapter.IfType != IF_TYPE_IEEE80211 {
                            return Network::Cable;
                        }
                        best = Network::Wireless;
                    }
                    next = adapter.Next;
                }
                return best;
            }
            _ => break,
        }
    }
    Network::None
}

fn battery() -> Option<(u8, bool)> {
    let mut now = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut now) }.ok()?;
    const NONE: u8 = 128;
    (now.BatteryFlag & NONE == 0 && now.BatteryLifePercent <= 100)
        .then_some((now.BatteryLifePercent, now.ACLineStatus == 1))
}

fn language() -> Option<String> {
    unsafe {
        if GetKeyboardLayoutList(None) < 2 {
            return None;
        }
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let language = GetKeyboardLayout(thread).0 as usize as u32 & 0xffff;
        let mut name = [0u16; 16];
        let length = GetLocaleInfoW(language, LOCALE_SISO639LANGNAME, Some(&mut name)) as usize;
        Some(String::from_utf16_lossy(name.get(..length.checked_sub(1)?)?).to_uppercase())
    }
}

/// Needs COM.
pub fn read() -> Status {
    let volume = with_sound(|s| unsafe {
        Ok(((s.GetMasterVolumeLevelScalar()? * 100.0).round() as u32, s.GetMute()?.as_bool()))
    });
    Status { volume, network: network(), battery: battery(), language: language() }
}

/// The time and the date as the user has them set in Windows, and the date in words.
pub fn clock(seconds: bool) -> [String; 3] {
    let mut out = [0u16; 128];
    let text = |length: i32, out: &[u16; 128]| String::from_utf16_lossy(&out[..(length as usize).saturating_sub(1)]);
    let user = PCWSTR::null(); // LOCALE_NAME_USER_DEFAULT
    unsafe {
        let flags = if seconds { TIME_FORMAT_FLAGS(0) } else { TIME_NOSECONDS };
        let length = GetTimeFormatEx(user, flags, None, None, Some(&mut out));
        let time = text(length, &out);
        let length = GetDateFormatEx(user, DATE_SHORTDATE, None, None, Some(&mut out), None);
        let date = text(length, &out);
        let length = GetDateFormatEx(user, DATE_LONGDATE, None, None, Some(&mut out), None);
        [time, date, text(length, &out)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_answers() {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let now = read();
        assert!(now.volume.is_none_or(|v| v.0 <= 100) && now.battery.is_none_or(|b| b.0 <= 100));
        let (short, long) = (clock(false), clock(true));
        assert!(long[0].len() > short[0].len() && short.iter().all(|t| !t.is_empty()), "{short:?} {long:?}");
    }
}
