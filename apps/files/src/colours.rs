//! Which colour a place or a kind of file has, so that the eye finds it before the name is read.

use fast_common::theme::{Theme, Tint};

use crate::archive;
use crate::listing::Item;

/// One of the folders every user has.
pub fn known(name: &str) -> Tint {
    match name {
        "Desktop" => Tint::Sky,
        "Downloads" => Tint::Green,
        "Documents" => Tint::Blue,
        "Pictures" => Tint::Teal,
        "Music" => Tint::Pink,
        "Videos" => Tint::Violet,
        _ => Tint::Yellow,
    }
}

/// The dot in front of a file's type. None: nothing is known about it.
pub fn kind(item: &Item) -> Option<Tint> {
    if item.folder {
        return Some(Tint::Yellow);
    }
    if archive::opens(&item.name) {
        return Some(Tint::Orange);
    }
    Some(match item.extension().as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "heic" | "heif" | "avif" | "tif" | "tiff" | "svg" | "ico"
        | "psd" | "jxl" | "dds" | "tga" | "exr" | "hdr" | "raw" | "dng" | "cr2" | "cr3" | "nef" | "arw" => Tint::Teal,
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" | "m4v" | "mpg" | "mpeg" | "ts" | "m2ts" | "flv" => Tint::Violet,
        "mp3" | "flac" | "wav" | "ogg" | "opus" | "m4a" | "aac" | "wma" | "mid" => Tint::Pink,
        "pdf" => Tint::Red,
        "txt" | "md" | "rtf" | "doc" | "docx" | "odt" | "log" | "epub" => Tint::Blue,
        "xls" | "xlsx" | "ods" | "csv" => Tint::Green,
        "ppt" | "pptx" | "odp" | "iso" | "img" | "vhd" | "vhdx" => Tint::Orange,
        "exe" | "msi" | "bat" | "cmd" | "ps1" | "lnk" | "url" | "msix" | "appx" => Tint::Sky,
        _ => return None,
    })
}

/// How full a drive is: calm, soon full, full.
pub fn used(theme: &Theme, part: f32) -> u32 {
    match part {
        p if p > 0.92 => theme.bad,
        p if p > 0.8 => theme.tint(Tint::Orange),
        _ => theme.accent,
    }
}
