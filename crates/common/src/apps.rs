//! The Fast Apps, and starting one from another. They sit next to each other in one folder.

use std::ffi::OsStr;
use std::path::PathBuf;

pub struct App {
    pub name: &'static str,
    pub exe: &'static str,
    pub what: &'static str,
}

pub const LAUNCHER: App =
    App { name: "Fast Apps", exe: "fast-apps.exe", what: "Starts, updates and sets up all the Fast Apps." };
pub const PHOTOS: App = App {
    name: "Fast Photo Viewer",
    exe: "fast-photo-viewer.exe",
    what: "Open a photo and see it. HDR, camera RAW and forty more formats.",
};
pub const FILES: App = App {
    name: "Fast Files",
    exe: "fast-files.exe",
    what: "A file explorer with tabs, folder sizes and instant search.",
};
pub const VIDEOS: App = App {
    name: "Fast Video Viewer",
    exe: "fast-video-viewer.exe",
    what: "Open a video and it plays. MP4, MKV, WebM, AVI and more.",
};
pub const DISK_SPACE: App = App {
    name: "Fast Disk Space",
    exe: "fast-disk-space.exe",
    what: "Shows what fills a disk, as a map you can walk into.",
};
pub const RECOVERY: App = App {
    name: "Fast File Recovery",
    exe: "fast-file-recovery.exe",
    what: "Finds deleted files on a disk, a card or a stick, and brings them back.",
};
pub const ERASER: App = App {
    name: "Fast Disk Eraser",
    exe: "fast-disk-eraser.exe",
    what: "Overwrites files and free space, so that recovery finds nothing.",
};
pub const SEARCH: App =
    App { name: "Fast Search", exe: "fast-search.exe", what: "The index behind the search, as a Windows service." };

pub const TASKS: App = App {
    name: "Fast Task Manager",
    exe: "fast-task-manager.exe",
    what: "What the PC is doing, how warm it gets and how worn its disks are.",
};
pub const START: App = App {
    name: "Fast Start",
    exe: "fast-start.exe",
    what: "A Start menu like it used to be, with a search that knows your apps.",
};
pub const DOCUMENTS: App = App {
    name: "Fast Documents",
    exe: "fast-documents.exe",
    what: "Finds words in thousands of PDFs and Word documents at once.",
};
pub const SYSTEM: App = App {
    name: "Fast System Info",
    exe: "fast-system-info.exe",
    what: "Everything about this PC, found as you type: BIOS, network card, serial numbers.",
};
pub const LEFTOVERS: App = App {
    name: "Fast Leftovers",
    exe: "fast-leftovers.exe",
    what: "Finds what uninstalled apps left behind, in folders and in the registry.",
};
pub const REGISTRY: App = App {
    name: "Fast Registry",
    exe: "fast-registry.exe",
    what: "A registry explorer with search, an address bar and undo.",
};
pub const TASKBAR: App = App {
    name: "Fast Taskbar",
    exe: "fast-taskbar.exe",
    what: "A clean taskbar: your windows, the time, and nothing else.",
};

impl App {
    /// Where it is, if it is installed.
    pub fn path(&self) -> Option<PathBuf> {
        let path = std::env::current_exe().ok()?.with_file_name(self.exe);
        path.exists().then_some(path)
    }

    /// Starts it. False if it isn't there.
    pub fn start<S: AsRef<OsStr>>(&self, arguments: impl IntoIterator<Item = S>) -> bool {
        self.path().is_some_and(|p| std::process::Command::new(p).args(arguments).spawn().is_ok())
    }
}

/// Opens the launcher's updates, or the project's page where there is no launcher.
pub fn open_launcher() {
    if !LAUNCHER.start(["--updates"]) {
        crate::shell::open(crate::update::PROJECT);
    }
}
