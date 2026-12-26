# Changelog

All notable changes to Fast Apps are documented here. Up to 1.2.0 it was Fast Photo Viewer alone. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [2.1.0] - 2026-12-27

### Added

- **Fast Video Viewer.** Plays videos on the graphics card: H.264, HEVC, AV1, WMV, Xvid and more, in MP4, MKV, MOV, AVI, TS, WebM and others. HEVC and Dolby Digital are built in. Subtitles, sound tracks, speed, picture by picture, full screen.
- **Archives open like folders in Fast Files:** ZIP, 7z, RAR, TAR in all its kinds, GZ, BZ2, XZ, ZST, LZ4, LZMA, CAB, LZH, in parts and with passwords. Look around, search, sort, preview, open and drag files out. Files in a ZIP can be added, renamed and deleted.
- **Extract**, **Extract here**, **Extract to…** and **Pack as** ZIP, 7z, TAR.GZ, TAR.XZ or TAR.ZST. `Esc` stops it.
- **Properties in Fast Files** for files, folders, several at once and in archives, with what is inside a folder, and switches for read-only and hidden. Windows' own are one click further.
- **An icon next to the clock** shows what the search service does, its memory and its processor time, and stops or starts it. It starts with Windows if you like.
- **How far reading the drives is**, in the apps and at the icon.
- **Remove** next to every app in the launcher takes it off the PC and leaves nothing behind.
- **Sort by…** in the right-click menu.

### Changed

- The search index takes less memory and is read faster. Press **Update the service** in the launcher for it.
- Clicking the name of a selected file renames it, like in Windows.
- Scrolling in Fast Files takes a quarter to a half of the processor time it did.
- Right-click menus are drawn in the colours of the app, with symbols.
- A window closed while files are being copied disappears, and the copying still finishes.
- Names under pictures in Fast Files no longer touch the edge.

### Fixed

- Closing Fast Files in the middle of copying cut the copying off.

## [2.0.0] - 2026-12-26

Fast Photo Viewer becomes **Fast Apps**: four apps and a launcher, in one setup.

### Added

- **Fast Files**, a file explorer: tabs, search, sizes of folders, thumbnails, undo, and a right-click menu that opens at once. Preview, renaming many at once, packing and unpacking ZIP. One switch puts it in Explorer's place, `Win+E` included.
- **Fast Search**, an index of every file name in memory, kept up to date by a Windows service, and a command line for it. Off until you turn it on; one click stops it, another removes it.
- **Fast Disk Space**, a map of what fills a disk.
- **Fast Apps**, the launcher: starts the apps, updates them all together, adds those left out, and looks after the search service.
- **Light theme.** All apps follow Windows, or one choice for all of them.

### Changed

- The project is called `fast-apps` now, and so are its release files. **Copies of Fast Photo Viewer up to 1.2.0 don't find this update by themselves:** download the setup once. It replaces the old copy and keeps its settings.
- Updates of Fast Photo Viewer moved from its settings to the launcher. The switch for the daily check is there too, on again at first.

## [1.2.0] - 2026-12-23

### Added

- **HDR.** Phone photos with a gain map (Ultra HDR JPEG, HEIC), PQ and HLG pictures (AVIF, HEIC, JPEG XL, PNG), EXR, Radiance HDR and Windows' HDR screenshots use the brightness of an HDR screen. On other screens the bright parts are toned down instead of cut off.
- **A new settings page** with four parts: Viewing, Default app, Updates and About. New choices: HDR, what the mouse wheel does, start in full screen, black background.
- **Details** (`I`): size, date, camera, lens and exposure.
- `Ctrl` and the mouse wheel go to the next picture.
- `scripts/benchmark.ps1` and `--browse`, to measure opening and browsing.

### Changed

- Opens about a tenth faster: Windows' text input is no longer loaded for a window that takes no text.
- **Default app** shows the everyday types with a tick for each one that opens here, and follows along while you choose in Windows. The setup's last page leads there.

## [1.1.0] - 2026-12-23

### Added

- **Settings** (`S`, or the right-click menu).
- **Default photo viewer:** shows how many picture types open with this app and which are left, and opens the app's page in Windows' settings to choose them. Windows does not let an app do that by itself.
- **Updates:** asks GitHub once a day for a newer version (can be turned off) or on demand. One click downloads the setup, checks its SHA-256, installs it and reopens the picture.

- **Crop** (`C`): drag a selection, move it or its edges, `Enter` saves it.
- **Save turned pictures** (`Ctrl+S`). JPEGs are turned without losing quality.
- Both save a new file, `photo (edited).jpg`, next to the original, which is never changed.

### Changed

- The window has a smallest size, so the settings always fit.

## [1.0.0] - 2026-12-23

The first release.

### Added

- A photo viewer that draws everything on the graphics card (Direct3D 11) and decodes the next and previous pictures ahead of time.
- JPEG, PNG, WebP, GIF, AVIF, HEIC, JPEG XL, TIFF, BMP, SVG, PSD, ICO, TGA, DDS, QOI, HDR, EXR and PNM, decoded in Rust; animated GIF, WebP and PNG play. Camera RAW and JPEG XR through the codecs installed in Windows.
- Zoom, move, turn, full screen, copy, show in folder, delete to the recycle bin, drag and drop.
- Photo orientation (EXIF) and colour profiles (converted to sRGB).
- A setup that installs per user and adds the app to "Open with" and Settings → Default apps.
