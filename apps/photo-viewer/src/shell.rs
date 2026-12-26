//! Windows things around the picture: the clipboard, the Open dialog, the default app, the settings.

use std::path::{Path, PathBuf};

use fast_common::{registry, shell};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::decode::{Decoded, EXTENSIONS, Turn};

pub fn open_dialog(hwnd: HWND) -> Option<PathBuf> {
    let pattern = EXTENSIONS.iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(";");
    let pattern = HSTRING::from(pattern);
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filters = [
            COMDLG_FILTERSPEC { pszName: w!("Pictures"), pszSpec: PCWSTR(pattern.as_ptr()) },
            COMDLG_FILTERSPEC { pszName: w!("All files"), pszSpec: w!("*.*") },
        ];
        dialog.SetFileTypes(&filters).ok()?;
        dialog.Show(Some(hwnd)).ok()?;
        let name = dialog.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(name.0 as _));
        path
    }
}

/// The name of our file type in the registry, the same as in the setup script.
const PROG_ID: &str = "Akulav.FastPhotoViewer";

/// The picture types that open in another app, or where Windows still asks.
pub fn not_default() -> Vec<&'static str> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let apps = CoCreateInstance(&ApplicationAssociationRegistration, None, CLSCTX_INPROC_SERVER);
        let Ok::<IApplicationAssociationRegistration, _>(apps) = apps else {
            return EXTENSIONS.to_vec();
        };
        let ours = |extension: &&str| {
            let extension = HSTRING::from(format!(".{extension}"));
            let Ok(name) = apps.QueryCurrentDefault(&extension, AT_FILEEXTENSION, AL_EFFECTIVE) else {
                return false;
            };
            let ours = name.to_string().is_ok_and(|n| n == PROG_ID);
            CoTaskMemFree(Some(name.0 as _));
            ours
        };
        EXTENSIONS.iter().copied().filter(|e| !ours(e)).collect()
    }
}

/// Opens the app's page in Settings > Default apps. Only browsers get a button for everything there; other apps are
/// chosen type by type. Windows signs each choice and ignores or undoes any made elsewhere, and its "open with" question
/// offers apps that ask for it no more than "Just once".
pub fn windows_page() {
    register();
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    shell::open("ms-settings:defaultapps?registeredAppUser=Fast%20Photo%20Viewer");
}

/// The types photos come in.
pub const EVERYDAY: &[&str] = &["jpg", "jpeg", "png", "webp", "gif", "bmp", "tif", "tiff", "heic", "avif"];

/// Where this app's settings are.
pub const KEY: &str = "Software\\Akulav\\Fast Photo Viewer";

/// What the user chose on the settings page.
#[derive(Clone, Copy, Debug)]
pub struct Preferences {
    pub hdr: bool,
    /// The wheel zooms; otherwise it goes to the next picture.
    pub wheel_zooms: bool,
    pub full_screen: bool,
    pub black: bool,
}

impl Preferences {
    pub fn load() -> Self {
        let get = |name, default| registry::read_flag(KEY, name, default);
        Preferences {
            hdr: get("Hdr", true),
            wheel_zooms: get("WheelZooms", true),
            full_screen: get("FullScreen", false),
            black: get("Black", false),
        }
    }

    pub fn save(self) {
        let values = [
            ("Hdr", self.hdr),
            ("WheelZooms", self.wheel_zooms),
            ("FullScreen", self.full_screen),
            ("Black", self.black),
        ];
        values.into_iter().for_each(|(name, on)| registry::write_number(KEY, name, on as u32));
    }
}

/// What the setup writes, for a copy that was moved or built from source.
fn register() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let (exe, class) = (exe.display(), format!("Software\\Classes\\{PROG_ID}"));
    let capabilities = "Software\\Akulav\\Fast Photo Viewer\\Capabilities";
    registry::write_text(&class, "", "Picture");
    registry::write_text(&format!("{class}\\DefaultIcon"), "", &format!("{exe},0"));
    registry::write_text(&format!("{class}\\shell\\open\\command"), "", &format!("\"{exe}\" \"%1\""));
    registry::write_text(capabilities, "ApplicationName", "Fast Photo Viewer");
    registry::write_text(capabilities, "ApplicationDescription", "A fast photo viewer, made by Akulav");
    for e in EXTENSIONS {
        registry::write_text(&format!("{capabilities}\\FileAssociations"), &format!(".{e}"), PROG_ID);
        registry::write_text(&format!("Software\\Classes\\.{e}\\OpenWithProgids"), PROG_ID, "");
    }
    registry::write_text("Software\\RegisteredApplications", "Fast Photo Viewer", capabilities);
}

/// Copies the file (for Explorer, chats, mail) and the picture itself (for editors), turned as seen.
pub fn copy(hwnd: HWND, path: &Path, picture: Option<(&Decoded, Turn)>) -> Result<()> {
    shell::set_clipboard(Some(hwnd), || {
        shell::put(CF_HDROP.0 as u32, &shell::file_list(&[path.into()]))?;
        if let Some((picture, turn)) = picture {
            shell::put(CF_DIB.0 as u32, &dib(picture, turn))?;
        }
        Ok(())
    })
}

/// A 32-bit bottom-up bitmap; transparent parts become white.
fn dib(picture: &Decoded, turn: Turn) -> Vec<u8> {
    let (w, h) = (picture.pixels.width as usize, picture.pixels.height as usize);
    let (tw, th) = if turn.quarters % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = Vec::with_capacity(40 + w * h * 4);
    let size = (w * h * 4) as u32;
    for v in [40, tw as u32, th as u32, 1 | 32 << 16, 0, size, 0, 0, 0, 0] {
        out.extend(v.to_le_bytes());
    }
    let source = picture.pixels.rgba.as_chunks::<4>().0;
    for y in (0..th).rev() {
        for x in 0..tw {
            let (sx, sy) = turn.source(x, y, w, h);
            let [r, g, b, a] = source[sy * w + sx];
            let white = 255 - a;
            out.extend([b.saturating_add(white), g.saturating_add(white), r.saturating_add(white), 255]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::metadata::Orientation::*;

    /// What is copied must look like what is shown.
    #[test]
    fn copies_turned() {
        let source = image::RgbaImage::from_fn(3, 2, |x, y| image::Rgba([x as u8 * 10, y as u8 * 10, 7, 255]));
        for o in
            [NoTransforms, Rotate90, Rotate180, Rotate270, FlipHorizontal, FlipVertical, Rotate90FlipH, Rotate270FlipH]
        {
            let mut want = image::DynamicImage::ImageRgba8(source.clone());
            want.apply_orientation(o);
            let want = want.into_rgba8();
            let pixels = crate::decode::Pixels {
                width: 3,
                height: 2,
                rgba: source.as_raw().clone(),
                wide: false,
                transparent: false,
            };
            let picture = Decoded { pixels, size: (3.0, 2.0), turn: o.into(), animated: false, hdr: false };
            let data = dib(&picture, o.into());
            let (w, h) = want.dimensions();
            assert_eq!(data[4..12], [w.to_le_bytes(), h.to_le_bytes()].concat());
            for (x, y, p) in want.enumerate_pixels() {
                let at = 40 + ((h - 1 - y) * w + x) as usize * 4;
                assert_eq!(data[at..at + 4], [p[2], p[1], p[0], 255], "{o:?} at {x},{y}");
            }
        }
    }
}
