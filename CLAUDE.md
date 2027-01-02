# CLAUDE.md

Notes for AI coding assistants working on Fast Apps (made by Akulav).

## What this is

Small, fast apps for Windows x64: Rust, Win32, Direct3D 11 / Direct2D, no UI framework. A workspace with one shared library (`crates/common`), the recovery engine (`crates/recovery`) and sixteen programs (`apps/`): the launcher (with the tray icon), Fast Photo Viewer, Fast Video Viewer, Fast Files, Fast Notepad, Fast Documents, Fast Disk Space, Fast File Recovery, Fast Disk Eraser, Fast Task Manager, Fast Settings, Fast Start, Fast Taskbar, Fast Debloat, Fast Registry and Fast Search (index, Windows service, command line). See `docs/ARCHITECTURE.md` and `docs/SEARCH.md`.

## Rules

- **Fast and small first.** Measure before and after a change to start-up, decoding, listing, searching or drawing: `scripts\benchmark.ps1 <folder> -Compare <old exe>` for photos, `--time <folder>` for Fast Files and Fast Disk Space, `fast-search bench <words>`. Nothing slow on a window's thread: use `cx.poster.run`.
- **Basic features only.** No library, tags, accounts or telemetry. The only network code is the update check in `crates/common/src/update.rs`. Folders in the network (`apps/files/src/network`) are left to Windows, and only when the user asks.
- **Never lose a file.** Photos: turning and cropping are the only edits, always saved as a new file (`edit.rs`). Files: everything goes through Windows' `IFileOperation`; deleting means the recycle bin unless the user holds `Shift`; undo never overwrites.
- **Fast File Recovery never writes to the disk it searches**: read-only handles, files and notes only to another disk, no override. Its handle must stay without a way to write.
- **Fast Disk Eraser destroys data.** Never run it in tests or by hand on anything but scratch files made for it, never on a real drive. It fails loudly: nothing is called erased that wasn't. Links are never followed, `Guard` in `erase.rs` is never weakened, and nothing is erased without confirming it in the window.
- **The search service** opens no files, writes nothing to the disk, has no network code, and shows users only what they may list themselves (`server.rs`). It must stay easy to stop and to remove, and removing it turns Windows' own index on again (`indexer.rs`). Its program runs from `Program Files`, never from a folder users can write to. The installed service can be older than the apps: new fields go at the end of a message and may be missing. When a test says that the service's sources changed, decide if `service::SINCE` has to go up: then every PC asks for permission again.
- **Fast Start and the Open/Save windows** put nothing into other programs and change nothing in Windows. Ending Windows' own menu and search window (`old.rs`) is fine, changing files or settings so that they can't start is not. A hook must return at once, keeps no keys, and whatever goes wrong, Windows' own menu or window must come back.
- **Fast Taskbar** only hides Windows' own taskbars, or shows one see-through for a moment (`veil`). The guard process (`own.rs`) must bring them back, and to be seen, however the bar ends, killed included.
- **Sharing folders** (`share.rs`): the side with an administrator's rights checks everything again, touches only accounts it made itself, and undoes what fails. The password never goes on a command line, into the registry or into a log. Never share a folder or make an account in tests or by hand without the user's yes.
- **Fast Notepad** never loses a text: a file is replaced only by a complete new one (`file.rs`), what isn't saved is written down (`session.rs`) and goes to the recycle bin when the app is removed. It takes Notepad's place only for the user and only with the switch (`crates/common/src/notepad.rs`), never in tests on the real keys. Its text is a list of pieces (`text.rs`): nothing may walk the whole of it on the window's thread.
- **Fast Documents** opens documents only to read them, in a process that may crash. What it keeps on the disk is checked when read, and written only when a document is new or changed.
- **Fast Debloat** only suggests: nothing ticked by itself. What was there is written down before a change and can be put back; files go to the recycle bin, keys are saved to a file before they go. Nothing that protects the PC goes into `tweaks.rs`, nor tricks that do nothing. Edge and OneDrive (`whole.rs`) go by fixed lists, never with the user's files or WebView2. The wizard (`wizard.rs`) never answers for the user and shows everything before it happens; winget only runs in a window the user sees. Never turn anything off or remove anything in tests or by hand but what the test made.
- **Fast Settings** changes only what is in `own.rs` or what a part of `live/` lists, reads it again afterwards, and opens Windows' own page for everything else. Accounts, updates, Defender, the firewall and default apps stay with Windows. What could leave a screen black is only tried until the user confirms it. In tests and by hand only values of the test's own are changed. In the place of Windows' settings (`instead.rs`) only with the switch, and never through `HKCU\Software\Classes\ms-settings`.
- **The registry** (`hive.rs`, Fast Registry): every change has an opposite (`change.rs`) and looks first if things are as they were. A key is read whole and saved before it is deleted; links are never followed.
- **Settings** that are a switch or a choice go into `crates/common/src/settings.rs`: the app and the launcher both show them from there.
- **`unsafe` only to call Windows**, and as little of it as possible. Sizes and pointers from outside (files, other programs) are checked first. What reads disks in `crates/recovery` forbids it.
- **Easy on the disk.** Nothing is written while an app is idle, and what is written again and again must have a limit for a whole day. Files in an archive become copies on the disk only when a program needs one (`archive::copies`), and those are cleaned up.
- **Archives:** an archive in a folder is a file like any other (`archive::is_entry` says what is in one; `is_inside` is for folders). Only ZIP can be changed. A changed one is written as a new file first, which then takes the old one's place (`pack.rs`). Names in an archive are never trusted (`archive::clean`).
- **Decoders are Rust**, with a licence that fits (MIT, Apache, BSD, Zlib; not GPL or AGPL). C code only as what Windows already ships.
- Anything that shows another window, a menu or a dialog, or resizes this one, runs through `cx.later` (in the photo viewer's `main.rs`: outside `with(...)`): Windows calls back into the window procedure.
- **A folder or a file is chosen inside the window that needs it** (`crates/common/src/folders.rs`), never in a second one, and with as few clicks as possible.
- **Every page is left the same way**: the arrow at the top left (`Page::new`), the mouse's back button and `Esc`. Nothing behind a page or a panel answers. What can be longer than the window goes into `Page::scrolled`.
- Colours come from the theme, shapes from `Canvas` (`card`, `panel`, `frosted`, `field`, `chosen`, `tile`, `badge`, `switch`) and places from `window::name`, `window::gear` and `page::side_bar`: no app has a look of its own. Everything is checked in dark and in light.
- Removing an app (`apps/launcher/src/remove.rs`) leaves nothing of it: what a new feature writes down must be deleted there and in the uninstaller.
- A new photo extension goes into `EXTENSIONS` in `apps/photo-viewer/src/decode.rs` **and** `installer/fast-apps.iss` (a test compares them).
- Plain language in the UI and docs. Never change the setup's AppId or the names of the release files.
- Don't write or forge `UserChoice` to become the default app: Windows protects it, and security software flags it.
- Keep "made with ♥ by Akulav" in the apps and the README.

## Commands

```powershell
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cargo build --release
cargo run -p fast-photo-viewer --example icons    # after editing assets/icons/*.svg
target\release\fast-search.exe run D:\folder      # try the search without installing the service
& "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" installer\fast-apps.iss
```

## Release

`docs/RELEASING.md`: notes under `## [Unreleased]`, `scripts\bump-version.ps1 patch|minor|major`, commit `vX.Y.Z: <summary>`, tag `vX.Y.Z`, push both. The tag publishes the release.
