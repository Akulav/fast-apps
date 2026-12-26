<div align="center">

<img src="assets/icons/fast-apps.png" width="128" height="128" alt="Fast Apps logo">

# Fast Apps

**Small, very fast apps for Windows, in place of the slow ones it comes with. Made by Akulav**

No bloat. No telemetry. No ads. No account.

[![Version](https://img.shields.io/github/v/release/Akulav/fast-apps?style=for-the-badge&label=version&color=3a8dff)](CHANGELOG.md)
[![Downloads](https://img.shields.io/github/downloads/Akulav/fast-apps/total?style=for-the-badge&color=f4b740)](https://github.com/Akulav/fast-apps/releases)
[![Commits](https://img.shields.io/github/last-commit/Akulav/fast-apps/main?style=for-the-badge&label=updated)](https://github.com/Akulav/fast-apps/commits/main)
[![Build](https://img.shields.io/github/actions/workflow/status/Akulav/fast-apps/ci.yml?branch=main&style=for-the-badge&label=build)](https://github.com/Akulav/fast-apps/actions/workflows/ci.yml)

![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?style=flat-square&logo=windows&logoColor=white)
![Rust](https://img.shields.io/badge/made%20with-Rust-B7410E?style=flat-square&logo=rust&logoColor=white)
![License](https://img.shields.io/badge/license-source--available-5c6270?style=flat-square)

[Download](#%EF%B8%8F-download) · [Fast Files](#fast-files) · [Fast Search](#fast-search) · [Fast Disk Space](#fast-disk-space) · [Fast Photo Viewer](#fast-photo-viewer) · [Updates](#-updates-and-privacy) · [Build](#%EF%B8%8F-building-from-source) · [Docs](#-documentation)

### [⬇ Download the latest release](https://github.com/Akulav/fast-apps/releases/latest)

</div>

---

| | App | |
| :-: | --- | --- |
| <img src="assets/icons/fast-files.png" width="40" alt=""> | [**Fast Files**](#fast-files) | A file explorer with tabs, folder sizes and instant search |
| <img src="assets/icons/fast-search.png" width="40" alt=""> | [**Fast Search**](#fast-search) | Finds any file while you type. A Windows service you can stop and remove with one click |
| <img src="assets/icons/fast-disk-space.png" width="40" alt=""> | [**Fast Disk Space**](#fast-disk-space) | A map of what fills your disk |
| <img src="assets/icons/fast-photo-viewer.png" width="40" alt=""> | [**Fast Photo Viewer**](#fast-photo-viewer) | Open a photo and see it. HDR, camera RAW, forty more formats |
| <img src="assets/icons/fast-apps.png" width="40" alt=""> | **Fast Apps** | The launcher: starts them, updates them together, turns the search on and off |

Every app has a dark and a light theme, follows Windows or your choice, and is drawn by the graphics card.

## ⬇️ Download

| Platform | File | Notes |
| :-- | :-- | :-- |
| 🪟 **Windows 10 / 11** (x64) | [`fast-apps-X.Y.Z-windows-x64-setup.exe`](https://github.com/Akulav/fast-apps/releases/latest) | All the apps, or the ones you tick. No admin rights needed. |

Every release also has `fast-apps-X.Y.Z-SHA256SUMS.txt`, so you can check your download. The setup is not code-signed, so Windows SmartScreen may warn about it: **More info → Run anyway**.

**Coming from Fast Photo Viewer 1.x?** It is part of Fast Apps now. Download the setup once by hand: it finds the old copy, replaces it and keeps your settings. From then on updates come by themselves again.

## Fast Files

![Fast Files](docs/images/fast-files.png)

| | |
| --- | --- |
| **There at once** | `System32` with its 5,000 files is on the screen about 0.11 s after the start. Explorer takes about 0.76 s for it on the same PC (middle of 5 runs each). |
| **Tabs** | `Ctrl+T`, middle click on a folder, or **Open in a new tab**. |
| **Instant search** | Type, and every file on the PC that fits is there. Everywhere or in this folder. |
| **Sizes of folders** | In the list, like those of files, and you can sort by them. Needs Fast Search. |
| **Pictures** | Thumbnails, loaded without holding up the list. |
| **Nothing in the way** | No ads, no "recommended", no cloud, no ribbon. A right click opens a short menu at once; **More from other programs…** has the rest. |
| **Windows' own copying** | Copy, move and delete use Windows' progress window and recycle bin. `Ctrl+Z` takes back moving and renaming. |
| **Replaces Explorer, if you like** | One switch: `Win+E` and folders opened by other programs open Fast Files. Off again just like that. The desktop and the taskbar stay Windows', and a program that starts Explorer by name still gets Explorer. |
| **Preview** | Pictures, documents and the beginning of text files, next to the list. |
| **ZIP** | Pack and unpack from the right-click menu, on all cores. Unpacking always makes a new folder. |

<details>
<summary><b>Keys</b> (also with <code>F1</code> in the app)</summary>

| Key | What it does |
| --- | --- |
| `Enter`, `Ctrl+Enter` | Open, open in a new tab |
| `Alt+←` `Alt+→` `Alt+↑`, `Backspace`, mouse back / forward | Back, forward, the folder above |
| `Ctrl+T` `Ctrl+W` `Ctrl+Tab` | New tab, close tab, next tab |
| `Ctrl+F`, `F3` | Search |
| `Ctrl+L`, `Alt+D` | Type a folder; `%AppData%` works too |
| Letters | Jump to a name |
| `Ctrl+C` `Ctrl+X` `Ctrl+V`, `Ctrl+Z` | Copy, cut, paste, undo |
| `Ctrl+Shift+C` | Copy the path |
| `F2`, `Ctrl+Shift+N` | Rename, new folder |
| `Delete`, `Shift+Delete` | To the recycle bin, for ever |
| `Ctrl+1` `Ctrl+2`, `Ctrl` and wheel | List, pictures |
| `Ctrl+H` | Hidden files |
| `Alt+Enter` | Properties |
| `Alt+P` | Preview |
| `F5` | Look again |
| `Ctrl+,` | Settings |

</details>

## Fast Search

An index of every file name, kept in memory by a small Windows service. It is **off until you turn it on**, in the launcher or in the settings of any app; Windows asks for permission once.

- **While you type.** Among 3.4 million files on three drives, a search takes 3 to 10 ms, and about 30 ms when a million match. New and renamed files are found about 0.1 s later.
- **Reads the drive's own list of files** instead of going through every folder, and follows the drive's journal of changes, so it is always up to date.
- **More than names:** `*.jpg`, `size:>100mb`, `date:today`, `photos\ rome`, `!not this`. [Everything you can type](docs/SEARCH.md#what-can-be-typed)
- **Yours to stop.** **Stop** frees its memory, without an administrator. **Remove** takes the service and its program off the PC. Uninstalling does too.
- **Private.** Names, sizes and dates only, in memory only: it never opens your files, writes no file and has no network code. Everyone on the PC finds only what they may see.
- **From a terminal too:** `fast-search find holiday ext:jpg`

More, and how it works: [docs/SEARCH.md](docs/SEARCH.md)

## Fast Disk Space

![Fast Disk Space](docs/images/fast-disk-space.png)

Every folder is a box as large as the space it takes, with its files inside. Click to go into a folder, right-click to show it in Fast Files or move it to the recycle bin. With Fast Search on, a whole drive is there at once; without it, a folder with 81,000 files takes 0.4 s.

## Fast Photo Viewer

| | |
| --- | --- |
| **Opens at once** | The file is decoded while the window is still being made. |
| **Instant next picture** | The neighbours are decoded ahead of time. Hold the arrow key and fly through a folder. |
| **Drawn by the graphics card** | Scaling, zooming and moving run on Direct3D 11. Only decoding uses the processor. |
| **Sharp** | High-quality scaling when smaller, the exact pixels at 100%, crisp squares from 400%. |
| **Right way up, right colours** | Follows the camera's orientation and converts colour profiles such as Display P3 to sRGB. |
| **HDR** | Photos from phones (Ultra HDR JPEG, HEIC), AVIF, JPEG XL, PNG, EXR and Windows' HDR screenshots light up on an HDR screen. On others the bright parts are toned down instead of cut off. |
| **Animations** | GIF, WebP and PNG play, with the same memory use however long they are. |
| **Huge pictures** | Panoramas and scans beyond 16384 pixels work. |
| **Turn and crop** | Saved as a new file next to the original, which is never changed. Turning a JPEG loses no quality. |
| **Up to date** | New, changed and deleted files show up when you come back to the window. |

What it leaves out on purpose: filters and retouching, albums, tags, accounts, cloud.

**Make it your default:** press `S` → **Default app** → **Make default**. Windows opens its page for Fast Photo Viewer; click each type there and pick the app. One click for everything is something Windows gives only to browsers.

#### Keys

| Key | What it does |
| --- | --- |
| `←` `→`, `Space`, `Backspace`, mouse back / forward | Previous, next picture |
| `Home` `End` | First, last picture |
| Mouse wheel, `+` `-` | Zoom. `Ctrl` and wheel: next picture (the settings can swap the two) |
| Double click | Whole picture ↔ 100% |
| `0`, `1` | Whole picture, 100% |
| Drag | Move a zoomed picture |
| `R`, `Shift+R` | Turn right, left |
| `C` | Crop: drag a selection, `Enter` saves a copy, `Esc` cancels |
| `Ctrl+S` | Save the turned copy |
| `F`, `F11`, `Enter` | Full screen |
| `Ctrl+C` | Copy the picture and the file |
| `Ctrl+O`, or drop a file or folder | Open |
| `I` | Details: size, date, camera, lens, exposure |
| `E` | Show in folder |
| `Delete` | Move to the recycle bin |
| `S` | Settings: HDR, mouse wheel, full screen, background, default app |
| `F1` | Show the keys |
| `Esc` | Leave full screen, close |

A right click has the same in a menu.

#### Formats

| | |
| --- | --- |
| **Built in, decoded in Rust** | JPEG, PNG, WebP, GIF, AVIF, HEIC / HEIF, JPEG XL, TIFF, BMP, SVG, PSD, ICO, TGA, DDS, QOI, HDR, EXR, PNM, Farbfeld |
| **Through Windows** | JPEG XR, and camera RAW (DNG, CR2, CR3, NEF, ARW, ORF, RW2, RAF, PEF, SRW) with the free *Raw Image Extension* from the Microsoft Store |

The format is read from the file's content, so a wrong extension doesn't matter. Animated AVIF and JPEG XL show their first frame. HDR needs *Use HDR* turned on in Windows' display settings.

**Saved copies** are called `photo (edited).jpg`. JPEG, PNG, WebP, TIFF and BMP stay what they are; other photos become JPEG, and pictures with transparent parts PNG. The camera's data (date, place, lens) is kept for JPEG, PNG and WebP, without its hidden preview picture, so nothing you cut away stays in the file. Cropped copies are in normal range; a turned JPEG keeps its HDR. Animations can't be saved.

#### Speed

From starting the program to the picture on screen, middle of 15 runs taking turns (Ryzen 9 9900X, Radeon RX 9070 XT, Windows 11, files already in the disk cache):

| Picture | Decoding | 1.1.0 | 1.2.0 |
| --- | --: | --: | --: |
| JPEG, 12 MP | 19 ms | 87 ms | **78 ms** |
| JPEG, 12 MP, HDR from a phone | 47 ms | 85 ms | **79 ms** |
| JPEG, 24 MP | 44 ms | 115 ms | **95 ms** |
| JPEG, 108 MP | 171 ms | 330 ms | **336 ms** |
| PNG, 3840 × 2160 | 63 ms | 112 ms | **93 ms** |
| WebP, 3840 × 2160 | 96 ms | 147 ms | **126 ms** |
| AVIF, 12 MP | 28 ms | 95 ms | **89 ms** |

Going through a folder of 40 JPEGs with 12 MP each as fast as it can: **85 pictures per second**, each on screen after 17 ms (the slowest: 37 ms).

The price is memory: the pictures around the current one are kept ready, about 500 to 600 MB with 12 MP photos.

Compared with Microsoft Photos 2026.11020 already running in the background (measured from outside, until the picture is visible in the window, middle of 5 runs, version 1.1.0):

| Picture | Fast Photo Viewer | Microsoft Photos |
| --- | --: | --: |
| WebP, 1536 × 1024 | 0.12 s | 1.10 s |
| JPEG, 6000 × 4000 (24 MP) | 0.14 s | 1.30 s |

Most of a small picture's time is Windows starting the program and the graphics driver. Once it is open, a neighbour decoded ahead shows at the next screen refresh.

Measure yours: `scripts\benchmark.ps1 <folder>`, with `-Compare <other exe>` to set two versions against each other.

## 🔄 Updates and privacy

Once a day the apps ask GitHub whether there is a newer version; that is their only connection to the internet, and the request carries nothing about you or your files. Turn it off in the launcher under **Updates**. Nothing is downloaded until you press **Update**: then the setup is checked against the release's SHA-256 and all the apps are updated together.

**Uninstall** in Windows' settings under **Apps → Fast Apps**. It takes the search service with it (Windows asks for permission) and leaves nothing behind.

## 🛠️ Building from source

Needs [Rust](https://rustup.rs) with the MSVC build tools, and [Inno Setup 6](https://jrsoftware.org/isinfo.php) for the setup.

```powershell
cargo build --release     # target\release\fast-*.exe
cargo test --workspace
iscc installer\fast-apps.iss
```

## 📚 Documentation

- [docs/SEARCH.md](docs/SEARCH.md): what can be searched for, the service, how to remove it, privacy and security
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): how the apps work inside, and why they are fast
- [docs/RELEASING.md](docs/RELEASING.md): versions, the changelog, and how a tag becomes a GitHub Release with checksums
- [CHANGELOG.md](CHANGELOG.md): what changed in each version
- [CLAUDE.md](CLAUDE.md): notes for AI coding assistants working on this repo

## 🙏 Credits

[image](https://github.com/image-rs/image), [zune-jpeg](https://github.com/etemesi254/zune-image), [heifer](https://github.com/HarpeLm/Heifer), [jxl-oxide](https://github.com/tirr-c/jxl-oxide), [resvg](https://github.com/linebender/resvg), [moxcms](https://github.com/awxkee/moxcms), [memchr](https://github.com/BurntSushi/memchr), [rayon](https://github.com/rayon-rs/rayon), [half](https://github.com/VoidStarKat/half-rs) and [windows-rs](https://github.com/microsoft/windows-rs). Third-party components keep their own licenses.

---

<div align="center">

**Made with ❤️ by [Akulav](https://github.com/Akulav)**

<sub>© 2026 Akulav. Source-available under the <a href="LICENSE">Akulav Source-Available License</a>.</sub>

</div>
