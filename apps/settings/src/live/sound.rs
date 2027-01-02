//! What plays sound and what hears it, and how loud.

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::*;
use windows::Win32::Storage::EnhancedStorage::PKEY_FileDescription;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, STGM_READ};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName};
use windows::core::{GUID, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, PWSTR, Result, interface};

use super::{Done, Kind, Live, is_ok, plain, wide, with_now};

const GROUP: &str = "Sound";

/// What Windows' own sound window uses to choose a device. It is not documented, and has been the same since Windows 7.
/// Only the eleventh of its functions is called; the others only keep their places.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicy: IUnknown {
    fn a(&self) -> HRESULT;
    fn b(&self) -> HRESULT;
    fn c(&self) -> HRESULT;
    fn d(&self) -> HRESULT;
    fn e(&self) -> HRESULT;
    fn f(&self) -> HRESULT;
    fn g(&self) -> HRESULT;
    fn h(&self) -> HRESULT;
    fn i(&self) -> HRESULT;
    fn j(&self) -> HRESULT;
    fn set_default(&self, device: PCWSTR, role: ERole) -> HRESULT;
}
const POLICY: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

fn all() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn id_of(device: &IMMDevice) -> Result<String> {
    Ok(unsafe { fast_common::shell::take_text(device.GetId()?) }.to_string_lossy().into_owned())
}

/// What there is: what Windows calls it, and its name.
fn devices(flow: EDataFlow) -> Result<Vec<(String, String)>> {
    unsafe {
        let list = all()?.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        let one = |at| -> Result<(String, String)> {
            let device = list.Item(at)?;
            let name = device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?;
            let name = fast_common::shell::take_text(PropVariantToStringAlloc(&name)?);
            Ok((id_of(&device)?, name.to_string_lossy().into_owned()))
        };
        Ok((0..list.GetCount()?).filter_map(|at| one(at).ok()).collect())
    }
}

fn now(flow: EDataFlow, role: ERole) -> Result<IMMDevice> {
    unsafe { all()?.GetDefaultAudioEndpoint(flow, role) }
}

fn volume(flow: EDataFlow) -> Result<IAudioEndpointVolume> {
    unsafe { now(flow, eConsole)?.Activate(CLSCTX_ALL, None) }
}

/// For what, in which direction, and for whom.
const WAYS: [(&str, &str, &str, EDataFlow, ERole); 4] = [
    ("out", "Speakers", "output speakers headphones playback default device", eRender, eConsole),
    ("out-calls", "Speakers for calls", "output communications headset default device", eRender, eCommunications),
    ("in", "The microphone", "input recording default device", eCapture, eConsole),
    ("in-calls", "The microphone for calls", "input communications headset default device", eCapture, eCommunications),
];

const EACH: &str = "How loud each program is";

/// The programs that play something, or did a moment ago: where they are, and their volume. One can have more than one.
fn players() -> Result<Vec<(String, ISimpleAudioVolume)>> {
    unsafe {
        let all: IAudioSessionManager2 = now(eRender, eConsole)?.Activate(CLSCTX_ALL, None)?;
        let all = all.GetSessionEnumerator()?;
        let one = |at| -> Option<(String, ISimpleAudioVolume)> {
            let session: IAudioSessionControl2 = all.GetSession(at).ok()?.cast().ok()?;
            let gone = session.GetState().ok()? == AudioSessionStateExpired;
            // zero: it says so itself that these are Windows' own sounds
            let windows = session.IsSystemSoundsSession().0 == 0;
            let path = if windows { String::new() } else { path_of(session.GetProcessId().ok()?)? };
            (!gone).then_some((path, session.cast().ok()?))
        };
        Ok((0..all.GetCount()?).filter_map(one).collect())
    }
}

fn path_of(process: u32) -> Option<String> {
    let (mut text, mut long) = ([0u16; 1024], 1024);
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let read = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(text.as_mut_ptr()), &mut long);
        let _ = CloseHandle(process);
        read.ok()?;
    }
    Some(wide(&text))
}

