# Fast Search

An index of every file name on this PC, kept in memory by a Windows service. Fast Files searches with it and shows folder sizes from it, Fast Disk Space draws whole drives with it. All of them work without it, only slower.

## Turning it on, stopping it, removing it

In the settings of any of the apps, or in the launcher, under **Instant search**:

| Button | What happens | Asks for an administrator |
| --- | --- | --- |
| **Turn on** | Copies the program to `C:\Program Files\Akulav\Fast Search`, installs the service and starts it. It starts with Windows from then on. | yes, once |
| **Stop** | The service ends and its memory is free. It starts again with Windows, or with **Start**. | no |
| **Remove** | Stops it, deletes the service and its program. Nothing of it stays. | yes |

**Closing an app changes nothing:** the service goes on by itself, so the next search is instant again. The icon next to the clock shows it: how far reading the drives is, how many files it knows, the memory and processor time it takes. **Start with Windows** for that icon is in the launcher; the service doesn't need it.

Uninstalling Fast Apps removes the service too. The same from a terminal (in the folder of Fast Apps):

```powershell
.\fast-search.exe status
.\fast-search.exe stop
.\fast-search.exe start
.\fast-search.exe install    # as administrator
.\fast-search.exe remove     # as administrator
```

**Windows' own index** (the service "Windows Search", `WSearch`) is stopped and turned off when ours is installed or updated, as it would do the same work again and write to the disk for it. **Remove** and the uninstaller turn it on again the way it was before; one that was off already stays off. Without it Windows' own search still works, more slowly, and so does the search inside of files and in Outlook. How it was is noted under `HKEY_LOCAL_MACHINE\SOFTWARE\Akulav\Fast Search`.

Without any of our programs, in a terminal as administrator: `sc.exe stop AkulavFastSearch`, then `sc.exe delete AkulavFastSearch`, and for Windows' own index `sc.exe config WSearch start= delayed-auto`. The service is also in Windows' own list (`services.msc`) as "Fast Search".

## What can be typed

All words must be found in the name, in any order. Capital letters don't matter.

| Type | Finds |
| --- | --- |
| `holiday rome` | both words in the name |
| `"in rome"` | exactly this, with the space |
| `!paris` | names without it |
| `*.jpg` | names that end like this |
| `IMG_????.jpg` | `?` is one character, `*` any text |
| `ext:jpg,png` | files of these types |
| `photos\ rome` | "rome", in a folder whose name ends with "photos" |
| `size:>100mb` `size:<1kb` `size:1gb..4gb` | by size (`kb`, `mb`, `gb`, `tb`) |
| `date:today` | also `yesterday`, `week`, `month`, `year` |
| `date:2026-12-24` `date:2026-12` `date:2026` | changed on that day, in that month, in that year |
| `date:>2026-01` `date:2026-01..2026-03` | since then, between these |
| `folder:` `file:` | only folders, only files |

The best matches come first: the exact name, then names that start with the word, then those with a word that does, then the rest.

From a terminal: `fast-search find holiday ext:jpg`, or `find -n 500 …` for more than 50.

## How it works

**Reading a drive.** NTFS keeps a list of all its files, the master file table. The service reads that list straight from the drive instead of opening every folder. Other fixed drives (exFAT, ReFS) are walked folder by folder. Removable and network drives are left out.

**Staying up to date.** NTFS also keeps a journal of changes. The service waits for new entries and looks up only the files they name. On other drives it waits for Windows to report a change and then reads the drive again, a large one less often. If following a drive fails, what is known of it stays searchable, and it is read again after 20 seconds, then after longer and longer waits, up to an hour.

**Searching.** The names are one long text in small letters. The longest piece of the query is looked for in all of it with the processor's vector instructions, on all cores; only names that have it are looked at closer. The first 10 000 matches can be scrolled through.

Why one long text: the processor reads memory that lies in a row many times faster than memory it has to jump to, so going through all names costs a few milliseconds, and no clever index has to be kept up to date with every change. A match is only a position in that text; the files are in the same order as their names, so the right one is found by stepping ahead from the last match, in larger and larger steps. With common letters, where nearly every name matches, that is four to five times as fast as looking through the whole block of files each time.

**Memory.** A file takes 24 bytes and its name; what only few files have, such as several names or a size over 4 GB, is kept beside that. The lists grow in small steps: by themselves they would double, and one new file would take as much memory as all others together. Folder sizes are let go of ten seconds after the last question. The number the apps show is all the memory the service keeps for itself, whether it is in the RAM at that moment or not.

**A drive can change its nature.** If a drive letter comes back as something else, such as an exFAT drive in the place of an NTFS one, it is followed in the way that fits it now.

**Folder sizes** are added up from the index when they are asked for, and again after something changed. They are the space on the disk: compressed and sparse files count for what they take, hard links once.

Code: `ntfs.rs` (reading the drive), `index.rs` (the names, searching, adding up), `walk.rs` (other drives), `drives.rs` (which drives there are, following changes), `server.rs` (answering), `service.rs` (installing, removing), `indexer.rs` (turning Windows' own index off and on again). The messages are in `crates/common/src/search.rs`, the query in `query.rs`.

## Privacy and security

- **Only names, sizes, dates and attributes, only in memory.** Files are never opened. Nothing is written to the disk and there is no network code in it.
- **One thing it changes on a drive:** where NTFS' journal is off, it is turned on, with 32 MB. It is on by default for the drive Windows is on. Remove leaves it on, as other programs may use it by then; `fsutil usn deletejournal /d D:` turns it off.
- **Why the index isn't kept on the disk.** Reading the drives again takes a few seconds after Windows starts. A copy on the disk would have to be written again and again as files change, which wears an SSD for no gain while the PC runs. So the service writes nothing at all.
- **You find what you may see.** The service can read everything, you can't. Before a name goes out, the service opens the folder it is in *as the user who asks*, and leaves out what that user could not list. Only programs on this PC can ask, not others in the network.
- **It runs as the system** with nearly all of its rights taken away, because Windows lets nobody else read the file table. That is why its program is copied to `C:\Program Files`: a service that starts from a folder you can write to could be swapped by any program you run.
- **Anyone signed in at this PC can stop and start it.** Installing, changing and removing it needs an administrator.

## Trying it without installing

```powershell
fast-search run D:\some\folder    # only this folder, walked, no administrator needed
fast-search run                   # all drives, as administrator
fast-search bench holiday         # how long a search takes
```

`run` answers the apps the same way the service does, until it is closed with `Ctrl+C`.
