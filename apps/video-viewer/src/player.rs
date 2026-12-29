//! Playing a file with Windows' own media engine: it finds the decoder (on the graphics card where there is one), keeps
//! picture and sound together and plays the sound. We ask it for the picture whenever the window is drawn.

use std::mem::ManuallyDrop;
use std::path::Path;

use fast_common::canvas::{Canvas, Rect, bitmap_properties};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::D2D1_ALPHA_MODE_IGNORE;
use windows::Win32::Graphics::Direct2D::{D2D1_BITMAP_OPTIONS_NONE, D2D1_INTERPOLATION_MODE_LINEAR, ID2D1Bitmap1};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::{VT_CLSID, VT_LPWSTR};
use windows::core::{BSTR, GUID, HSTRING, Interface, Result};
use windows_core::implement;

/// What the engine says has happened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum News {
    /// Length and size are known.
    Opened,
    /// The first picture can be shown.
    Picture,
    Ended,
    Failed,
    /// Playing or not has changed, or the place in the film.
    Changed,
}

#[implement(IMFMediaEngineNotify)]
struct Notify(Box<dyn Fn(News) + Send + Sync>);

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, _: usize, _: u32) -> Result<()> {
        let news = match MF_MEDIA_ENGINE_EVENT(event as i32) {
            MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA => News::Opened,
            MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY => News::Picture,
            MF_MEDIA_ENGINE_EVENT_ENDED => News::Ended,
            MF_MEDIA_ENGINE_EVENT_ERROR => News::Failed,
            MF_MEDIA_ENGINE_EVENT_PLAYING
            | MF_MEDIA_ENGINE_EVENT_PAUSE
            | MF_MEDIA_ENGINE_EVENT_SEEKED
            | MF_MEDIA_ENGINE_EVENT_FORMATCHANGE => News::Changed,
            _ => return Ok(()),
        };
        (self.0)(news);
        Ok(())
    }
}

/// The picture as it is on the screen now.
struct Picture {
    texture: ID3D11Texture2D,
    bitmap: ID2D1Bitmap1,
    size: (u32, u32),
}

pub struct Player {
    engine: IMFMediaEngineEx,
    device: ID3D11Device,
    picture: Option<Picture>,
    /// The time of the picture we have.
    shown: i64,
    /// The engine has a picture: before that it must not be asked for one.
    pub ready: bool,
}

pub struct Sound {
    pub stream: u32,
    pub name: String,
}

impl Drop for Player {
    fn drop(&mut self) {
        // ends its threads and its sound now, not when Windows lets go of it
        let _ = unsafe { self.engine.Shutdown() };
    }
}

