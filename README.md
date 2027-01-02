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

[Download](#%EF%B8%8F-download) · [Fast Files](#fast-files) · [Fast Search](#fast-search) · [Fast Notepad](#fast-notepad) · [Fast Documents](#fast-documents) · [Fast Disk Space](#fast-disk-space) · [Fast File Recovery](#fast-file-recovery) · [Fast Disk Eraser](#fast-disk-eraser) · [Fast Task Manager](#fast-task-manager) · [Fast Settings](#fast-settings) · [Fast Start](#fast-start) · [Fast Taskbar](#fast-taskbar) · [Fast Debloat](#fast-debloat) · [Fast Registry](#fast-registry) · [Fast Photo Viewer](#fast-photo-viewer) · [Fast Video Viewer](#fast-video-viewer) · [Updates](#-updates-and-privacy) · [Build](#%EF%B8%8F-building-from-source) · [Docs](#-documentation)

### [⬇ Download the latest release](https://github.com/Akulav/fast-apps/releases/latest)

</div>

---

| | App | |
| :-: | --- | --- |
| <img src="assets/icons/fast-files.png" width="40" alt=""> | [**Fast Files**](#fast-files) | A file explorer with tabs, folder sizes, instant search, and archives that open like folders |
| <img src="assets/icons/fast-search.png" width="40" alt=""> | [**Fast Search**](#fast-search) | Finds any file while you type. A Windows service you can stop and remove with one click |
| <img src="assets/icons/fast-notepad.png" width="40" alt=""> | [**Fast Notepad**](#fast-notepad) | A text editor with tabs that opens huge files at once and forgets nothing |
| <img src="assets/icons/fast-documents.png" width="40" alt=""> | [**Fast Documents**](#fast-documents) | Finds words in thousands of PDFs, Word files and other documents while you type |
| <img src="assets/icons/fast-disk-space.png" width="40" alt=""> | [**Fast Disk Space**](#fast-disk-space) | A map of what fills your disk |
| <img src="assets/icons/fast-file-recovery.png" width="40" alt=""> | [**Fast File Recovery**](#fast-file-recovery) | Finds deleted files and brings them back |
| <img src="assets/icons/fast-disk-eraser.png" width="40" alt=""> | [**Fast Disk Eraser**](#fast-disk-eraser) | Erases files, folders and free space, so that recovery programs find nothing |
| <img src="assets/icons/fast-task-manager.png" width="40" alt=""> | [**Fast Task Manager**](#fast-task-manager) | What the PC is doing, how warm it gets and how worn its disks are |
| <img src="assets/icons/fast-settings.png" width="40" alt=""> | [**Fast Settings**](#fast-settings) | Every setting of Windows, old and new, found as you type. And everything about the PC |
| <img src="assets/icons/fast-start.png" width="40" alt=""> | [**Fast Start**](#fast-start) | A Start menu like it used to be, with a search that knows your apps |
| <img src="assets/icons/fast-taskbar.png" width="40" alt=""> | [**Fast Taskbar**](#fast-taskbar) | A clean taskbar: your windows, the time, and little else |
| <img src="assets/icons/fast-debloat.png" width="40" alt=""> | [**Fast Debloat**](#fast-debloat) | Turns off ads and tracking in Windows, removes unwanted apps and what uninstalled ones left |
| <img src="assets/icons/fast-registry.png" width="40" alt=""> | [**Fast Registry**](#fast-registry) | A registry explorer with search and undo |
| <img src="assets/icons/fast-photo-viewer.png" width="40" alt=""> | [**Fast Photo Viewer**](#fast-photo-viewer) | Open a photo and see it. HDR, camera RAW, forty more formats |
| <img src="assets/icons/fast-video-viewer.png" width="40" alt=""> | [**Fast Video Viewer**](#fast-video-viewer) | Plays videos on the graphics card. HEVC and Dolby Digital built in |
| <img src="assets/icons/fast-apps.png" width="40" alt=""> | **Fast Apps** | The launcher: starts them, updates them together, removes the ones you don't want, and has the settings of all in one place. With an icon next to the clock |

Every app has a dark and a light theme, follows Windows or your choice, and looks the same as the others.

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
| **Tabs** | `Ctrl+T`, middle click on a folder, or **Open in a new tab**. Drag them into another order, open a closed one again, and start with those that were open last if you like. |
| **Instant search** | Type, and every file on the PC that fits is there. Everywhere or in this folder. |
| **Sizes of folders** | In the list, like those of files, and you can sort by them. Needs Fast Search. |
| **Pictures** | Thumbnails, loaded without holding up the list. |
| **Nothing in the way** | No ads, no "recommended", no cloud, no ribbon. A right click opens a short menu at once; **More from other programs…** has the rest. |
| **Safe copying** | Copy, move and delete are Windows' own, recycle bin and questions included. A card in the corner shows how far it is, with pause and stop. `Ctrl+Z` takes back moving, renaming and deleting, `Ctrl+Y` does it again. |
| **The recycle bin** | Look into it, put things back or empty it, without Explorer. |
| **Replaces Explorer, if you like** | One switch: `Win+E`, the recycle bin and folders opened by other programs open Fast Files. Off again just like that. The desktop stays Windows', and a program that starts Explorer by name still gets Explorer. |
| **Open and Save in other programs** | Where a browser or another program asks for a file, Fast Files opens in place of Windows' old window, with the same types, names and questions. One switch turns it off. Programs that put something of their own into that window, and those run as administrator, keep Windows'. |
| **Preview** | Pictures, documents and the beginning of text files, next to the list. |
| **Archives open like folders** | Double-click a ZIP, 7z, RAR or [any other](#archives): look around, search, sort, preview, open, drag files out. Passwords too. |
| **Properties** | Size with everything inside, dates, what opens it, read-only and hidden. For one file, a folder or many at once, and in archives. The SHA-256 checksum too, compared with the one you copied. |
| **A view for each folder** | Order, pictures or list: for all folders, or for one alone. |
| **Network drives** | Connect to a folder of a NAS or another PC step by step, and it is a drive here. Share a folder of yours the same way, [with addresses to copy](#in-the-network) for iPhone, Mac, Windows, Android and Linux. |
| **Rename like in Windows** | `F2`, or click the name of a selected file once more. |

#### In the network

**Home → Network** in Fast Files.

- **Connect to a PC or NAS:** its name, who you are there, which folder, and it has a drive letter. Windows does the connecting and keeps the password, if you want the drive again after a restart.
- **Share a folder:** choose it, say if others may only look or also change files, and pick a user name and a password. By default that name is an account made only for this: nobody can sign in to the PC with it, and it is gone when you stop sharing. Windows asks for an administrator once.
- **Then connect from anything:** the last page has the steps, the address, the name and the password for iPhone and iPad, Mac, Windows, Android and Linux, each with a button to copy.

Only networks you call your own are opened, never public ones, and Windows and program folders can't be shared. Removing Fast Files stops the sharing.

#### Archives

| | Open, search, extract | Make | Change what is inside |
| --- | :-: | :-: | :-: |
| ZIP | ✓ | ✓ | ✓ |
| 7z, TAR.GZ, TAR.XZ, TAR.ZST | ✓ | ✓ | |
| RAR (old and new, in parts, with password), CAB, LZH, TAR, TAR.BZ2, TAR.LZ4, TAR.LZMA, and single files in GZ, BZ2, XZ, ZST, LZ4, LZMA | ✓ | | |

- **Look inside** in the right-click menu opens what is a ZIP under another name: DOCX, XLSX, JAR, APK, EPUB and so on.
- **Extract** makes a new folder, unless the archive holds just one thing. Nothing is ever overwritten. `Esc` stops it.
- 116 MB in 1,376 files and folders take 0.21 to 0.38 s, depending on the format. Windows' own `tar.exe` takes 0.81 to 0.92 s for them on the same PC.
- RAR can't be made: its makers don't allow that. New archives have no password.

<details>
<summary><b>Keys</b> (also with <code>F1</code> in the app)</summary>

| Key | What it does |
| --- | --- |
| `Enter`, `Ctrl+Enter` | Open, open in a new tab |
| `Alt+←` `Alt+→` `Alt+↑`, `Backspace`, mouse back / forward | Back, forward, the folder above |
| `Ctrl+T` `Ctrl+W` `Ctrl+Tab`, `Ctrl+Shift+T` | New tab, close tab, next tab, open the closed one again |
| `Ctrl+F`, `F3` | Search |
| `Ctrl+L`, `Alt+D` | Type a folder; `%AppData%` works too |
| Letters | Jump to a name |
| `Ctrl+C` `Ctrl+X` `Ctrl+V`, `Ctrl+Z` `Ctrl+Y` | Copy, cut, paste, undo, redo |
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

## Fast Notepad

| | |
| --- | --- |
| **There at once** | The window with its text is on the screen about 0.05 s after the start, and a log of 300 MB after 0.13 s. Typing takes 2 ms, at its end too. |
| **Forgets nothing** | Close it without a question: tabs that were never saved are there again the next time, after a crash or a power cut too. |
| **Tabs** | Drag them into another order, bring closed ones back with `Ctrl+Shift+T`. A second file opens in the same window. |
| **Find and replace** | In this tab or in all, with regular expressions (`$1` in what to put there). It counts while you type. |
| **Many carets** | `Ctrl+click` adds one, `Alt+Shift+↑/↓` one in the line above or below, and dragging with `Alt` selects a column. |
| **Lines** | Sort, duplicate, move, join, remove double or empty ones, tidy the ends, upper and lower case. |
| **Colours** | For 25 languages, from C and Python to logs, INI files and Markdown. |
| **Any file** | UTF-8, UTF-16 and Western, with Windows' or Unix' line ends. Each is saved the way it was, or as you choose at the bottom. |
| **Careful** | The new file takes the old one's place only when it is complete. If another program changed it meanwhile, you are asked. |

**In the place of Windows' Notepad**, if you like: one switch in its settings, off at first. What opens with Notepad, and the word `notepad` in the Start menu and in `Win+R`, then opens Fast Notepad. It is only for you and needs no administrator. A program that starts Windows' `notepad.exe` by its full path still gets that one. To be rid of it altogether: **Settings → System → Optional features → Notepad → Remove**.

There are no plugins and no macros, and it doesn't print.

## Fast Documents

Point it at a folder, type, and see which documents have the words, on which page and in which sentence.

| | |
| --- | --- |
| **Fast** | 2,000 documents (71 MB) are read in about 1 second, once. After that a search takes less than half a millisecond, and opening the app again finds out in 17 ms that nothing is new. |
| **Remembers** | What was read is kept on the PC. Next time only new and changed documents are read, by themselves. |
| **Small** | About 50 MB with 2,000 documents open. Reading is done by a second process that ends when it is through, so a damaged file can't take the window along. |
| **Reads** | PDF, DOCX, DOC, RTF, ODT, PPTX, XLSX, ODS, ODP, EPUB, HTML, Markdown, plain text and more. Those it can't read, such as scans without text or files with a password, are listed. |
| **Finds** | All the words, `"words in a row"`, `-without`, beginnings of words, é with e, and the nearest word if you mistyped. |

`Enter` opens the document, and a click on a place opens a PDF at that page if your PDF app can do that. It doesn't read text in pictures, so a scan is only found by its name.

## Fast Disk Space

![Fast Disk Space](docs/images/fast-disk-space.png)

Every folder is a box as large as the space it takes, with its files inside. Click to go into a folder, right-click to show it in Fast Files or move it to the recycle bin. **Largest files** lists the biggest ones below it. With Fast Search on, a whole drive is there at once; without it, a folder with 81,000 files takes 0.4 s.

## Fast File Recovery

Deleting a file only frees its place: until something else is written there, it can be brought back. So stop using the disk, and search it soon.

| | |
| --- | --- |
| **Quick** | Reads the lists of files of NTFS, FAT and exFAT drives, where deleted files often still stand with their name and folder. |
| **Thorough** | Also looks at every part of the disk for the files themselves: pictures, videos, music, documents, archives and more. Works on formatted and damaged drives too, but then the names are gone. |
| **Look first** | Files show up while the search goes on. Pictures and text can be seen before you choose. |
| **Safe** | The disk is only read, and locked meanwhile if you like. Files go to another disk, never to the same one. |
| **Failing disks** | **Copy the disk first** makes an image file, and the search runs in that. |

On an SSD that Windows has already cleaned up (TRIM), deleted files are often gone within minutes: nothing can bring those back. Searching a disk needs an administrator, an image file doesn't.

## Fast Disk Eraser

The other way around: what it erases, Fast File Recovery can't bring back.

| | |
| --- | --- |
| **Files and folders** | Drop them in, or choose **Erase for good…** in Fast Files. They are overwritten, get another name and are deleted. |
| **Free space** | Overwrites what you deleted earlier. Your files stay. The drive is completely full while this runs. |
| **Once is enough** | Random data, once. Three and seven times are there for those who have to. |
| **Hard to do by accident** | Nothing starts until you hold the button. Drives, Windows, your programs and folders such as Documents are refused, links are never followed. |
| **Honest** | What could not be erased is listed with the reason, and can be tried again. **Check afterwards** reads everything back from the disk. |

SSDs and USB sticks decide themselves where they write, so an old copy can stay in a place no program can reach. To be sure with a whole SSD, encrypt it from the start. Backups, the cloud and earlier versions Windows kept are not touched either.

## Fast Task Manager

| | |
| --- | --- |
| **There at once** | The first list is on the screen about 0.1 s after the start, and watching it takes less than a tenth of a percent of the processor. |
| **Processes** | Processor, memory, disk, network and graphics of each, together with those that belong to it. End it or the whole tree, change its priority, pause it, find its file. Go to its window, or ask it to close as its X does. Those that don't answer are marked. |
| **Performance** | Processor (all cores too), memory, every disk, network and graphics card, with graphs that have a scale and a time axis. Each has its own colour; point at one to see what it was then. Who uses the most stands above it. |
| **Temperatures** | Of disks and graphics cards. That of the processor too, if HWiNFO or MSI Afterburner shares it: Windows keeps it for itself. |
| **Wear of disks** | How much of an SSD's life is used, what was written in all, hours, errors and warnings. Some of it needs an administrator. |
| **Startup apps, services** | Turn off what starts with Windows and see where it is. Start, stop and restart services, and choose when they start. |

## Fast Settings

- **Type what you want to change:** *dark mode*, *mouse speed*, *proxy*, *environment variables*. Around 1,400 settings are searched with every letter, in about a millisecond: those of Windows' settings app, of the old Control Panel, and of tools that neither of them mentions. A letter wrong is fine.
- **What people change is changed right here**, whether Windows has it in its settings, in the old Control Panel or nowhere: screens, sound, network and DNS, the look, Explorer, mouse and keyboard, programs that start with Windows, notifications, what apps may see and hear, time and formats, larger text and colour filters, power, printers, environment variables and services. What is shown is always what Windows says at that moment.
- **In place of Windows' settings**, if you like: one switch, off at first. `Win+I`, the entries of the desktop's menu and Fast Start open it then. Pages that are only in Windows still open there, and so does what other programs open.
- **A screen that stays black** is no problem: a new resolution goes back after 15 seconds unless you say that you can see it.
- **`Ctrl+Z`** takes back what you changed there.
- **The others open exactly where they are** in Windows: accounts and passwords, updates, Defender, the firewall, default apps, and pairing new devices. Windows lets no other program change these safely.
- **This PC:** Windows, the board and its BIOS, processor, each stick of memory, graphics and screens, disks, network cards, and every device with its driver. The same search finds it: *bios version*, *ram speed*. `Enter` copies the answer.
- **To send to somebody:** copy or save everything about the PC, if you like without names, addresses and serial numbers.
- In a terminal: `fast-settings --text bios version`.

The first start after an update of Windows takes some seconds until all of Windows' settings are in the list.

## Fast Start

A Start menu in two columns: your apps on the left, your folders and Windows' places on the right. It is **off until you turn it on**, and nothing in Windows is changed for it: turn it off and everything is as before.

- **Just type.** Apps come first, the ones you use most on top, and small typos don't matter. Then settings, then files, with Fast Search.
- **Opens in a few milliseconds** with the Windows key or a click on the Start button. Windows' own menu and search window are ended meanwhile, so they take no memory; a switch in the settings keeps them, and then `Shift` with either, or `Ctrl+Esc`, opens Windows' own menu.
- **Pin** apps with a right click. The arrow behind an app shows what you opened with it.
- `Ctrl+Shift+Enter` starts an app as administrator. `Ctrl+Shift+Esc` can open Fast Task Manager.

With more than one screen, it opens where you click, or for the key where the mouse is.

While a program that runs as administrator is in front, Windows keeps the key for itself and opens its own menu.

## Fast Taskbar

Start, your pinned apps, the open windows, and on the right the network, the volume and the clock. On every screen. It is **off until you turn it on**.

- Windows' own taskbar is only hidden, not changed. Turn this off, end it or let it crash, and Windows' own is back.
- A click opens, brings to front or minimizes. A right click pins, closes, and ends a program that hangs (**End task**). The mouse wheel over the volume changes it.
- **The arrow** shows the icons that other programs have next to the clock, and the name of the one under the mouse. A click or a right click on one does what it does in Windows' own taskbar. Drag one onto the bar and it stays there. With nothing behind it, there is no arrow. An icon goes when its app is closed, and comes back to its place with it.
- **Your order:** drag the apps to where you want them. Windows of the same app share a button or have one each, as you like.
- **Several screens:** a bar on each, and what you click opens on that screen. Choose if the bars show all apps or only those of their screen.
- **How busy the PC is**, if you like: rings, bars or graphs for the processor, the graphics card and memory. A right click on the bar turns them on, a click on them opens Fast Task Manager.
- What it doesn't have: numbers and progress on the icons, previews of windows, and the lists of recent files behind them. It doesn't save memory either, as Explorer keeps its own taskbar loaded.

## Fast Debloat

- **Step by step:** it asks what you do with the PC: print, use Bluetooth, play Xbox games, want tips and offers? What you don't use is turned off. It leaves out what is off already, and shows everything that will happen before it does.
- **Fast Apps instead of Windows' own**, in the same way: make Fast Notepad, Fast Photo Viewer and Fast Video Viewer the default, and remove Windows' ones if you like. Windows lets only you choose what opens some kinds of files; its page opens for those. A program that starts `notepad.exe` by its full address no longer finds it once the classic Notepad is removed.
- **Your programs:** installs winget, Microsoft's own tool for that, where it is missing, and updates everything with it.
- **Windows:** about 90 things in nine groups: ads, what Windows sends and remembers, Copilot and AI, devices such as printers, the network, games, the desktop, speed, and what companies add. It looks at the PC first: without a printer it recommends turning off printing, and what is in use it says so. Each says in plain words what you lose, and what is off already is shown as such.
- **Microsoft Edge and OneDrive, completely:** uninstalled, and then what they leave in folders and in the registry. With Edge go its bookmarks and passwords. Edge outside of Europe has to be told that it may go, which Microsoft does not support, and an update of Windows can bring it back. Your files in OneDrive stay where they are, and WebView2, which other apps show web pages with, stays too.
- **Apps** from the store that you didn't ask for. One that was used in the last month is never recommended.
- **Programs:** uninstalled with their own uninstaller, and then it looks for what they left.
- **Leftovers** of uninstalled apps: entries in the list of apps, shortcuts and startup entries that lead nowhere, folders nobody has used for months, and keys in the registry. *Sure* is what names a program that isn't there any more, *maybe* is what only looks forgotten. Folders that may hold saved games say so.
- **It only suggests.** Nothing is ticked before you do it. One button ticks what nobody misses.
- **Put back** undoes it: every switch to what it was before, not to what Windows comes with. Removed apps come back from Windows or the store, without what they had kept. Files are in the recycle bin, and registry keys are saved first.

It leaves alone what protects the PC: Defender, updates, the firewall and Windows' questions for permission. And it has none of the tricks that only promise speed. Expect a calmer Windows with less in the background, not a faster processor.

## Fast Registry

- **Search** through keys, names and texts: all 426,000 keys of a PC in about 5 seconds.
- **Undo.** `Ctrl+Z` takes back every change made in the window, deleted keys included. Those are also saved as a file first.
- **An address bar** that takes `HKCU\Software` and the like, favourites, back and forward.
- Every kind of value can be changed, and keys saved and read as `.reg` files. What reading a file changes is the one thing that can't be undone.
- What belongs to the whole PC can only be changed as administrator: the shield at the top opens the window again that way.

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
| `P` | Slide show |
| `Ctrl+P` | Print |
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

## Fast Video Viewer

| | |
| --- | --- |
| **There at once** | The first picture is on the screen 0.13 to 0.2 s after a double click. |
| **Played by the graphics card** | Decoding, scaling and drawing. 4K at 60 pictures per second without leaving one out. |
| **HEVC and Dolby Digital built in** | Windows sells one as an add-on and newer versions leave out the other. Both are decoded in Rust here. |
| **Subtitles** | SRT and VTT files with the video's name, next to it. `S` changes them. |
| **Sound tracks** | `A` goes through them. |
| **Speed** | From a quarter to three times, `[` and `]`. `,` and `.` go picture by picture. |

| Plays | |
| --- | --- |
| **Files** | MP4, M4V, MOV, MKV, WebM, AVI, WMV, ASF, TS, M2TS, MTS, MPG, VOB, 3GP |
| **Always** | H.264, HEVC (8 and 10 bit), AC-3, E-AC-3 |
| **With what Windows brings or your graphics card has** | AV1, Xvid and DivX, MJPEG, WMV, AAC, MP3 |
| **With a free add-on from the Microsoft Store** | VP9 and VP8 (*VP9 Video Extensions*), MPEG-2 (*MPEG-2 Video Extension*), Theora and Vorbis (*Web Media Extensions*). If one is missing, the window says which. |
| **Not** | ProRes, FLV, DTS sound |

`F1` shows the keys.

## 🔄 Updates and privacy

Once a day the apps ask GitHub whether there is a newer version; that is their only connection to the internet, and the request carries nothing about you or your files. Turn it off in the launcher under **Updates**. Nothing is downloaded until you press **Update**: then the setup is checked against the release's SHA-256 and all the apps are updated together.

**Only want some of them?** **Remove** next to an app in the launcher deletes it completely: program, shortcut, settings, "open with" entries, for Fast Search the service too. The others stay, updates don't bring it back, and **Get** does.

**Kind to your SSD.** Idle, the apps write nothing. No logs, no caches: the index of Fast Search lives in memory only. Fast Documents is the one that keeps something, the text of the documents it read, and writes only when there are new ones.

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

[image](https://github.com/image-rs/image), [zune-jpeg](https://github.com/etemesi254/zune-image), [heifer](https://github.com/HarpeLm/Heifer), [jxl-oxide](https://github.com/tirr-c/jxl-oxide), [resvg](https://github.com/linebender/resvg), [moxcms](https://github.com/awxkee/moxcms), [rars](https://github.com/bitplane/rars), [sevenz-rust2](https://github.com/hasenbanck/sevenz-rust2), [zip](https://github.com/zip-rs/zip2), [tar](https://github.com/composefs/tar-rs), [zlib-rs](https://github.com/trifectatechfoundation/zlib-rs), [ruzstd](https://github.com/KillingSpark/zstd-rs), [lzma-rust2](https://github.com/hasenbanck/lzma-rust2), [rust_h265](https://github.com/roticv/rust_h265), [memchr](https://github.com/BurntSushi/memchr), [rayon](https://github.com/rayon-rs/rayon), [half](https://github.com/VoidStarKat/half-rs) and [windows-rs](https://github.com/microsoft/windows-rs). Third-party components keep their own licenses.

---

<div align="center">

**Made with ❤️ by [Akulav](https://github.com/Akulav)**

<sub>© 2026 Akulav. Source-available under the <a href="LICENSE">Akulav Source-Available License</a>.</sub>

</div>
