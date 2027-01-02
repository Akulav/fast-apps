# How it works, and why

One Rust workspace: a shared library, the recovery engine and sixteen programs. No UI framework, no web view, no runtime to install.

This page explains each part twice: what it does, and why it does it that way. The *why* is what to read before changing something: most of what looks odd in the code is there because the obvious way was slower, or went wrong.

**Contents:** [Decisions](#the-decisions-behind-it) · [What all apps share](#shared) · [Launcher](#the-launcher) · [Files](#fast-files) · [Notepad](#fast-notepad) · [Documents](#fast-documents) · [Disk Space](#fast-disk-space) · [File Recovery](#fast-file-recovery) · [Disk Eraser](#fast-disk-eraser) · [Task Manager](#fast-task-manager) · [Settings](#fast-settings) · [Start](#fast-start) · [Taskbar](#fast-taskbar) · [Debloat](#fast-debloat) · [Registry](#fast-registry) · [Video Viewer](#fast-video-viewer) · [Photo Viewer](#fast-photo-viewer) · [Search](SEARCH.md) · [Checking a change](#checking-a-change)

## The decisions behind it

| Decision | Why | What it costs |
| --- | --- | --- |
| Windows' own functions instead of a UI framework | A window is up in about a tenth of a second, and an app is one file of a few MB | Lists, text fields and settings pages are our own code (`crates/common`) |
| Everything is drawn anew from the state, there are no widgets | Nothing can get out of step with what the app knows, and what is drawn also says where to click | A picture must be cheap to make: hence the kept lines of text and the lists that lay out only visible rows |
| One program per task, not one big one | You load only what you use, one that fails doesn't take the others along, and each can be left out | Some memory for each open window |
| Windows does what can lose files: copying, deleting, the recycle bin | Its code has met every odd drive and permission, and its undo and questions are known | We can't be faster than it there |
| Decoders in Rust | A photo or an archive from a stranger is the easiest way into a PC; safe Rust turns most such holes into an error message | Some formats need the codecs of Windows |
| No logs, no caches, no database | It keeps SSDs healthy, and leaves nothing to clean up or to go stale | The search index is read again after each start of Windows, which takes some seconds. The one exception is [Fast Documents](#fast-documents), which would be slow without |
| No driver, no code in other programs | Both can bring Windows down, and are what malware does | Temperatures of the processor come from programs that have a driver |

| Folder | Program | What it is |
| --- | --- | --- |
| [`crates/common`](../crates/common/src) | | Window, drawing, settings pages, themes, updates, the search service's messages |
| [`apps/launcher`](../apps/launcher/src) | `fast-apps.exe` | Starts, updates and sets up the others |
| [`apps/photo-viewer`](../apps/photo-viewer/src) | `fast-photo-viewer.exe` | Fast Photo Viewer |
| [`apps/video-viewer`](../apps/video-viewer/src) | `fast-video-viewer.exe` | Fast Video Viewer |
| [`apps/files`](../apps/files/src) | `fast-files.exe` | Fast Files |
| [`apps/notepad`](../apps/notepad/src) | `fast-notepad.exe` | Fast Notepad |
| [`apps/documents`](../apps/documents/src) | `fast-documents.exe` | Fast Documents |
| [`apps/disk-space`](../apps/disk-space/src) | `fast-disk-space.exe` | Fast Disk Space |
| [`apps/recovery`](../apps/recovery/src) | `fast-file-recovery.exe` | Fast File Recovery |
| [`crates/recovery`](../crates/recovery/src) | | Its engine: reading disks, finding files, copying them |
| [`apps/eraser`](../apps/eraser/src) | `fast-disk-eraser.exe` | Fast Disk Eraser |
| [`apps/task-manager`](../apps/task-manager/src) | `fast-task-manager.exe` | Fast Task Manager |
| [`apps/settings`](../apps/settings/src) | `fast-settings.exe` | Fast Settings |
| [`apps/start`](../apps/start/src) | `fast-start.exe` | Fast Start |
| [`apps/taskbar`](../apps/taskbar/src) | `fast-taskbar.exe` | Fast Taskbar |
| [`apps/debloat`](../apps/debloat/src) | `fast-debloat.exe` | Fast Debloat |
| [`apps/registry`](../apps/registry/src) | `fast-registry.exe` | Fast Registry |
| [`apps/search`](../apps/search/src) | `fast-search.exe` | The index, its service and a command line: [SEARCH.md](SEARCH.md) |

The programs sit next to each other in one folder and find each other there. Each works without the others.

## Shared

| File | What it does |
| --- | --- |
| `window.rs` | A window with its own title bar, events, and messages from other threads |
| `canvas.rs` | Boxes, text, symbols and pictures on Direct3D 11 / Direct2D |
| `glow.rs` | Highlights on springs: `Canvas::glow` glides between things, `Canvas::fade` turns one on and off |
| `scroll.rs` | The line beside a list that can be dragged, and wheels and touchpads |
| `page.rs` | Settings pages: the way back, cards, switches, choices, buttons, About. They scroll if the window is too small |
| `menu.rs` | Right-click menus in the colours of the theme |
| `theme.rs` | The colours of the dark and the light theme |
| `text.rs` | A text field; sizes, numbers and dates as text |
| `search.rs`, `query.rs` | Asking the search service; what can be typed |
| `service.rs` | Is the service there; installing, starting, stopping, removing it |
| `update.rs` | Finding, checking and installing a newer version |
| `pictures.rs` | Icons of apps, loaded on a thread of their own |
| `resident.rs` | The parts that stay in the background: starting, finding and ending them |
| `folders.rs` | Choosing a folder or a file inside of an app's window |
| `gpu.rs`, `services.rs`, `startup.rs` | Graphics cards, services and what starts with Windows, for Fast Task Manager, Fast Taskbar and Fast Settings |
| `settings.rs` | The settings of all apps in one list, for the apps and for the launcher |
| `notepad.rs` | Fast Notepad in the place of Windows' own, and back |
| `hive.rs` | The whole registry, for the apps that work on it: reading, changing, `.reg` files |
| `shell.rs`, `registry.rs`, `apps.rs` | Clipboard, recycle bin, drives; settings; the other apps |

An app implements `window::App`: `draw` puts everything on the canvas, `event` changes its state and asks to be drawn again. There are no widgets to keep in step: what is drawn also says where it can be clicked (`page::Spot`).

```text
 mouse, keys ──▶ event() ──changes──▶ the app's state ──▶ draw() ──▶ the screen
                   │  ▲                                     │
       cx.poster.run  │ a message with the answer           └─▶ where things can be clicked
                   ▼  │
              another thread: disk, network, sorting, decoding
```

**Three rules keep it fast.**

- *The window's thread never waits.* Anything that touches a disk or the network runs through `cx.poster.run(…)` and comes back as a message. Even asking whether a folder exists can take half a minute if it is on a server that is off, so an address typed into Fast Files is looked at on another thread too.
- *A window is drawn only when something changed.* Idle, the apps use no processor time, and minimized they draw nothing.
- *What isn't visible isn't made.* Lists lay out only their visible rows, icons are loaded when their row is drawn.

**Answers can be late.** Between a question and its answer the user may have gone somewhere else. So questions that can be overtaken carry a number, and an answer with an old number is dropped. Without that, the results of a slow folder would appear in the next one.

**One more keeps it working:** menus, dialogs and dragging run a message loop of their own and call back into the window, so they go through `cx.later(…)`, which runs them after the event. (The photo viewer has its own window code: there it is "outside `with(…)`".)

**Closing doesn't cut anything off.** Work that must not end half-way holds a `window::Busy`. A window that is closed meanwhile disappears, and the program ends when the work is done.

### Details that are there for a reason

- **Text.** Laying out a line takes longer than anything else in a picture, and most lines are the same in the next one. The canvas keeps them, and drops those that the last picture didn't need only once the picture is done: dropping them in between would throw away what the same picture still uses.
- **Order of names** (`shell::sort_by_name`). "a2" comes before "a10", as in Explorer. Explorer's own comparison can say that A comes before B, B before C and C before A, and a sort that relies on it may end the program. So each name gets a key from Windows first, and the keys are compared: a clear order, and quicker, because each name is worked out once instead of at every comparison.
- **While something moves** each picture waits for the screen. Some graphics drivers are set not to wait, as many players have it; then the canvas waits for Windows itself, or it would draw a thousand pictures a second.
- **The clipboard** belongs to one program at a time, and programs that keep a history open it right after every change. So opening it is tried again for a moment before giving up.
- **Mouse wheels and touchpads.** A touchpad sends many small parts of a notch. `scroll::Wheel` adds them up, so that both move a list equally far.
- **A new graphics driver** makes everything on the graphics card invalid. The program then opens itself again in the same place instead of trying to repair a window that can't be drawn.
- **Ending** (`window.rs`) ends the program at once, without telling every library goodbye: DirectX crashes when it is asked to tidy up that late. Everything worth keeping is written before.
- **Texts that Windows hands over** must be given back to it. That happens in one place, `shell::take_text`.

### Writing to the disk

Idle, no app writes anything. Settings are a few values in the registry, written when one is changed or a window is closed, and the blurred wallpaper, written when there is another one. There are no logs, no caches and no databases: thumbnails come from Windows' own, the index lives in memory only. What is written is what you asked for: a copied file, an archive, a saved picture. There are three exceptions. Fast Notepad writes down what you typed and didn't save, some seconds after you stopped: no more than 1 GB in a day, and for large texts less often. Fast Documents keeps the text of the documents it read, and writes only when one is new or changed. And files opened from inside an archive: a program can only open what is on the disk, so they are taken out to `%TEMP%\Fast Files`, only the ones you open, and deleted a day later.

### The look

One set of shapes, so that all windows belong together. Nothing in an app draws its own:

| | For |
| --- | --- |
| `Canvas::backdrop`, `frosted` | What is behind everything: the wallpaper as through frosted glass (`frost.rs`) |
| `Canvas::card` | What belongs together: lets the background through. Corners: `CARD` |
| `Canvas::panel`, `shadow` | What lies over the rest, on glass of its own: nothing of the window is seen through it. Corners: `PANEL` |
| `Canvas::field`, `chosen`, `tile`, `badge`, `switch`, `resting` | Where one can write; the chosen one of a few; a symbol in its colour; a white one on a strong colour; a switch; a button with nothing to do. Corners: `CONTROL` |
| `Canvas::roll`, `clip`, `page::within` | Lists that are scrolled by whole rows and roll there |
| `Canvas::arriving`, `glide`, `rise` | What moves: a new page, scrolling, a window without a frame that opens |
| `window::name`, `window::gear` | The name at the top left, the settings next to the window's own buttons |
| `page::side_bar`, `Page::side_item` | Every side bar |

**The glass** is no blur of what is behind a window at that moment: Windows does that only while its transparency is on, and the graphics card has to do it again for every frame. Instead the wallpaper is made as small as 64 × 36, blurred once, and kept in the registry (7 KB, written only when there is another wallpaper), so a window has it in its first frame. It is drawn where it lies on the screen, so moving a window shows another part. Where the processor draws (the taskbar, the Start menu), it is stretched once and kept: doing it again for each frame took 11 % of a core for a clock with seconds. Whatever the wallpaper, the glass is made so dark or so light that all text stays readable; a test tries the worst colours. While no wallpaper is known, a soft light in two corners takes its place. Such pictures are stretched because gradients of Direct2D took 3.5 MB in every window.

The accent colour is for what is on, for the main button and for progress, not for what is merely chosen.

### Themes

System, Light or Dark, one choice for all apps (`Theme` in the registry). A change is announced to all open windows, which redraw at once. In the photo viewer it is for the settings; behind photos it can stay black.

### Settings

In `HKEY_CURRENT_USER\Software\Akulav`, a key per app: `Fast Apps` (theme, updates), `Fast Photo Viewer`, `Fast Video Viewer`, `Fast Files`, `Fast Notepad`, `Fast Disk Space`, `Fast File Recovery`, `Fast Disk Eraser`, `Fast Task Manager`, `Fast Start`, `Fast Taskbar`, `Fast Debloat` (also what was there before each change), `Fast Registry`, `Fast Documents`, `Fast Settings`. The uninstaller removes them, and what is kept in `%LOCALAPPDATA%\Akulav`: Fast Notepad's list of tabs (texts that were never saved go to the recycle bin), what Fast Documents read, searches of Fast File Recovery, and copies of keys that Fast Debloat and Fast Registry deleted, and the names of Windows' settings. Two apps had other names until 2.8 (Fast System Info, Fast Leftovers): `apps::renamed` takes over what they kept, and the setup still calls their components `systeminfo` and `leftovers`, so that an update gives the new ones to whoever had the old.

The simple ones stand in `settings.rs`, once: the app's own settings page and the launcher's show the same entry. A change made in the launcher is announced to all windows (`Event::Settings`); what has no window is started with `--follow`. `FAST_APPS_SETTINGS=Usage=1,UsageLook=2` gives a window that is only looked at (`FAST_APPS_ASIDE`) other ones than the user has. The launcher needs no app to be open for it, and no app needs the launcher. This saves no memory, as a settings page isn't there before it is opened; it saves looking for it.

### Updates

- Shortly after an app starts (`update::soon`: once its window is drawn, so that it isn't slowed down), if the last check is over a day old, a thread asks `github.com/…/releases/latest` where it leads: that address holds the newest version. The answer is shared by all the apps. If the repository was renamed, GitHub's redirect is followed, within github.com only.
- An app only says that there is an update; the launcher installs it. It downloads `fast-apps-X.Y.Z-windows-x64-setup.exe` and `…-SHA256SUMS.txt`, and if the SHA-256 matches runs the setup silently on the same folder (`/LAUNCH=1`), which opens the launcher again.
- **Get**, for an app that was left out, is the same setup with `/ADD=<component>`.
- A copy without the setup's uninstaller next to it (built from source) opens the release page instead.
- The service's program is a copy, and replacing it needs an administrator. The launcher does it after an update (`service::keep_up`), but only if the service is older than `service::SINCE`, the last version that changed something in it, and asks only once for each. A test keeps a number for the service's sources and fails when they change, so nobody forgets to decide that.
- The file names are part of this: installed copies look for them.

## The launcher

| File | What it does |
| --- | --- |
| `main.rs` | The apps, updates, the search service, themes |
| `tray.rs` | The icon next to the clock |
| `remove.rs` | Taking one app off the PC |

- **The tray icon** is `fast-apps.exe --tray`, started with Windows if you like. It opens no graphics device, asks the service how it is only every few seconds, and takes 2 to 3 MB.
- **Remove** closes the app, deletes its program, its shortcut, its settings and what it told Windows about itself, and notes in the setup's own list that it is not wanted, so that an update doesn't bring it back. Fast Files stops sharing folders and gives Explorer its place back first, and other programs their Open and Save windows; Fast Settings gives `Win+I` back; Fast Start ends; Fast Taskbar shows Windows' own again; Fast Search takes the service along. **Get** brings an app back.

## Fast Files

| File | What it does |
| --- | --- |
| `main.rs` | Tabs, keys, mouse, commands |
| `view.rs` | Drawing, and where everything is |
| `tab.rs` | One tab: its place, its history, what is selected |
| `listing.rs` | Reading a folder, sorting, noticing changes |
| `find.rs` | Searching: with the service, or folder by folder |
| `icons.rs` | Icons and thumbnails, loaded by three threads |
| `archive.rs` | Looking into archives and taking files out |
| `pack.rs` | Making archives, changing ZIP archives |
| `work.rs` | Work with archives on a thread of its own |
| `facts.rs` | Properties |
| `progress.rs` | How far copying is, pausing and stopping it |
| `bin.rs` | The recycle bin |
| `ops.rs` | Copy, move, delete, rename, drag and drop, Explorer's menu |
| `dialogs.rs` | Taking the place of other programs' Open and Save windows |
| `settings.rs` | The settings page |

- A folder is read with one call per few hundred files, which brings names, sizes and dates together: no file is opened. That is most of the difference to Explorer, which also asks every program that added itself to it.
- An address that is typed or pasted is looked at in the background, and only then opened, or complained about. If you went somewhere else meanwhile, nothing happens.
- A search asks the service first. If it is gone, Fast Files goes through the folders itself, which is slower. Where everything was to be searched, that is your own folder instead of all drives.
- Icons are asked for by file type, once each. Only programs, shortcuts and thumbnails need the file itself, and those come later without holding anything up.
- Copying, moving and deleting are Windows' own (`IFileOperation`): its questions, its recycle bin. `progress.rs` stands in for its progress window and draws the cards in the corner. Emptying the recycle bin and putting things back still use Windows' window. Undo moves things back and never over another file.
- **Archives are places like folders:** `C:\photos.zip\summer` is a path like any other. The list of files is read once and kept; the files themselves are read when they are taken out. ZIP is unpacked on all cores, other formats have to be read from front to back, with their small files written by eight threads.
- Files are taken out under the names Windows allows and never over another file or outside the folder. A file from the internet stays marked as one. If it is stopped or fails, what was already taken out is deleted again, and only that: each file and folder that was really made is noted, so a folder that was there before stays.
- Dragging or copying out of an archive hands over the files only once the other program asks for them. Fast Files itself gets the place in the archive, and takes them out right where they should go.
- A ZIP is changed by writing a new one, in which everything else is copied without unpacking it, and putting that in the old one's place.
- The right-click menu is the app's own and opens at once. **More from other programs…** (or `Shift`) builds Explorer's, with everything others added to it.
- **Replace Explorer** (`crates/common/src/explorer.rs`) adds a verb for folders and drives and a command for `Win+E` under `HKEY_CURRENT_USER\Software\Classes`. What was set before is remembered and put back when it is turned off or the app is uninstalled. Programs that start `explorer.exe` themselves stay Windows'.
- **A folder or a file is chosen in the window that needs it** (`folders.rs` in `crates/common`), by every app. A second window can end up behind the first, which is locked until it is answered. Parts such as this one and the pages of the network have messages of their own: `Cx::part` wraps them into those of the app.
- **Open and Save in other programs** puts nothing into other programs and changes nothing in Windows. `fast-files.exe --dialogs` sleeps in the background (2 MB) until Windows says that such a window opens. It makes that one invisible before it is ever seen and starts `fast-files.exe --pick`, which reads what is asked for, and in the end writes the choice into Windows' window and presses its button. So the program gets its answer from Windows, with all of Windows' own checks. Our window belongs to Windows' one (`belongs_to`), so it stays above the program that waits. Windows' window is simply made visible again if it holds something a program added, if Fast Files ends without an answer, or if the answer is not taken.

### Folders in the network

Pages in the window of Fast Files (`--network` and `--share <folder>` open it there), in `apps/files/src/network`.

| File | What it does |
| --- | --- |
| `connect.rs` | Finding PCs, signing in, drive letters |
| `share.rs` | Sharing a folder, and stopping it |
| `mod.rs`, `view.rs` | The pages, step by step |

- **Windows does all of it.** We have no network code: signing in is `WNetAddConnection2`, the password goes into Windows' own safe (`CredWrite`) and nowhere else.
- **Sharing needs an administrator**, so the program starts itself once more with those rights, does that one thing and ends. What to do, and the password, go through a pipe with a random name that only this process may use: every program can read a command line.
- **That side trusts nothing.** It checks names and folders again, and never touches an account that it didn't make (`OURS`).
- **A new account by default.** It is in no group and Windows is told not to let it sign in to the PC (`only_from_network`), so a password that gets known opens that one folder and nothing else. The share lets in only this account.
- **What fails is undone**, and stopping undoes everything: the share, the right on the folder, the account, and Windows' service for sharing if it was off before.
- The firewall is opened with Windows' own rule for it, and only for private networks. A public one becomes private only if the user says that it is theirs.

## Fast Notepad

| File | What it does |
| --- | --- |
| `text.rs` | A text of any size, as a list of pieces |
| `doc.rs` | A document: its carets, changing it, undoing that |
| `cells.rs`, `layout.rs` | Lines broken into rows, and where each letter stands |
| `lang.rs` | Colours for 25 languages |
| `find.rs`, `lines.rs` | Finding and replacing; sorting, joining and tidying lines |
| `file.rs` | Reading and writing, with encodings and line ends |
| `session.rs` | Keeps what isn't saved |
| `editor.rs`, `main.rs`, `view.rs` | What keyboard and mouse do in the text; the window |

- **The text is a list of pieces that never change.** A file is read once and shared. A letter copies one piece of 64 KB at most, undoing copies nothing, and another thread can search, save or write down the text of that moment while one goes on typing.
- **Letters stand in a grid of cells**, so where one is needs no drawing. Only the lines that are seen are broken into rows and coloured. In a file of 300 MB the line number comes from the pieces, which know how many lines end in them.
- **Every search is a regular expression** in the end: the library looks for plain words with the processor's widest registers.
- **What a thread does quickly is waited for**, 40 ms at most. Without that, a small file would flicker as an empty window first; without the limit, a large one would hold up the window.
- **Saving writes a new file** next to the old one, which takes its place when it is complete. If another program changed the file since it was read, one is asked. Letters that the file's encoding doesn't have are never turned into question marks: one is asked too.
- **One window for all files.** A second start hands its files over (`window::hand_over`) and ends. So only one program writes into the folder of what isn't saved; it holds a lock there.
- **In Notepad's place** (`notepad.rs`) is a few keys of the user, where Windows looks for what opens a file and for the word `notepad`. Windows also has a way to redirect a program for everybody (Image File Execution Options). It would catch a program that starts `notepad.exe` by its path as well, but it needs an administrator, security software takes it for an attack, and programs with an administrator's rights would start ours from a folder that anybody can write to.

## Fast Documents

| File | What it does |
| --- | --- |
| `read/` | Gets the text out of each kind of file |
| `words.rs` | Cuts text into words; é is e |
| `segment.rs`, `index.rs` | What was read, on the disk: which word is in which document and where, and the text |
| `work.rs` | Reads what is new, in a process of its own |
| `search.rs` | Finds, orders, and picks the sentences to show |
| `main.rs`, `view.rs` | The window |

- **Why an index is faster than reading again.** A PDF must be unpacked and its letters put together before there is a word to compare: 2,000 documents take a second on 24 threads, for every search. The index has the answer ready: for each word the list of its places.
- **It is mapped, not loaded.** Windows brings in the parts that are looked at and drops them when memory is needed. In memory are only the list of documents and every so many words.
- **New parts are added, nothing is rewritten.** What is new becomes another part; more than six are merged. A part is written as a new file first, so a power cut leaves the old state.
- **Reading happens in another process** (`--index`). Documents from anywhere crash and hang programs. If it ends or gets stuck, it is started again without the file it was at. Its memory is gone with it.
- Everything read from the index is checked. A damaged one is made again.

## Fast Disk Space

| File | What it does |
| --- | --- |
| `main.rs` | The window, the map, the list |
| `tree.rs` | What is in a folder: from the service, or walking it on all cores |
| `map.rs` | The layout: a squarified treemap |

- With the service the 20 000 largest files and folders arrive at once; going into a folder asks again for its details.
- Without it, small files on a whole drive are counted but not kept, so that a drive with millions of files stays light.
- Four colours only: any two boxes can touch, and these can be told apart by colour-blind people too. The names in the boxes and the list say the same without colour.

## Fast File Recovery

| File | What it does |
| --- | --- |
| `main.rs` | The window: what the user does, and what the engine says |
| `view.rs` | Drawing |
| `work.rs` | Running the engine on its threads, asking for an administrator, earlier searches |
| `results.rs` | The list: filtering, sorting, what is ticked |
| `preview.rs` | A look at a file, decoded in Rust |

- **The disk that is searched is never written to.** The engine opens it for reading only, and its handle has no way to write. Where files go is checked right before writing: another disk, always. Even notes about the search are only kept if they are on another disk.
- The app starts without an administrator. For a real disk it starts itself again as one (`--disk … --start`), after Windows asked. As an administrator it opens web pages and folders through Explorer, so that they don't inherit its rights.
- **Why files can come back at all:** deleting only marks a file's place as free. Until something else is written there, its contents are still on the disk; what is gone sooner is the list that says where they are. That is why there are two ways to search, and why nothing may be written to that disk.
- **Quick** reads the file system's own lists (`fs/`). **Thorough** then reads the whole disk in 16 MB pieces and looks for the first bytes of some 50 kinds of files on all cores (`signatures/`), and `carve/` works out where each ends.
- Reading and looking go on at the same time, with a fixed number of buffers handed round between them: the disk never waits for the processor, and the memory stays the same however large the disk is.
- A place that can't be read is tried again in smaller and smaller pieces, then filled with zeros. A file with such a gap is called "partial" instead of being left out: most of a photo is better than none.
- Names on a disk can be anything, also what Windows doesn't allow. They are made harmless before a file is written (`clean_name`): a file called `NUL` would otherwise be written into nothing, and be reported as saved.
- What the engine finds goes into a session that the window only reads. The list is made on another thread, in pieces, so that neither waits.
- Once a minute a search writes down how far it is, and always when it pauses or ends. The notes are written as a whole and grow with what is found, so large ones are written less often: never more than some 5 GB in a day. The last five are kept.
- Try it without a disk: `cargo run -p fast-recovery --example disk -- D:\test.img`, and open that image.
- How fast a search is: `cargo run --release -p fast-recovery --example scan -- D:\test.img deep`.
- `tests/hostile.rs` damages files and disks in thousands of ways: nothing may crash, hang or fill the memory.

## Fast Disk Eraser

| File | What it does |
| --- | --- |
| `main.rs` | The window: the list, the drives, holding the button |
| `view.rs` | Drawing |
| `work.rs` | Running the work beside the window, and saying how it went |
| `erase.rs` | Files and folders: finding them, what must stay, overwriting and deleting |
| `space.rs` | Free space: filling it, and cleaning up |
| `write.rs`, `disk.rs` | The data that is written, and how; what kind of drive it is |

- **Nothing is erased before it is confirmed in the window.** Files given to the program only go on its list. No command line switch erases anything.
- **What must stay is refused in one place** (`Guard`), with where a path really leads: whole drives, networks, everything in Windows' folder, the folders of programs and accounts and all above them, Fast Apps' own, and what Windows marks as its own at the top of a drive.
- **Why overwriting once is enough:** what is overwritten can't be read back from any disk of today. More rounds are offered for those who have to follow a rule. On an SSD the drive itself decides where data goes, so an old copy may be left in a place that no program can reach; the app says so.
- A link is deleted, what it points to is not touched. A file with a second name elsewhere is refused, because both names are the same data. So is one that is only in the cloud.
- A file is opened so that nobody else can have it open, and overwritten to the end of its last block, past Windows' memory from 64 KB on. Data hidden next to it (streams) goes too. Then it is made empty, renamed and deleted. If anything fails, it is listed and never counted as erased.
- Free space is filled with files in a hidden folder. On NTFS some 100,000 tiny ones then take the places of small deleted files in the drive's own list. The folder is deleted however it ends. While it is there, its name is in the registry (`Filling`), so that after a power cut the next start deletes it; `--clean` does only that, for the uninstaller.
- A window that is closed stops the work. The program ends once the free space is given back.
- Its tests erase only in folders they made in `%TEMP%`. Never try it with anything else than files made for it.

## Fast Task Manager

| File | What it does |
| --- | --- |
| `main.rs`, `view.rs`, `table.rs` | The window, its pages, the list of processes |
| `sampler.rs` | Measures once a second (or as chosen) on a thread of its own |
| `processes.rs`, `nt.rs` | All processes with one call to Windows |
| `system.rs`, `disk.rs` | Processor, memory, network; disks and their health |
| `sensors.rs` | Temperatures that HWiNFO, MSI Afterburner and Core Temp share |
| `actions.rs` | Ending and pausing |

- Everything comes from the kernel's own counters: processor time is the difference between two counts, not a guess, and one call brings all processes together.
- What is slow to find out, such as the name a program gives itself, is asked once for each program and in small steps, so the numbers never wait for names.
- Graphics cards are asked through Windows, not through their maker's library, so it is the same for every card. If a card stops answering, as after a driver update, the cards are listed again.
- A disk is asked for its health with a handle that can neither read nor write its contents. Windows gives some values only to administrators.
- The list sorts itself while the mouse rests on it, so a row is lit by where the mouse is, not by which process it was on.
- There is no driver. Windows gives nobody the processor's temperature without one, and such drivers have been a way in for malware; so that number is read from programs that already have one.

## Fast Settings

| File | What it does |
| --- | --- |
| `own.rs` | Settings that are the same on every PC: a list, and how Windows is asked and told |
| `live/` | Settings that depend on what this PC has: screens, sound, network, time, apps, the PC itself |
| `instead.rs` | Taking the place of Windows' settings app, and giving it back |
| `catalog.rs` | Where all the others are, and opening them |
| `find.rs` | The search in all of it |
| `smbios.rs` | The table in which the firmware describes the PC. No `unsafe` |
| `devices.rs`, `gather.rs` | Every device and its driver; everything else Windows knows about the PC |
| `facts.rs` | The lines about the PC |
| `look.rs` | The icon and the topic of each page |
| `main.rs`, `view.rs` | The window |

- **Windows' own lists say what there is**, so nothing has to be kept up to date here: the one its settings app is searched with (`ImmersiveControlPanel\Settings\AllSystemSettings_*.xml`, with other words people use for each), the folder with all tasks of the Control Panel, and the Control Panel itself. Only the tools are a list of ours, and those that aren't on the PC are left out.
- **The names are kept in a file.** Windows opens a file for each of 3,000 names, which takes seconds. They are looked up once after each update of Windows, or with another language. What is read back is checked: only plain names of pages are handed to Windows.
- **A setting is opened where it is** (`page=…&target=…`), the way Windows' own search does it. That is not documented: if it fails, the window says so.
- **What is changed here is never guessed.** The list reads from Windows whenever it is drawn, and after a change it is read again: if it is not as wanted, the window says so. Only documented functions and values that Windows' own settings write. What is for the whole PC goes through a second process (`--set`) that takes only names and values from the list.
- **The live ones** (`live/mod.rs`) are made anew when the window comes to the front, each part on a thread of its own; all of them take about half a second. `set` finds the setting in a fresh list, takes only what that allows, changes it and looks again. For the whole PC a second process (`--live`) does the same with an administrator's rights. `set` also says what takes it back.
- **One change after the other.** What is clicked waits in a queue (`System::changes`), and until Windows has it the line shows what is on its way. `live::holds` waits until the value is there *and* stays, because Windows sometimes takes one back a moment later. Answers to older questions are thrown away (`asked`).
- **Screens go through one plan** (`Plan` in `screens.rs`, `SetDisplayConfig`): all of them at once, checked by Windows first and then kept in its own database. The older way, one screen after the other, could say that it worked and leave the main screen where it was.
- **In Windows' place** (`instead.rs`, off at first): a small part that stays (`--keys`) hears `Win+I` like Fast Start hears the Windows key, and two commands of the desktop's menu are overridden for this user. Addresses such as `ms-settings:display` are translated to the pages here, and one that has nothing here goes on to Windows. The address itself (`HKCU\Software\Classes\ms-settings`) is never taken: programs that want an administrator's rights without asking do that, and security software is right to stop it.
- **A picture that can't be seen** can't be changed back: size, speed and orientation are only tried (nothing is written down) until **Keep it** is pressed. 15 seconds, closing the window or a restart bring the old one back.
- Three things in there are not documented, but what Windows' own windows use for years: the scale of a screen (`DisplayConfig` types -3 and -4), choosing what plays sound (`IPolicyConfig`), and the list of what apps may do (`ConsentStore`).
- Services that protect the PC, or without which it doesn't start, are left out (`LEFT_ALONE` in `pc.rs`).
- **About the PC, not through WMI**, which other tools ask: it starts services and takes seconds. The firmware's table, the registry and a few functions of Windows have the same in 70 ms.
- **People ask in their own words.** Each line also has the other words for it ("motherboard", "gpu", "nic"), and words like "what's my" are left out. One wrong letter, or a word that is nowhere, counts only if nothing else is found.
- What says which PC this is, is marked (`private`), so that a copy for others can leave it out.

## Fast Start

| File | What it does |
| --- | --- |
| `main.rs` | The settings window |
| `hooks.rs` | Hears the Windows key and clicks on the Start button |
| `menu.rs`, `power.rs` | The menu, shutting down |
| `old.rs` | Ending Windows' own menu and search window while ours stands in for them |
| `programs.rs`, `find.rs` | The apps, how often each is used, and which one is meant |

- `fast-start.exe --menu` stays in the background with its window ready but hidden, which is why it opens so quickly. Hidden, it draws nothing and gives its graphics memory back. The processor draws it (`canvas::device`), which saves the 30 MB of a graphics driver at the cost of some processor time while the mouse moves in it.
- The keyboard is heard on a thread that does nothing else, and only the Windows key matters: no key is kept, written down or sent anywhere. The mouse is only heard while nothing fills the screen.
- Why that thread does nothing else: every key and every movement of the mouse waits for it, in all programs. One that is too slow is thrown out by Windows without a word.
- Windows keeps its own Start menu and search window in memory even if nobody opens them. Explorer starts each again when it is ended, but lets it be after about six times, though it can come back hours later. So they are ended until they stay away, and looked for again when another window comes to the front, once a minute at most: a clock would cost something while nobody uses the PC. One that is in front is in use and left alone.
- Nothing of Windows is replaced or changed, so ending the program is all it takes to have the old menu back.
- With several screens the key opens it where the mouse is: which screen somebody looks at can't be known, and this is the best guess.

## Fast Taskbar

| File | What it does |
| --- | --- |
| `main.rs` | The settings window, `--bar`, `--guard`, `--follow`, `--quit` |
| `watch.rs` | A thread that knows the windows, and where Windows' own taskbars are |
| `bar.rs` | The bar, one for each screen |
| `own.rs` | Hiding Windows' own taskbars and showing them again |
| `tray.rs`, `flyout.rs` | The icons of other programs next to the clock; the small window that shows them |
| `panels.rs` | Brings Windows' own panels to the screen whose bar was clicked |
| `usage.rs` | How busy the PC is, for the rings, bars or graphs, every two seconds while that is shown, and never otherwise |
| `kept.rs`, `drag.rs` | Icons the user dragged onto the bar; what hangs on the mouse meanwhile |
| `end.rs` | Ending a program that hangs |
| `pins.rs`, `status.rs`, `tip.rs` | Pinned apps; volume, network, battery, language; the names above the icons |

- **Windows' own are hidden, not removed.** Explorer keeps the room for them, so other windows end where they did, and the icons next to the clock go on working.
- **Those icons** belong to Windows' taskbar, and nothing else can have them. For the arrow, Windows' taskbar is made see-through to the last (`own::veil`) and shown *behind* ours, its buttons are read as a screen reader does it (UI Automation), and the chosen one is pressed there. If none can be read, Windows' own taskbar is shown for a moment instead. The veil is lifted once it is hidden again, and by everything that shows it, the guard included. Their pictures are those Windows keeps in the registry (`NotifyIconSettings`), found by the name or the program.
- **Icons that stay** are kept as Windows' number for them, nothing else. A click finds the icon in Windows' taskbar again and presses it there, so the program notices no difference.
- **No arrow without icons.** Every five seconds `kept.rs` asks Windows where the icons of running programs are (`Shell_NotifyIconGetRect`), which works while its own taskbar is hidden. Not every icon is written down, so a place in Windows' row (`TrayNotifyWnd`) that none of ours fills counts too. When in doubt, the arrow is there.
- **End task** never ends Explorer or what Windows can't run without, and looks again that the process is still the same program.
- **They must come back whatever happens.** A second process (`--guard`) sleeps until the first ends, and shows them. That works even when the first is killed.
- It lies exactly on Windows' own, so it needs no agreement with Windows about the edge of the screen, which would be left over after a crash.
- **The processor draws it.** A graphics driver takes about 30 MB for each bar and a tenth of a second at the start; for so small a picture it is not worth it. Measured for the large windows too: there, scrolling takes 40 to 150 times the processor time, so they stay on the graphics card.
- **The network** is looked at when Windows says that it changed, and every half a minute, not every two seconds.
- To look at a bar without replacing the one in use, set `FAST_APPS_ASIDE` to a place such as `100,200` and start `fast-taskbar.exe --bar`: it stays there and hides nothing.
- It saves no memory: Explorer's taskbar stays loaded. It is there for looks and calm.
- It tells Fast Start where its button is with a property on its window (`FastStartButton`).

## Fast Debloat

| File | What it does |
| --- | --- |
| `tweaks.rs` | What can be turned off in Windows, and what that costs: a list |
| `engine.rs` | Turns these off, and puts them back |
| `store.rs` | The apps from the store |
| `facts.rs` | What this PC has and uses, and what that makes of each point in the list |
| `programs.rs` | Programs with an uninstaller of their own, and what they may leave |
| `whole.rs` | Microsoft Edge and OneDrive, removed with everything they leave |
| `scan.rs` | Finds what uninstalled apps left. It only looks |
| `clean.rs` | Takes away what was ticked there, and puts it back |
| `wizard.rs` | The questions, step by step, and what follows from the answers |
| `classic.rs` | The classic Notepad and Media Player: parts of Windows that can be removed and come back |
| `winget.rs` | Getting winget and updating programs with it |
| `main.rs` | The window |

- **The wizard has no switches of its own.** Each question names some of `tweaks.rs`, and its answers go the same way as ticks in the list. It asks only about what the list says is there, still on and not in use. An open question changes nothing, and a test looks that every device is asked about.
- **Defaults** (`crates/common/src/defaults.rs`): `UserChoice` is signed by Windows and never written. Only types that nothing opens are taken, which is the case once Windows' own app is gone; for the others its page opens. What was there is kept in `Before` in the app's key and comes back when the app is removed.
- **The classic ones** go with Windows' own `Dism.exe`, in a process with an administrator's rights (`--classic`) that knows two names and nothing else. If it worked is read from the disk, not from what the tool says.
- **winget has no network code here.** It runs in a console of its own, where the user answers what it asks. Where it is missing, App Installer is registered if it is on the PC, and otherwise fetched the way Microsoft describes.
- **Written down first.** What was there before is saved (`Before` in the app's key) and read again before anything changes; if that fails, nothing changes. Turning something off twice keeps the first state.
- **Putting back looks first.** What something else has changed meanwhile is not ours any more and stays.
- **An administrator's process does only what the list has** (`--change`): names from `tweaks.rs`, numbers, and "was not there". A whole run asks for permission once. Everything for this user stays in the process without those rights, as an administrator's may belong to somebody else.
- **The result is read, not assumed.** What didn't change is named.
- **Nothing that protects the PC is in the list**, and a test looks for that. Nor are tricks that only promise speed.
- Apps are removed for this user only. Parts that others need (`NEEDED`), frameworks and what belongs to Windows are not shown. When an app last wrote something down tells if it is used.

Edge and OneDrive (`whole.rs`):

- **Their own uninstallers first.** Edge's asks the registry if it may go (`EdgeUpdateDev\AllowUninstall`); the value is there only while it runs. If it refuses all the same, the folder goes to the recycle bin.
- **Fixed lists** of folders and keys, each with their name in it; a test checks that. The process with an administrator's rights (`--remove`) is told nothing but `edge` or `onedrive`, asks Windows itself where the folders are, and never runs a program from a folder users can write to.
- **The registry is written down before anything starts**, and nothing happens if that fails.
- **The user's files in OneDrive are no part of it.** Those that are only online could never be fetched again, so it refuses while there are any.
- **WebView2, the updater and `EdgeCore` belong together** and stay as long as WebView2 is there.

Leftovers:

- **No list of known apps.** It would be old the day it is made. What is found either names a program that isn't there (*sure*), or belongs to no installed app and hasn't been touched for 90 days (*maybe*).
- **Nothing is ticked**, and there is no "clean everything": a cleaner that is wrong once has cost more than it ever saved.
- `clean.rs` only takes what lies directly in the places that `scan.rs` looks at, whatever it is told. Files go to the recycle bin. Keys are written into a file first, and if that fails, nothing is deleted.
- Names of Windows, of drivers and of parts that apps share are never suggested (`NEVER`).

## Fast Registry

| File | What it does |
| --- | --- |
| `change.rs` | Every change, and the opposite of it |
| `data.rs` | Values as people read them, as they are edited, and back |
| `find.rs` | The search |
| `main.rs`, `view.rs` | The window |

- **Undoing is a change like any other**, only the opposite. Each looks first if things are still as they were left, so undoing never writes over what another program did meanwhile.
- **Editing loses nothing.** A text without its zero at the end, or a list with an empty line in it, can't be shown as a text and saved the same; such values are edited as bytes.
- A key is read whole before it is deleted, and saved as a file. If a part of it can't be read, it isn't deleted.
- Links are not followed when searching or deleting: `HKEY_CLASSES_ROOT` and the like would show everything twice, and deleting through one would hit something else.

## Fast Video Viewer

| File | What it does |
| --- | --- |
| `main.rs` | The window, the controls, keys |
| `player.rs` | Windows' media engine, drawing into our window |
| `decoders.rs` | HEVC pictures and AC-3 sound, decoded in Rust |
| `subtitles.rs` | SRT and VTT files next to the video |

- Windows' media engine reads the file, decodes on the graphics card and keeps sound and picture together. Each picture goes straight to the window's texture, never through main memory.
- Windows sells its HEVC decoder and newer versions leave out Dolby Digital. Two decoders in Rust take their place, inside this program only: nothing is registered in Windows.
- Subtitles are found by the name of the video and read row by row, as many files don't keep to the rules: missing numbers, and empty lines that are missing or have spaces in them, are common.
- Whatever else Windows has a decoder for plays too, those from the Microsoft Store included. If one is missing, the window says which.

## Fast Photo Viewer

| File | What it does |
| --- | --- |
| `main.rs` | The window: keys, mouse, menu, zoom and position, which file is shown |
| `loader.rs` | Background threads: decoding ahead, listing the folder, playing animations |
| `decode.rs` | File → sRGB pixels, one function per family of formats |
| `hdr.rs` | HDR: light curves, phone gain maps, fitting highlights to the screen |
| `settings.rs` | The settings page |
| `gpu.rs` | Pictures as Direct3D 11 textures |
| `edit.rs` | Saving turned and cropped copies |
| `shell.rs` | Clipboard, dialogs, default app, settings |

### From a double click to a picture

1. `start()` hands the file to a decoding thread at once. The graphics device and the window are made at the same time.
2. The decoding thread reads the file, picks the decoder from the file's first bytes (not its name) and uploads the pixels to the graphics card itself, so the window never waits for a copy.
3. The window opens once the picture is ready, or after 200 ms, whichever is first.
4. The folder is listed on another thread, in Explorer's name order. The first picture doesn't need it, and a folder with thousands of photos on a slow drive would hold it up.

Decoding comes first because it takes longest and needs neither the window nor the folder. The type is taken from the contents because names lie: many a "jpg" from the web is a WebP.

### Browsing

- The current picture gets the whole processor. Once it is there, the next, previous and two more neighbours are decoded.
- Pixels live only in graphics memory. The neighbours are dropped as you move on, and fewer are kept when they pass 256 MB. What was decoded for a picture nobody is near any more never gets there.
- **As large as a screen needs it** (`Pixels::shrunk`): a photo has many times the pixels of a screen, and the graphics driver keeps what it was sent in main memory as well. So whole squares of pixels become one, as long as the picture still fills the largest screen. Whoever zooms in further gets every pixel (`App::sharpen`): the file is read again, and until then, mostly less than a tenth of a second, it is a little soft. Saving and copying read the file themselves.
- Direct3D lets go of a texture only when something is drawn. A minimized window draws nothing, so `Device::flush` says it each time pictures are dropped.
- Three files are decoded at once. A fourth is no faster with an arrow key held down, and each takes the memory of a whole picture.
- Until the new picture is ready the old one stays: no flicker, no empty window.
- Coming back to the window lists the folder again, so new, changed and deleted files show up.
- Animations are decoded a few frames ahead while they play, so a long one takes no more memory than a short one.

### Drawing

- The window is drawn only when something changes. Idle, the app uses no processor time.
- Smaller than 100%: high-quality cubic scaling. 100%: exactly the picture's pixels. From 400%: sharp squares.
- Pictures wider or taller than 16384 pixels become several textures.
- Without a usable graphics driver Windows' software renderer (WARP) takes over.

### Turning and cropping

- Both write a new file (`create_new`, so an existing one is never replaced). The original is only read.
- A turned JPEG keeps its compressed pixels: only the orientation in its EXIF block changes, or a small block is added.
- Everything else is decoded again, cut and encoded: JPEG at quality 95, PNG and WebP without loss.
- EXIF is copied for JPEG, PNG and WebP. Its thumbnail and the maker's private block are blanked, because they can show what was cut away.

### Colours

Embedded profiles (Display P3, Adobe RGB, …) are converted to sRGB. The monitor's own profile is not applied.

### HDR

- The screen is asked only when an HDR picture turns up (`IDXGIOutput6`, and Windows' brightness for normal content), so other pictures don't pay for it.
- On an HDR screen the picture becomes half floats of light (scRGB) and the window's buffers switch to the same format while it is shown. White sits where Windows puts the white of other apps; what is brighter goes up to what the screen can do.
- Highlights beyond the screen's limit are bent into the top of its range, not cut off. On a normal screen that limit is white.
- A phone's gain map is applied as far as the screen reaches. On a normal screen the normal picture is shown as it is.
- Moving to another screen or switching HDR in Windows makes the HDR pictures again.

### Windows codecs

What the Rust decoders can't read is offered to the codecs installed in Windows. That is how camera RAW (needs *Raw Image Extension* from the Microsoft Store) and JPEG XR open.

### Default app

Windows signs each choice (`UserChoice`) and ignores or undoes any made elsewhere. Only browsers get a button for everything at once. The "open with" question an app can show offers just "Just once". So the app opens its own page in Windows' settings and shows what is still missing.

### Measuring

```powershell
fast-photo-viewer.exe --time photo.jpg | Out-String
```

prints how long after launch the picture was on screen, and closes. `--browse` goes through the whole folder and prints how long each picture took. `scripts\benchmark.ps1 <folder> [-Compare <other exe>]` does both many times.

What the start is made of: the graphics driver takes about half. The window's thread turns off text input (`ImmDisableIME`), which saved 14 of 92 ms; the Open dialog runs on its own thread, where text input still works.

The others have `--time` too: `fast-files.exe --time C:\Windows\System32` (until the folder is on screen), `fast-disk-space.exe --time D:\` (until everything is counted), `fast-task-manager.exe --time` (until the list is there), `fast-start.exe --time` (from the key to the menu).

## Checking a change

| What | How |
| --- | --- |
| Tests and lints | `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all` |
| A whole recovery, on a disk made up for it | `cargo test -p fast-recovery --release -- --ignored` |
| Speed | `--time`, `scripts\benchmark.ps1`, `fast-search bench <words>`: always against the version before, taking turns, as a PC is never equally busy |
| Looks | Both themes, without changing your own: set `FAST_APPS_THEME` to `dark` or `light` before starting an app |

What is easy to get wrong:

- Waiting for a disk on the window's thread. It is quick on your PC, and hangs on somebody's network drive.
- Opening a menu or a dialog outside of `cx.later(…)`: Windows calls back into the window while the app's state is in use.
- Trusting a size, an offset or a name from a file. Check it first; `tests/hostile.rs` shows how.
- Leaving something behind: what a new feature writes down has to be deleted by `remove.rs` and by the uninstaller.
