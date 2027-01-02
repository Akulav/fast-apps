# Changelog

All notable changes to Fast Apps are documented here. Up to 1.2.0 it was Fast Photo Viewer alone. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [2.14.1] - 2027-01-02

### Changed

- **Fast Photo Viewer takes far less memory:** about 70 MB instead of 200 MB or more with a photo open, and about a third of the graphics memory. Photos are kept as large as your screen needs them, and with every pixel as soon as you zoom in. Opening and browsing are as fast as before.

### Fixed

- Fast Photo Viewer: going through pictures while the window was minimized could take gigabytes of memory, which stayed taken.

## [2.14.0] - 2027-01-02

### Added

- **Fast Settings in place of Windows' settings**, if you like: one switch, and `Win+I`, the two entries of the desktop's right-click menu and Fast Start open it. Pages that only Windows has still open there. Turn it off and everything is as before.
- **Fast Debloat asks step by step:** do you print, do you use Wi-Fi, Bluetooth, a VPN, Xbox, Copilot? It asks only about what is there and still on. What you don't use is turned off, after a page that says all of what will happen, and all of it can be put back.
- **It asks about the Fast Apps too:** Fast Notepad, Fast Photo Viewer and Fast Video Viewer become the default, and Windows' own ones are removed if you want that, the classic Notepad and Media Player included. Where Windows lets only you choose, its page opens.
- **Installing winget** where it is missing, and **updating all programs** with it, in a window where you see what happens.
- Fast Settings: about 75 more settings, where a second screen stands, the brightness of screens, and the volume of each program.
- Fast Taskbar: how busy the PC is, as **rings, bars or graphs**, in the colours of Fast Task Manager.

### Changed

- **Fast Settings is tidier:** everything has its place on one of 13 pages and an icon of its own, the Control Panel and Windows' tools too. It opens one window, not several.
- Fast Taskbar: no more "Move left" and "Move right" in the menu of an app. Drag it where you want it.

### Fixed

- **Fast Settings: the main screen could not be switched back.** It said that it was done while Windows kept the other one. Screens are changed in another way now, and for every setting it waits until Windows really has it, tries once more, and otherwise says that it didn't work. If Windows takes something back soon afterwards, it says that too.
- Fast Settings notices when something is changed elsewhere, and shows it at once.

## [2.13.0] - 2027-01-01

### Added

- **Fast Settings changes most of it right here now**, old Control Panel included: screens (resolution, refresh rate, scale, orientation, HDR, the main one), what plays sound and how loud, DNS, private or public networks, wireless, a proxy, time zone and formats, programs that start with Windows, notifications, what each app may see and hear, larger text, colour filters, printers, power plans, the PC's name, environment variables, and when services start. A new picture on a screen goes back by itself unless you say that you can see it. `Ctrl+Z` works for these too.
- **Fast Debloat is far more detailed:** about 90 things in nine groups, from printing and Wi-Fi to games and companies' extras. It looks at this PC first and says what nobody needs here, and what is in use. And it uninstalls programs, then looks for what they leave behind.
- **Fast Taskbar on several screens:** each bar opens its own windows on its own screen, the icons next to the clock are on all of them, and you choose which bar shows which apps.
- Fast Taskbar: **how busy the PC is**, as three small numbers for the processor, graphics card and memory. Off at first; a right click on the bar turns it on.
- The launcher chooses what is behind the windows: calm colours, or your wallpaper.

### Changed

- **New colours** in all apps: warm charcoal in the dark, soft light in the light.
- **The search updates itself** after an update of the apps. Windows asks for permission once, and only if the search really changed.
- Files are chosen inside the window: in Fast Photo Viewer, Fast Video Viewer, Fast Notepad, Fast Registry, Fast Disk Eraser and Fast File Recovery.
- Fast Notepad: closing the last tab closes the app.
- Menus no longer repeat the name of the app at the top.

### Fixed

- **Fast Files: archives could not be deleted** if they were not a ZIP, and deleting, copying, moving or renaming several treated an archive as if it was something inside of one. They are files like any other now, also when one is picked in an Open window.
- Fast Taskbar: icons dragged onto the bar stayed there, pale, after their app was closed. They go with the app and come back with it.

