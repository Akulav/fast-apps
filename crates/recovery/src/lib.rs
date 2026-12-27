//! Fast File Recovery engine.
//!
//! This crate has no GUI, network or install code. The GUI talks to it only through
//! [`start_scan`], [`start_recovery`], [`start_imaging`] and the read-only device API.
//!
//! Safety rule: nothing in this crate ever writes to a source device. [`device::SourceHandle`]
//! exposes reads only, and every handle to a source is opened read-only.
//!
//! Everything that reads what is on a disk, where any byte can be wrong, does without `unsafe`: the compiler
//! refuses it there.

#[forbid(unsafe_code)]
pub mod carve;
pub mod device;
#[forbid(unsafe_code)]
pub mod error;
#[forbid(unsafe_code)]
pub mod fs;
#[forbid(unsafe_code)]
pub mod image;
#[forbid(unsafe_code)]
pub mod io;
#[forbid(unsafe_code)]
pub mod kinds;
#[forbid(unsafe_code)]
pub mod recover;
#[forbid(unsafe_code)]
pub mod scan;
#[forbid(unsafe_code)]
pub mod signatures;
pub mod util;

pub use error::{CoreError, Result};
pub use image::{ImageEvent, ImageOptions, start_imaging};
pub use recover::{RecoverEvent, RecoverOptions, start_recovery};
pub use scan::{ScanEvent, ScanHandle, ScanMode, ScanOptions, Session, SourceSpec, start_scan};

/// Shared handle used to cancel a recovery or imaging job.
#[derive(Clone, Default)]
pub struct JobHandle {
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl JobHandle {
    pub fn cancel(&self) {
        self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(std::sync::atomic::Ordering::Relaxed)
    }
}