/// What a program calls itself, or the name of its file.
fn title_of(path: &str) -> String {
    let told = unsafe {
        let item: Result<IShellItem2> = SHCreateItemFromParsingName(&HSTRING::from(path), None);
        item.and_then(|i| i.GetString(&PKEY_FileDescription)).map(|t| fast_common::shell::take_text(t))
    };
    let told = told.map(|t| t.to_string_lossy().trim().to_string()).unwrap_or_default();
    let file = std::path::Path::new(path).file_stem().unwrap_or_default().to_string_lossy().into_owned();
    if told.is_empty() { file } else { told }
}

fn loud(part: f32) -> Kind {
    let now = ((part * 100.0).round() as u32).to_string();
    let steps = (0..=10).rev().map(|s| ((s * 10).to_string(), format!("{} %", s * 10))).collect();
    with_now(steps, &now, || format!("{now} %"))
}

pub fn list() -> Vec<Live> {
    let mut found = Vec::new();
    for (id, name, words, flow, role) in WAYS {
        let (Ok(all), Ok(now)) = (devices(flow), now(flow, role).and_then(|n| id_of(&n))) else { continue };
        found.push(Live::new(id, GROUP, name, words, with_now(all, &now, || "Something else".into())));
    }
    for (id, name, off, flow) in [
        ("volume", "Volume", "Sound", eRender),
        ("microphone-volume", "Volume of the microphone", "Microphone", eCapture),
    ] {
        let Ok(volume) = volume(flow) else { continue };
        if let Ok(part) = unsafe { volume.GetMasterVolumeLevelScalar() } {
            found.push(Live::new(id, GROUP, name, "volume level gain louder quieter", loud(part)).free());
        }
        if let Ok(mute) = unsafe { volume.GetMute() } {
            let kind = Kind::Switch(!mute.as_bool());
            found.push(Live::new(format!("{id}-on"), GROUP, off, "mute silent off quiet", kind));
        }
    }
    let mut each: Vec<Live> = Vec::new();
    for (path, volume) in players().unwrap_or_default() {
        let id = format!("app {path}");
        let Ok(part) = (unsafe { volume.GetMasterVolume() }) else { continue };
        if !each.iter().any(|e| e.id == id) {
            let name = if path.is_empty() { "Windows’ own sounds".into() } else { title_of(&path) };
            let words = "volume mixer program app level louder quieter";
            each.push(Live::new(id, GROUP, name, words, loud(part)).head(EACH).free());
        }
    }
    each.sort_by_key(|e| (e.id != "app ", e.name.to_lowercase()));
    found.extend(each);
    found
}

pub fn set(id: &str, value: &str) -> Done {
    let flow = if id.starts_with("in") || id.starts_with("microphone") { eCapture } else { eRender };
    if let Some(path) = id.strip_prefix("app ") {
        let part = value.parse::<f32>().map_err(|_| "It can’t be set to this.")? / 100.0;
        let all: Vec<_> = players().map_err(plain)?.into_iter().filter(|p| p.0 == path).collect();
        is_ok(!all.is_empty())?;
        let change =
            |p: &(String, ISimpleAudioVolume)| unsafe { p.1.SetMasterVolume(part.clamp(0.0, 1.0), std::ptr::null()) };
        return all.iter().try_for_each(change).map_err(plain);
    }
    unsafe {
        match id {
            "volume" | "microphone-volume" => {
                let part = value.parse::<f32>().map_err(|_| "It can’t be set to this.")? / 100.0;
                let change =
                    |v: IAudioEndpointVolume| v.SetMasterVolumeLevelScalar(part.clamp(0.0, 1.0), std::ptr::null());
                volume(flow).and_then(change).map_err(plain)
            }
            "volume-on" | "microphone-volume-on" => {
                volume(flow).and_then(|v| v.SetMute(value == "0", std::ptr::null())).map_err(plain)
            }
            _ => {
                let policy: IPolicy = CoCreateInstance(&POLICY, None, CLSCTX_ALL).map_err(plain)?;
                let device = HSTRING::from(value);
                // Windows' own window sets the first two together as well
                let roles = if id.ends_with("calls") { &[eCommunications][..] } else { &[eConsole, eMultimedia] };
                for role in roles {
                    policy.set_default(PCWSTR(device.as_ptr()), *role).ok().map_err(plain)?;
                }
                Ok(())
            }
        }
    }
}