## [2.12.1] - 2027-01-01

### Changed

- Fast Taskbar: the arrow is only there while something is behind it.

## [2.12.0] - 2027-01-01

### Added

- **Fast Debloat removes Microsoft Edge and OneDrive completely**, with what they leave behind: their own uninstallers run first, then the folders go to the recycle bin and the keys are saved and deleted. What is left of an Edge that is gone already is found too. Your files in OneDrive are never touched, and if some of them are only online, it asks you to download them first. WebView2 stays, because other apps need it.
- **Fast Taskbar: icons that stay.** Drag one from behind the arrow onto the bar and it stays there; drag it off and it is gone again. Apps can be dragged into another order.
- Fast Taskbar: **Windows of the same app** can have a button each, in its settings.
- Fast Taskbar: the right-click menu shows the icon of the app.
- Fast Task Manager: point at a graph to see what it was then, and every page about the processor, memory or graphics says who uses the most.
- Fast Files: **Move into a new folder** and **Edit in Fast Notepad** in the right-click menu.
- Fast Settings: `Ctrl+Z` takes back what was changed there.
- The launcher shows which apps run and how much memory they take, and finds one when you type its name.

### Changed

- **Graphs in Fast Task Manager are easy to read:** a calm, even background, and a colour of its own for the processor, memory, graphics, disks and the network. They differ for people who see colours differently, too.
- **Smoother:** every list rolls instead of jumping from row to row, and motion keeps in step with the screen.
- **Finer glass:** softer, with more colour, a little grain so that no stripes show, and light on the edges.

### Fixed

- Fast Taskbar: an icon that could not be loaded once stayed missing.

## [2.11.0] - 2027-01-01

### Added

- **Fast Notepad**: a text editor with tabs that opens a 300 MB log in an eighth of a second and never forgets a text you didn't save. Colours for 25 languages, several carets, selecting columns, find and replace with regular expressions in all tabs, and tools for lines. One switch, off at first, puts it in the place of Windows' Notepad.
- **Frosted glass** behind every window, the taskbar, the Start menu, menus and panels: the soft colours of your wallpaper shine through. It works with Windows' own transparency turned off too, and costs nothing while nothing moves.
- **Softer motion:** pages come up gently, scrolling glides, switches and highlights move more calmly, icons in the taskbar answer to the mouse, and the Start menu rises from the taskbar. All of it is off if animations are off in Windows.

### Changed

- **Fast Settings looks new:** every list has an icon in a colour of its own, each group is on a card, and the search is at the top of the side bar. What is changed right there is in the side bar, and the many pages of Windows' settings are sorted by topic.
- **Fast Taskbar goes from side to side again.** The two islands of 2.10.0 and the setting for them are gone.
- Fast Taskbar: behind the arrow there are only the icons. The name appears under the mouse.
- On Windows 11, all symbols are its newer, rounder ones.

### Fixed

- Fast Taskbar: Windows' own taskbar could be seen for a moment after a click on the arrow.

## [2.10.0] - 2027-01-01

### Changed