impl Player {
    pub fn new(device: &ID3D11Device, news: impl Fn(News) + Send + Sync + 'static) -> Result<Self> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| drop(crate::decoders::register()));
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager: IMFDXGIDeviceManager = manager.unwrap();
            manager.ResetDevice(device, token)?;
            let mut wishes = None;
            MFCreateAttributes(&mut wishes, 3)?;
            let wishes: IMFAttributes = wishes.unwrap();
            let notify: IMFMediaEngineNotify = Notify(Box::new(news)).into();
            wishes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
            wishes.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
            wishes.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let engine: IMFMediaEngineEx = factory.CreateInstance(0, &wishes)?.cast()?;
            Ok(Player { engine, device: device.clone(), picture: None, shown: -1, ready: false })
        }
    }

    /// Opens a file and starts playing it.
    pub fn open(&mut self, path: &Path) -> Result<()> {
        (self.ready, self.shown) = (false, -1);
        let name = HSTRING::from(path);
        unsafe {
            // as a stream, because "#" and "%" mean something in an address. It only reads.
            let file = MFCreateFile(MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_FILEFLAGS_NONE, &name)?;
            self.engine.SetSourceFromByteStream(&file, &BSTR::from_wide(&name))?;
            self.engine.Play()
        }
    }

    pub fn play(&self, on: bool) {
        let _ = unsafe { if on { self.engine.Play() } else { self.engine.Pause() } };
    }

    pub fn playing(&self) -> bool {
        unsafe { !self.engine.IsPaused().as_bool() && !self.engine.IsEnded().as_bool() }
    }

    /// Seconds. 0 where it isn't known, as in a film that is still being recorded.
    pub fn length(&self) -> f64 {
        let length = unsafe { self.engine.GetDuration() };
        if length.is_finite() { length.max(0.0) } else { 0.0 }
    }

    pub fn time(&self) -> f64 {
        unsafe { self.engine.GetCurrentTime() }
    }

    /// `rough`: to the next complete picture, which is quicker while the mouse is still moving.
    pub fn seek(&self, time: f64, rough: bool) {
        let mode = if rough { MF_MEDIA_ENGINE_SEEK_MODE_APPROXIMATE } else { MF_MEDIA_ENGINE_SEEK_MODE_NORMAL };
        let length = self.length();
        let time = if length > 0.0 { time.min(length - 0.05) } else { time };
        let _ = unsafe { self.engine.SetCurrentTimeEx(time.max(0.0), mode) };
    }

    pub fn seeking(&self) -> bool {
        unsafe { self.engine.IsSeeking() }.as_bool()
    }

    /// One picture on or back, paused.
    pub fn step(&self, forward: bool) {
        let _ = unsafe { self.engine.FrameStep(forward) };
    }

    pub fn volume(&self, volume: f32, muted: bool) {
        unsafe {
            let _ = self.engine.SetVolume(volume as f64);
            let _ = self.engine.SetMuted(muted);
        }
    }

    pub fn speed(&self, speed: f64) {
        unsafe {
            let _ = self.engine.SetDefaultPlaybackRate(speed); // for the next file
            let _ = self.engine.SetPlaybackRate(speed);
        }
    }

    /// Width and height as they should be seen. None: only sound.
    pub fn size(&self) -> Option<(f32, f32)> {
        let (mut w, mut h, mut across, mut down) = (0, 0, 0, 0);
        unsafe {
            self.engine.HasVideo().as_bool().then_some(())?;
            self.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h)).ok()?;
            let _ = self.engine.GetVideoAspectRatio(Some(&mut across), Some(&mut down));
        }
        let height = if across > 0 && down > 0 { w as f32 * down as f32 / across as f32 } else { h as f32 };
        (w > 0 && h > 0).then_some((w as f32, height))
    }

    fn attribute(&self, stream: u32, key: &GUID) -> Option<PROPVARIANT> {
        unsafe { self.engine.GetStreamAttribute(stream, key) }.ok()
    }

    /// The sound tracks, by their language.
    pub fn sounds(&self) -> Vec<Sound> {
        let mut sounds = Vec::new();
        for stream in 0..unsafe { self.engine.GetNumberOfStreams() }.unwrap_or(0).min(100) {
            let kind = self.attribute(stream, &MF_MT_MAJOR_TYPE).and_then(|v| unsafe {
                let inner = &v.Anonymous.Anonymous;
                (inner.vt == VT_CLSID).then(|| *inner.Anonymous.puuid)
            });
            if kind != Some(MFMediaType_Audio) {
                continue;
            }
            let language = self.attribute(stream, &MF_SD_LANGUAGE).and_then(|v| unsafe {
                let inner = &v.Anonymous.Anonymous;
                if inner.vt == VT_LPWSTR { inner.Anonymous.pwszVal.to_string().ok() } else { None }
            });
            let number = sounds.len() + 1;
            let name = language.filter(|l| !l.is_empty() && l != "und");
            sounds.push(Sound { stream, name: name.map_or(format!("{number}"), |l| format!("{number} ({l})")) });
        }
        sounds
    }

    pub fn choose_sound(&self, sounds: &[Sound], chosen: usize) {
        unsafe {
            for (i, sound) in sounds.iter().enumerate() {
                let _ = self.engine.SetStreamSelection(sound.stream, i == chosen);
            }
            let _ = self.engine.ApplyStreamSelections();
        }
    }

    fn picture(&mut self, canvas: &Canvas, size: (u32, u32)) -> Result<&Picture> {
        if self.picture.as_ref().is_none_or(|p| p.size != size) {
            let about = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
                ..Default::default()
            };
            let mut texture = None;
            unsafe { self.device.CreateTexture2D(&about, None, Some(&mut texture))? };
            let texture = texture.unwrap();
            let look = bitmap_properties(DXGI_FORMAT_B8G8R8A8_UNORM, D2D1_ALPHA_MODE_IGNORE, D2D1_BITMAP_OPTIONS_NONE);
            let bitmap =
                unsafe { canvas.context.CreateBitmapFromDxgiSurface(&texture.cast::<IDXGISurface>()?, Some(&look))? };
            self.picture = Some(Picture { texture, bitmap, size });
            self.shown = -1;
        }
        Ok(self.picture.as_ref().unwrap())
    }

    /// Draws what is to be seen now. The graphics card scales it on the way from the decoder.
    pub fn draw(&mut self, canvas: &Canvas, area: Rect) -> Result<()> {
        if !self.ready {
            return Ok(());
        }
        let size = ((area.right - area.left).max(1.0) as u32, (area.bottom - area.top).max(1.0) as u32);
        self.picture(canvas, size)?;
        let now = unsafe { self.engine.OnVideoStreamTick() }.unwrap_or(-1);
        let picture = self.picture.as_ref().unwrap();
        if now != self.shown || self.shown < 0 {
            let whole = RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 };
            // fails between two films; the old picture stays then
            if unsafe { self.engine.TransferVideoFrame(&picture.texture, None, &whole, None) }.is_ok() {
                self.shown = now;
            }
        }
        unsafe {
            canvas.context.DrawBitmap(&picture.bitmap, Some(&area), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None)
        };
        Ok(())
    }

    /// Pictures shown, and those there was no time for.
    pub fn counts(&self) -> (u32, u32) {
        let get = |what| unsafe {
            let value = self.engine.GetStatistics(what).ok().map(ManuallyDrop::new);
            value.map_or(0, |v| v.Anonymous.Anonymous.Anonymous.ulVal)
        };
        (get(MF_MEDIA_ENGINE_STATISTIC_FRAMES_RENDERED), get(MF_MEDIA_ENGINE_STATISTIC_FRAMES_DROPPED))
    }
}