- **A new look for all apps**, inspired by [Smooth](https://github.com/fursonek/smooth): soft cards on a background with a little light in it, rounder corners, calm violet instead of blue, in dark and in light.
- **Every window is built the same way**: the name and the way back at the top left, the settings next to the window's buttons or at the end of the side bar, the same search fields, side bars and panels everywhere. Fast Photo Viewer has a button for its settings on its first page too.
- Right-click menus have the same colours as the windows.
- Fast Taskbar: two islands that float over the wallpaper. **Look** in its settings makes it one strip from side to side again.
- **Less memory and processor time in the background**: Fast Taskbar takes about 16 MB instead of 90, and less than half the processor time. Fast Start takes about 24 MB instead of 57. The processor draws both now: a graphics driver alone takes 30 MB in every program.

### Fixed

- Fast Taskbar: the arrow's menu shows the programs' icons, not only their names, and no name twice.
- Buttons with nothing to do, such as Back in a new window, could hardly be seen in the light theme.

## [2.9.0] - 2027-01-01

### Added

- **Fast Settings**: every setting of Windows in one window, found as you type: those of Windows' settings app, of the old Control Panel, and of tools that neither of them mentions. About sixty are changed right there, the others open exactly where they are. Fast System Info is a part of it now, with everything it could do.
- **Fast Debloat**: turns off ads, suggestions, tracking, AI and what runs in the background for nobody, and removes unwanted apps from the store. It says what you lose, recommends only what nobody misses, and puts everything back as it was. Fast Leftovers is a part of it now, with everything it could do.
- Fast Taskbar: **End task** in the right-click menu of an app.

### Changed

- The launcher shows the apps as a grid of icons, like a phone.
- Fast Taskbar: the arrow opens a list of other programs' icons next to the clock, instead of showing Windows' own taskbar for a moment. A click and a right click on them work as they do there.
- Fast System Info and Fast Leftovers are no longer apps of their own. An update puts the new ones in their place and takes over their settings.

## [2.8.2] - 2026-12-31

### Changed

- **Every page is left the same way**: with the arrow at the top left, the mouse's back button or `Esc`. In the steps for connecting and sharing, "Back" is on the left too.
- Settings that don't fit into a small window can be scrolled, with the wheel, `Page Up` and `Page Down`, in every app. Before, the last ones were out of reach. In a very narrow window the tabs become symbols.
- Fast Documents keeps the list and the chosen document in their place while it still reads others.
- Choosing a folder: a name that isn't there can be made with `Enter`.
- Fast Files: the folders of a NAS can be gone through with the wheel and `↑` `↓`.

### Fixed

- Fast Registry: with the mouse's back button the open key could be changed behind a panel, and what the panel did would then have happened to another key. Nothing moves behind a panel now, and `F2` during a search no longer renames a key that isn't shown.
- Fast Registry: a change made while another was still being done was dropped without a word. It says so now.
- Fast Task Manager: `Ctrl+C` copies the chosen service, and text that is selected in the search.
- Fast Leftovers: "Never show this again" and the rest of the menu always mean the line that was clicked, even if the list changed meanwhile.
- Fast Documents: "Copy this text" copied nothing. A document that another program holds open is read later, not given up.
- Fast System Info: `Ctrl+C` copies text that is selected in the search.
- Connecting to a PC that lets no guests in leads to the sign-in, not to an error. A folder can't be shared twice with the same user by accident: ending one would have locked out the other.
- Fast Files, Fast Disk Space, Fast Video Viewer and Fast Photo Viewer: the mouse's back button did something behind the settings.
- A long folder name on a card no longer runs into the line below it.
- The launcher doesn't look for updates while it downloads or installs one.

## [2.8.1] - 2026-12-30

### Added

- The launcher's settings have a tab for each app: no more going back and forth. `←` and `→` change them too.
- "Open and Save in other programs" is in the launcher's settings as well.

### Changed

- **Folders are chosen inside the window** that asks for them, in every app: type to find one, paste a path, or click through. Where it makes sense, a new folder can be made right there.
- Fast Documents starts with that choice, and folders from before are one click away.
- Connecting to a PC and sharing a folder are pages in the window of Fast Files, no window of their own. Sharing begins with choosing the folder.

### Fixed

- When another program asked for a file or a folder, Fast Files could open behind that program, which was locked meanwhile: nothing could be clicked. It always stays in front now.

## [2.8.0] - 2026-12-30

### Added

- **Fast Documents** finds words in all the PDFs, Word files and other documents of a folder while you type, and shows the page and the sentence. Each document is read once and remembered; later only new and changed ones are.
- **Fast System Info**: everything about the PC, with a search. Type *bios version* or *network controller model*, press `Enter`, and it is copied.
- Fast Files connects to folders of a NAS or another PC, step by step, as a drive with a letter.
- Fast Files shares a folder in your network, with a user name and password only for that, and shows how to connect from iPhone, Mac, Windows, Android and Linux, with addresses to copy.
- Fast Files: "Search in its documents" for folders.

### Fixed

- Fast Files waited with all drives until a network drive that sleeps had answered.
- Fast Leftovers took network drives for disks that are always there, so what is on a server that is off could look like a leftover.

## [2.7.0] - 2026-12-30

### Added

- **Fast Taskbar**: a clean taskbar with Start, your apps, network, volume and clock, on every screen. Off until you turn it on. Windows' own is only hidden, and comes back however this one ends.
- **Fast Leftovers** finds what uninstalled apps left in folders, shortcuts and the registry. It suggests, you tick. Files go to the recycle bin, keys are saved first and can be put back.
- **Fast Registry**: a registry explorer with a search through everything in about 5 seconds, an address bar, favourites, and undo for every change.
- Fast Apps has the settings of all apps in one place. Open windows follow at once.
- Fast Files: redo with `Ctrl+Y`, and undo for deleting. A view for one folder alone. Closed tabs open again with `Ctrl+Shift+T`, tabs can be dragged and have a menu, and the last ones can open at the start. Typing an address suggests folders. SHA-256 checksum in the properties. Create a shortcut, eject a drive, select the others, paste a copied picture as a file, and see what another PC shares.
- Fast Task Manager: go to an app's window or ask it to close, restart services and choose when they start, and show a service's process.
- Fast Disk Space lists the largest files.
- Fast Photo Viewer: slide show with `P`, print, put a picture on the desktop.
- Fast Video Viewer can stay above other windows (`T`).

### Fixed

- Fast Start always opened on the main screen when the Windows key was pressed. It opens on the screen the mouse is on.
- Animations kept the processor busy where the graphics driver is set not to wait for the screen.

## [2.6.0] - 2026-12-30

### Changed

- Fast Search needs about half the memory, and is as fast as before or faster. New files no longer hold up a search for a moment.
- Fast Start ends Windows' own Start menu and search window, which wait in memory even when nobody opens them. A switch in the settings keeps them.
- Fast Search turns off Windows' own search index while it is installed: both did the same work, and Windows' writes to the disk for it. **Remove** turns it on again. An installed service does this with **Update**.

### Fixed

- The memory shown for Fast Search left out a large part of it.
- Ctrl or Shift with the Windows key or the Start button, and Ctrl+Esc, open Fast Start instead of Windows' own menu.

## [2.5.4] - 2026-12-29

A clean-up: all apps were gone through line by line. Nothing was taken away.

### Changed

- Fast Search finds common letters and words several times faster: going through 1.5 million names in which nearly all match takes 9 instead of 40 ms on one processor core. An installed search service gets this with **Update** in its settings.
- Fast Task Manager does less work every second, and lists the graphics cards again after a driver update instead of showing old numbers.
- The photo viewer lists folders and prepares copied pictures in the background, so large folders and slow drives don't hold up the window. Minimized, it draws nothing.
- Fast Files opens a typed address in the background: one on a server that is off no longer freezes the window.
- The documentation explains why things work the way they do, not only how.

### Fixed

- Names that Explorer's own order can't put in a clear order could make an app close while sorting. The order is as in Explorer, and always clear.
- Copying and pasting no longer fail now and then when another program is looking at the clipboard.
- Clicking quickly with the right or the middle button counts every click.
- Fast Files: searching goes on by itself, folder by folder, if the search service was stopped. A terminal opens in folders with a `;` in their name. If taking files out of an archive fails, only what it made itself is deleted.
- Searching for a day finds the right files on days when the clocks change.
- Fast File Recovery: files called `NUL`, `CON` and the like, which Windows doesn't allow, were lost while they were reported as saved; they now get a `_` in front. A file with gaps never replaces another one. If nothing could be read, it no longer says "Your files are back". Notes of quick searches are tidied up too.
- Fast File Recovery and Fast Disk Eraser: the list no longer scrolls behind the settings.
- Fast Video Viewer: subtitles with missing empty lines or numbers are read, some HEVC videos that stopped are played, and the volume follows a touchpad evenly.
- Fast Task Manager: programs in folders such as `C:\Windows.old` are no longer listed as part of Windows.
- Fast Search follows a drive correctly when another kind of drive takes its letter.

## [2.5.3] - 2026-12-28

### Changed

- The search in Fast Start is a real text field: the caret blinks and goes where you click, the mouse becomes a text cursor, dragging selects, two clicks take a word and three everything, and a right click offers cut, copy and paste. All but the right click also work in the fields of Fast Files, Fast Task Manager and Fast File Recovery.

### Fixed

- Letters written with AltGr, such as ą or ă, no longer select, copy or replace what is in a text field.
- A text that is longer than its field no longer jumps when you click into it.
- Fast Start: with the mouse over the search, Enter opens the first thing that was found again. Typing only a space no longer makes Enter open a pinned app.
- Fast Start: a path that exists, such as `C:\Windows`, comes first, also when an app has a similar name.
- Fast Start no longer stops for a moment when you type a path on a network drive or a sleeping disk.

## [2.5.2] - 2026-12-27

### Changed

- Right-click menus are rounder, with a softer shadow, and open at once. The photo viewer has the same menu with symbols now.
- Fast Files has more colours: places, drives and tabs have coloured symbols, file types have a coloured dot, and a drive that is soon full turns orange before it turns red.

### Fixed

- Fast Start always closes when you click next to it. After it was opened with a click on Start, it could stay open.

## [2.5.1] - 2026-12-27

### Changed

- The windows open sooner: Windows prepares the window and the fonts while the graphics card is still starting. Fast Task Manager also measures before its window is there.
- Fast File Recovery: a thorough search of a disk with recordings (.ts) is several times faster, and no longer finds the same recording again and again.

### Fixed

- When the graphics driver restarts, files that are being copied, moved or packed are finished first. Before, that could cut them off half-way. The same goes for a picture that Fast Photo Viewer is saving.
- Fast Task Manager no longer waits for a disk that sleeps or is about to fail.
- Fast Files: when one of several files can't be moved back, undoing goes on with the others, and what is left can be undone later. Undoing can't overwrite a file, not even one that appears in that moment.
- Fast File Recovery finds more on damaged NTFS disks: also where the beginning of the list of files can't be read, where that list is in many pieces, and files that are in very many pieces themselves.
- Fast File Recovery no longer puts deleted files into a folder that only took the place of theirs, and reports fewer files whose space was used again.
- Fast File Recovery: disks with bad sectors are read more quickly, and Stop works at once there. A file that was stopped half-way isn't filled up with zeros and kept.
- Fast File Recovery: a search that is continued doesn't list files twice, and one strange file can't end the whole search.
- Fast File Recovery reads memory cards and USB disks with sectors of 4 KB, and folders of more than 4 MB on exFAT.
- Updates no longer leave their setup in the temporary folder. Those of earlier updates are removed as well.
- The search service looks only at folders on this PC's drives, whatever it is asked for.

## [2.5.0] - 2026-12-27

### Added

- Fast Task Manager: the graphs have a scale at the left, the time below, and the name and colour of each line.
- Fast Task Manager: services can be sorted by name, status and the other headings.
- Fast Task Manager: a startup app can be found in its folder, with buttons above the list or a right click, which also copies its path and shows its properties. Apps from the store have their real name and icon.
- Fast Start: icons for This PC, Settings, Run and the other places on the right.

### Changed

- The scroll line of Fast Start, Fast Task Manager and Fast Disk Space can be dragged and clicked.
- Highlights and scrolling answer sooner, in the same frame as the mouse. Buttons, cards and choices light up softly everywhere.
- Fast Photo Viewer and Fast Video Viewer start with a page that has a button to open something.
- Starting Fast Task Manager again shows the window that is open already.

### Fixed

- Fast Task Manager no longer stays on top of other windows unless you turn that on. The switch starts off again for everyone.
- With the mouse on a process, the highlight stays under the mouse when the list sorts itself, instead of flying after the process. That also cost many times the processor time.
- Closing Fast Photo Viewer while it saves a picture no longer cuts the saving off.
- Fast File Recovery no longer freezes while it finds names for many thousands of files called the same, and a damaged exFAT folder can't fill the memory anymore.
- Fast Disk Eraser says so when a file was compressed by Windows with `compact /exe`: its old contents may be elsewhere on the disk.
- Fast Files, set to open instead of Explorer, no longer takes an older address of its own for what was there before. Turning it off leaves no empty keys behind.
- The search service refuses impossible sizes from a damaged drive instead of asking for that much memory.
- Fast Files: archives with extremely deep folders, and renaming a new folder after you went elsewhere.
- Fast Start: quick clicks on its switch can no longer overtake each other, and holding `Ctrl+Shift+Esc` opens Fast Task Manager only once.

## [2.4.0] - 2026-12-27

### Added

- **Fast Task Manager**: processes, processor, memory, disks, network, graphics cards, apps that start with Windows, and services. With temperatures, and how worn an SSD is.
- **Fast Start**: a Start menu in two columns that opens with the Windows key, with a search that puts your apps first. Off until you turn it on.
- **Fast Files opens in place of the Open and Save windows** of browsers and other programs. There is a switch for it in the settings, and removing Fast Files brings the old ones back.

### Changed

- Fast File Recovery writes its notes about a long search much less often, so that it doesn't wear out the drive they are on. Saving them no longer needs a copy of everything in memory.
- Minimized windows are not drawn anymore, and every app keeps less text ready in memory.

### Fixed

- A damaged video that trips up the built-in decoder can no longer close Fast Video Viewer.
- Fast Files and the tray icon no longer wait for ever if the search service hangs.
- Fast Disk Eraser, Fast Photo Viewer and copying to the clipboard check the memory they hand to Windows more strictly.

## [2.3.1] - 2026-12-27

### Changed

- Highlights in Fast Files glide to what is under the mouse and settle softly instead of jumping there. The one around the folder that files are dragged over bounces a little, and the folders in the path at the top have it too. Switches and buttons in the settings of every app move as softly. With animations turned off in Windows nothing moves.
- A folder is only highlighted while dragging if the files can go there.

### Fixed

- Files and folders in Fast Files can be dragged into folders again, onto the places on the left and the tabs, and out to other programs.

## [2.3.0] - 2026-12-27

### Added

- **Fast Disk Eraser** is part of Fast Apps. It overwrites files and folders before it deletes them, and cleans the free space of a drive, where deleted files still are. Nothing starts until you hold the button, and Windows, your programs and whole drives are refused. What could not be erased is listed with the reason.
- **Erase for good…** in the right-click menu of Fast Files puts the chosen files on its list.

### Changed

- The launcher and the settings of every app stand in the middle of a large window instead of at its left edge.

### Fixed

- A ZIP that was changed twice in a moment could still show what was in it before the second change.

## [2.2.0] - 2026-12-27

### Added

- **Fast File Recovery** is part of Fast Apps. It finds deleted files on a disk, a memory card or a stick, shows pictures and text before you bring them back, and copies them to another disk. It searches the lists of files for names and folders, and every part of the disk for the files themselves. The disk that is searched is never written to. A stopped search can go on later, and a disk that is failing can be copied into a file first. Windows asks for an administrator only once you search a real disk.
- **Copying, moving and deleting in Fast Files show a card in the corner** with how far it is, how fast and how long it takes, and buttons to pause and to stop. The button in the taskbar shows it too. Several at once have a card each, and so do extracting and packing.
- **The recycle bin opens in Fast Files**: see what is in it, put things back, delete them for good or empty it. With **Replace Explorer** on, the one on the desktop opens there too.

### Changed

- **Properties of a folder or a drive** count at once with instant search on, instead of going through every folder. Press **Update the service** in the launcher for it.
- A drive shows how full it is in its properties.
- Right-click menus have round corners and the colours of Windows' own.
- A window that is closed while files are being copied goes to the taskbar until it is done.

### Fixed

- A file that was still being written stayed at 0 B in the list until it was read again.
- A place on the left that is right-clicked is highlighted while its menu is open.
- Every app crashed unseen while its window closed, on some graphics drivers. Nothing was lost, but Windows wrote a crash report of some megabytes each time.
- The search service could read a drive again and again after it was done, about every ten seconds, and leave its files out of the results in between. It asked Windows for the changes from a place that is not allowed. If following a drive ever fails now, its files stay searchable, and it is read again after a wait that grows up to an hour.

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
