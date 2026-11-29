# dubplate

*(formerly songcopy)*

Copy a list of songs out of a big music library into another folder (a USB stick, a DJ
folder, a party mix) without hunting for each file by hand.

Give it a spreadsheet, a text list or a playlist. It finds each song in your library and
copies it, then tells you exactly which songs it couldn't find, so you know what to go
and get.

**It only ever copies.** It never moves, deletes or overwrites anything. If a file is
already in the destination it's skipped, and a different file with the same name gets
" (2)" added rather than being replaced. (The one place dubplate manages files is the library
on a [rekordbox stick](#rekordbox-usb-sticks), as rekordbox does; it's backed up first.)

It can also make **rekordbox USB sticks** for Pioneer decks, with playlists, BPM, key, beat
grids and waveforms, without rekordbox. It works out **BPM, key and loudness** for your whole
library, suggests **songs that fit a set**, finds **songs you've saved twice**, and reads your
**Traktor** collection and **Mixxx** library (their playlists, beat grids and cue points).

A single small program for Windows, macOS and Linux, written in Rust. Nothing else to install,
and it updates itself.

**New to dubplate?** The [guides](docs/index.html) walk you through everything step by
step, for DJs of every level.

## Contents

[Install](#install) · [Quick start](#quick-start) · [Using the web page](#using-the-web-page) ·
[Terminal](#terminal) · [Sticks](#the-sticks-view) · [USB sticks for CDJs/XDJs](#usb-sticks-for-cdjs--xdjs) ·
[Rekordbox USB sticks](#rekordbox-usb-sticks) · [Traktor and Mixxx](#traktor-and-mixxx) ·
[Library: BPM, key and loudness](#library-bpm-key-and-loudness) · [Duplicates](#duplicates) ·
[Missing songs on Soulseek](#finding-missing-songs-on-soulseek) · [Settings](#settings) ·
[What it remembers](#what-it-remembers) · [Windows](#windows-music-on-another-computer) ·
[How matching works](#how-matching-works) · [Troubleshooting](#troubleshooting) ·
[Development](#development) · [Credits](#credits)

## Install

> **dubplate is in alpha.** Until 1.0, builds are test builds, published as
> [pre-releases](../../releases). Expect rough edges, and try anything for a gig beforehand.

Download the program for your computer from the [releases page](../../releases) (the newest
at the top):

- **Windows:** `dubplate-windows-x86_64.exe`. Put it wherever you like (the desktop is
  fine) and double-click it. Windows may warn about an "unknown publisher" because the app
  isn't code-signed: click **More info → Run anyway**.
- **Linux:** `dubplate-linux-x86_64`. It runs on any 64-bit Linux:

  ```
  install -m 755 dubplate-linux-x86_64 ~/.local/bin/dubplate
  ```
- **macOS:** `dubplate-macos`, one program for Intel and Apple-silicon Macs (macOS 11 or
  newer). In Terminal:

  ```
  mkdir -p ~/.local/bin
  install -m 755 ~/Downloads/dubplate-macos ~/.local/bin/dubplate
  xattr -c ~/.local/bin/dubplate
  ~/.local/bin/dubplate
  ```

  `xattr -c` tells macOS you trust it: it isn't signed by a paid Apple developer ID, so
  macOS would otherwise refuse to open it. Converting for decks needs ffmpeg:
  `brew install ffmpeg`.

### Updates

The page tells you when a new version is out and shows what changed. Click **Update now**:
dubplate downloads it, checks it against the release's checksum, keeps the current version
and restarts. **Go back to …** in the page footer returns to the version you had.

- It asks GitHub for the newest release at most every 6 hours, and nothing else is sent.
- Untick **check automatically** to turn that off; **Check for updates** still works.
- In a terminal: `dubplate update`, `dubplate update --check` or `dubplate update --rollback`.

## Quick start

1. Run `dubplate` (or double-click it on Windows). Your browser opens its page.
2. Drop your song list onto the page.
3. Check what it found (green = found, orange = check it, purple = only another version,
   red = missing).
4. In the panel beside the list, pick **A folder** (e.g. your Traktor folder), **A plain USB
   stick** or **A rekordbox stick**, choose where, and click the button.
5. Missing songs: if you use slskd, **🔎 Find on Soulseek** fetches them (see
   [below](#finding-missing-songs-on-soulseek)). Otherwise get them your own way, then load the
   same list again: only the new ones are copied.

Every option on the page has a **?** next to it that explains it (hover, or tap on a phone),
and **How dubplate works** in the Set view is a short guide.

## Using the web page

```
dubplate
```

This starts dubplate and opens http://localhost:8765 in your browser. Keep the window it
runs in open while you use the page; close it to stop. Running it again while it's already
running just opens the page.

The bar at the top has one view per job, and each keeps its place while you're in another:

| View | For |
|---|---|
| **Set** | your song list: what was found, and where it goes |
| **Library** | BPM, key and loudness for every song; search, sort and filter ([below](#library-bpm-key-and-loudness)) |
| **Sticks** | what's on your USB sticks, their backups, and a playlist or set straight from a folder ([below](#the-sticks-view)) |
| **Soulseek** | every search and download for the set ([below](#finding-missing-songs-on-soulseek)) |
| **Duplicates** | songs saved more than once ([below](#duplicates)) |
| **Settings** | music folders, DJ apps, Soulseek, analysis, updates ([below](#settings)) |

The rest of this section is the Set view.

### 1. Your song list

Drop a file onto the page, or click to choose one, or paste the list:

- **Spreadsheets** (.csv, .tsv, .xlsx): a header row with **Artist**, **Title** (or Song /
  Track / Name), **Album** and **File** (or Path), in any order. Spotify exports (e.g.
  from Exportify) work as they are.
- **Text files** (.txt), one song per line: `Artist - Title`, a file name, or a path.
- **Playlists** (.m3u / .m3u8), including VLC-style `file:///…` entries and playlists made on
  another computer (matched by name).
- **Traktor playlists** (.nml): right-click a playlist in Traktor → **Export Playlist**, or
  use your whole `collection.nml` and pick a playlist (terminal: `--from-playlist NAME`).
  **From Traktor…** at the top of Set loads one straight from your collection. Paths from
  another computer are fine: songs are matched by artist, title and file name.
- **Mixxx playlists, crates and history sessions:** **From Mixxx…** at the top of Set.
- **Pasted** rows from Excel or Google Sheets, or `Artist - Title` lines.

**If a song exists as both FLAC and MP3** picks which copy to use when you own both.

### 2. Check what was found

| Colour | Means | Copied? |
|---|---|---|
| **Green**, found | the exact song | yes |
| **Orange**, best guess | a close match: a typo or a different spelling. Listen with ▶ to check | yes (untick to leave it out) |
| **Purple**, other version only | you asked for e.g. the *Extended Mix* but only have the radio edit or a remix | **no**, unless you tick it |
| **Red**, not found | not in your library; "Did you mean" suggestions and a search box help | no |

- Click a count (or a chip under them) to show only those songs.
- Songs your library has analysed show their **BPM and Camelot key**.
- Every song has a **▶** button to listen, and a menu listing the other versions you own.
- **Download the missing songs as a CSV** saves the red and purple songs, with the closest
  thing your library has: a shopping list.

### 3. Send this set

The panel beside the list (below it on a phone) has three destinations, each remembering its
own folder. Choosing one never changes the list: songs already there are marked **already
there** and left unticked, and **Hide songs already there** hides them.

- **📁 A folder.** For your DJ software (e.g. the folder Traktor watches) or any
  folder. Files are copied exactly as they are. Options:
  - **Keep Artist / Album folders**: recreate your library's folders. Off: one flat folder.
  - **Number files in list order**: `007 - …`, so the folder sorts in your list's order.
  - **Also make a playlist file**, in list order: `playlist.m3u8` for any app, a Traktor
    `.nml` (in Traktor: right-click **Playlists → Import Playlist**; artist, title and album
    come along) or a rekordbox `.xml` (in rekordbox: **Preferences → Advanced → rekordbox
    xml**, choose the file; the playlist shows under **rekordbox xml**). Files are listed
    where they were copied to: open the playlist on the computer that sees them there, or let
    Traktor / rekordbox relocate them.
  - **Leave out songs Traktor already has** (or Mixxx; shown when your DJ app has some of
    the list): songs whose file, or artist and title, are in its collection are unticked and
    marked **in Traktor** / **in Mixxx**.
- **💾 A plain USB stick.** A numbered folder per set. See [USB sticks](#usb-sticks-for-cdjs--xdjs).
- **🎛 A rekordbox stick.** A stick the decks read like one made in rekordbox. See
  [Rekordbox USB sticks](#rekordbox-usb-sticks).

Under the panel, **Songs that fit this set** suggests songs from your analysed library at a
close BPM, in keys next to the set's on the Camelot wheel and about as loud; **+ Add** puts one
at the end of the list. See also [What it remembers](#what-it-remembers).

## Terminal

```
dubplate find  mylist.csv                       # check only, copies nothing
dubplate copy  mylist.csv ~/Desktop/Party       # copy
dubplate copy  mylist.xlsx /media/usb --number --playlist --prefer mp3
```

| Option | What it does |
|---|---|
| `--prefer flac\|mp3\|any` | which format when a song exists in several (default `flac`) |
| `--folders` | keep Artist/Album folders instead of one flat folder |
| `--number` | put the list order in front of file names: `001 - …` |
| `--playlist` | also write `playlist.m3u8`; `--playlist=traktor` writes `NAME.nml`, `--playlist=rekordbox` `NAME.xml` |
| `--skip-traktor` | leave out songs your Traktor collection already has |
| `--skip-mixxx` | leave out songs your Mixxx library already has |
| `--strict` | don't copy best guesses |
| `--any-version` | copy the version you have when the exact one (e.g. Extended Mix) isn't there |
| `--usb` | USB for CDJs/XDJs: numbered playlist folder, converts what decks can't play |
| `--usb-format aiff\|mp3` | what `--usb` converts to (default `aiff`) |
| `--rekordbox` | make a [rekordbox stick](#rekordbox-usb-sticks): DEST is the stick, the list becomes a playlist |
| `--convert aiff\|mp3\|wav\|none` | what `--rekordbox` converts songs older decks can't play to (default `aiff`) |
| `--name NAME` | playlist (folder) name for `--usb` / `--rekordbox` (default: the list's file name, or the Traktor playlist's name) |
| `--from-playlist NAME` | which playlist of a Traktor `.nml` that has several (e.g. your `collection.nml`; folders as `Gigs / Friday`) |
| `--recopy` | also copy songs already copied to that destination on an earlier run |
| `--dry-run` | show what would happen, copy nothing |
| `--music PATH` | the library (default `~/Music`; on Windows the server's share) |
| `serve --no-browser --dest FOLDER --port N` | web page options |
| `serve --host 0.0.0.0 [--allow-host NAME]` | open the page from other devices; see [below](#opening-the-page-from-another-device) |

Songs it can't find are printed in red and saved next to your list as `<list>-missing.csv`.

```
dubplate copy friday.csv E:\ --rekordbox             # a rekordbox playlist "friday" on the stick
dubplate copy collection.nml E:\ --rekordbox --from-playlist "Gigs / Friday"   # a Traktor playlist
dubplate restore-stick E:                             # list the stick's backups
dubplate restore-stick E: "2026-11-27 21.04.10"       # put one back
```

## The Sticks view

**Sticks** lists the USB sticks plugged in (drive letters on Windows, `/Volumes` on a Mac,
`/media` and `/run/media` on Linux); **Choose a folder as a stick…** covers one that isn't
listed. For the stick you pick, it shows:

- **What's on it:** its rekordbox playlists and how many songs each has (read from the stick
  itself, so a stick made by rekordbox shows too), and its set folders.
- **Add to this stick:** a rekordbox playlist or a plain set folder, made **from a folder**
  (every song in it and the folders inside it, in name order: no list needed), from the set
  in Set, or from a Traktor or Mixxx playlist (checked in Set first).
- **Backups** of its rekordbox library, with **Restore…**.

## USB sticks for CDJs / XDJs

Choose **💾 Make a USB for the decks** on the page (or `--usb` in the terminal) and pick the
stick, or a folder on it.

- **One folder per set.** Songs go into the **playlist folder** you name (`Friday/001 - …`),
  numbered in your list's order. The number is the song's position in the list, so songs you
  add later slot into their place. Use a different folder name for each set; several sets can
  live side by side on one stick.
- **Converted only where needed.** MP3, AAC and 16/24-bit WAV/AIFF at 44.1/48 kHz are
  copied unchanged. Everything older Pioneer decks (XDJ-1000, CDJ-900/2000) can't play,
  meaning FLAC, ALAC, Opus/Ogg/WMA and hi-res, is converted to **AIFF** (lossless, default)
  or **MP3 320**. Tags and artwork are kept.
- **On the deck:** browse the stick with the deck's folder view. Format the stick as
  **FAT32**, the one format every Pioneer deck reads.

Converting needs **ffmpeg**. On Windows the page has an **Install ffmpeg now** button
(uses winget). On Linux: `sudo apt install ffmpeg`.

If ffmpeg isn't installed, files that need converting can't be copied, but MP3, WAV and AIFF
still are. With no ffprobe to check them, dubplate tells you how many WAV/AIFF files went
over unchecked, since older decks only play those at 44.1/48 kHz, 16/24-bit.

This is a plain-folder USB: the decks show folders, with no BPM, waveforms or beat grids.
For those, make a [rekordbox stick](#rekordbox-usb-sticks) instead.

Copies are written to a hidden temporary file and only get their real name once they're
completely on the stick. A stick pulled out, or a window closed mid-copy, never leaves a
half-written song behind under its real name.

## Rekordbox USB sticks

Choose **🎛 A rekordbox stick** beside your set (or `--rekordbox` in the terminal), or use the
[Sticks view](#the-sticks-view), and pick the stick itself (its top folder, e.g. `E:\` or
`/media/you/USB`).

The decks then read the stick as if rekordbox had made it:

- **Your set is a playlist** in the deck's library browser (under PLAYLIST), in your list's
  order.
- **BPM, key, beat grid and waveforms** for every song: the overview and scrolling waveforms,
  in colour on decks that draw colour.
- **Several sets per stick.** A new playlist name adds a playlist next to the others. Sending
  a set with the same name again replaces that playlist. Playlists already on the stick stay,
  including ones made on a deck or by rekordbox.
- **Songs older decks can't play are converted** for the stick. MP3, and WAV/AIFF at
  44.1/48 kHz, are copied as they are; everything else (FLAC, ALAC, AAC, Ogg, hi-res) becomes
  AIFF (default), MP3 320 or WAV. Formats dubplate can't decode itself (Opus, WMA, APE,
  WavPack…) are read through ffmpeg, so they need it installed (dubplate keeps a FLAC copy of
  each in its folder, under `decoded`; deleting that folder is always safe, copies are made
  again when needed). Your library's
  files are never changed. Pick "Leave them as they are" for decks that play FLAC
  (CDJ-2000NXS2, CDJ-3000 and newer); Ogg Vorbis files, files above 96 kHz or 24-bit,
  lossless files below 44.1 kHz and anything below 16 kHz still won't play there, and dubplate warns about those in the set.
- **The stick must be a stick.** dubplate refuses a folder that is, or holds, one of your
  library folders, since a rekordbox stick manages its own files.
- Use a **FAT32** stick (exFAT works on newer decks).

**Analysis.** Each song is analysed once, the way rekordbox's Normal analysis does it: one
tempo fitted to the whole song, then the beat grid, key and waveforms. That takes a few
seconds a song, several songs at a time. The result is remembered, so the next stick with
that song is quick. A song is analysed again only when its file changes. A file that can't
be read is left out and listed; the rest of the set still goes on.

**Traktor's and Mixxx's beat grids and cue points.** Songs in your Traktor collection or
Mixxx library get **their beat grid, BPM, key and cue points** instead of dubplate's analysis
(the waveforms are still dubplate's); see [Traktor and Mixxx](#traktor-and-mixxx). Hot cues
become A–H (Mixxx's up to P); other cues and saved loops become memory cues; cue names are
kept. A song is recognised by its file name and size, so the
library can be at another path for Traktor (`C:\Music\…`, `\\server\…`) than for dubplate.
Songs Traktor doesn't have are analysed as usual. **Check the cues on your decks:** MP3s in
particular can be decoded a few milliseconds apart by different programs.

**Backups.** Before anything is written, dubplate keeps a copy of the stick's library (its
databases, not the music). The page lists them under the stick, each with **Restore…**;
in the terminal, `dubplate restore-stick STICK`. Restore puts the stick's playlists back as
they were, and first backs up what the stick holds now.

- An export that changes nothing, or that fails before writing anything, doesn't use up a
  backup.
- dubplate keeps the **first** backup (the library from before dubplate first touched the
  stick) plus the newest ones, 10 in all. A backup you restore is never pushed out by the one
  made just before it.
- Backups belong to the stick, not to the drive letter it gets today. dubplate leaves a small
  folder on it, `.dubplate`, with the stick's id. On Windows and Linux it also notes the
  stick's serial number, so a stick copied from another one gets backups of its own.
- Only one dubplate writes a stick at a time; a second one (another window, a terminal) is
  told to wait.
- Making and restoring rekordbox sticks, updating dubplate and installing ffmpeg are only
  possible on the computer dubplate runs on; on other devices the page switches them off.

**Managing the stick, as rekordbox does.** If a song is in no playlist on the stick any more
(you re-sent a set without it), its copy on the stick is removed with the next export. These
are only files dubplate put on the stick, never your library. A restore brings that set's
playlist back, but not the removed copy: dubplate says which songs are missing, so you can
send that set again.

**Safe if interrupted.** The stick's databases are swapped in only once everything is
written, by rbxport for an export and by dubplate for a restore. A stick pulled out, or
dubplate closed in the middle, leaves the stick as it was before, or the job is finished
next time dubplate touches the stick.

**Which decks?** The stick format is the one rekordbox writes for Pioneer CDJ/XDJ decks
(`export.pdb`, plus `exportLibrary.db` for the newest). rbxport's author tests it on a
CDJ-3000. **Try a stick on your own decks before a gig.**

This is built on [rbxport](https://github.com/chrisle/rbxport)'s engine by Chris Le (see
[License](#license)).

## Traktor and Mixxx

dubplate reads your DJ apps' libraries and never changes them:

- **Traktor:** `collection.nml` from Traktor's usual folder
  (`Documents/Native Instruments/Traktor …`), or the folder chosen in **Settings → DJ apps**.
- **Mixxx:** `mixxxdb.sqlite` from Mixxx's usual place (`AppData\Local\Mixxx` on Windows,
  `Library/Application Support/Mixxx` or its Containers folder on a Mac, `~/.mixxx` on Linux),
  or the folder chosen in **Settings → DJ apps**. Mixxx can be open.

Either can be switched off there. What they're used for:

- **Song lists:** Traktor playlists, and Mixxx playlists, crates and history sessions
  (**From Traktor…** / **From Mixxx…** in Set).
- **Rekordbox sticks** get their beat grids, keys and cue points for the songs they know.
  When both apps know a song, **Settings → DJ apps** says which one wins.
- **Leaving out songs the app already has** when copying.

A song is recognised by its file name and size, so your library can be at another path for
the DJ app (`C:\Music\…`, `\\server\…`) than for dubplate.

## Library: BPM, key and loudness

The **Library** view works out each song's **BPM, key (Camelot) and loudness (LUFS)**, with
the same analysis rekordbox sticks get, so the page and the stick agree. Click **Analyse** for
the whole library or one folder: up to 8 songs at a time (about an hour and a half for 25,000
songs), and it can be paused; what's done is kept. Only the results are kept, a few hundred
bytes a song, until a file changes. **Settings → Analysis → Analyse new songs automatically**
(off unless you turn it on) does new and changed songs by themselves.

- **Browse** (the column on the left) by artist, album, genre, folder, key or colour, with
  counts; choosing one narrows the table. Folders open one level at a time, with a trail back
  up. The genre is Traktor's or Mixxx's where they have
  one, else the file's tag.
- **The table** can be searched, sorted by BPM, key, hype, loudness or length, and filtered by
  a BPM range, a key and a hype; **Differs from Traktor** shows songs where Traktor heard
  another BPM or key (half and double time don't count). The four numbers at the top are
  filters too.
- **Colours, hype and stars** come from Traktor (or Mixxx): its track colour, "Hype NN" in the
  comment (as puppi3's track analyzer writes it) and rating. Rekordbox sticks get the colour,
  stars, genre and comment too.
- **A song's drawer** shows dubplate's values next to Traktor's, its loudness range and file,
  and **Songs that fit after this one**.
- **Keys** show in Camelot (8A), Open Key (1m, as Traktor shows them) or musical names (Am),
  as chosen in **Settings → Display**; hover one to see all three.
- **Charts** of your library's BPMs and most common keys.

Key detection isn't perfect for any tool (the best agree with people about 70–75% of the
time); where Traktor or Mixxx knows a song, rekordbox sticks get theirs.

## Duplicates

The **Duplicates** view lists songs saved more than once, found by their **audio**, not their
names: an audio fingerprint (Chromaprint) taken during the analysis is compared between songs
of the same length. The same song as FLAC and MP3, on two releases, or downloaded twice is
found; instrumental, acoustic, live and remix versions, and songs whose titles name another
version, aren't counted as copies. Each group marks the **best** copy (lossless first, then
the higher bitrate, then your main music folder) and copies of **lower** quality; **Save as
CSV** keeps the list. It only reports: nothing is moved or deleted. Songs not analysed yet
aren't checked.

## Finding missing songs on Soulseek

If you run [slskd](https://github.com/slskd/slskd) (a Soulseek client with a web page),
dubplate can look for your missing songs there and download the ones you pick.

**Connect it once** (Settings → Soulseek):

1. **slskd address:** the address you open slskd with, e.g. `http://localhost:5030`.
2. **API key:** click **Make a key for me**. dubplate shows these lines with your new key:

   ```yaml
   web:
     authentication:
       api_keys:
         dubplate:
           key: <your key>
           role: readwrite
   ```

   Add them to slskd's options: in slskd's web page under **System → Options → Edit**, or in
   its `slskd.yml`. If there's already an `api_keys:` line, add only the `dubplate:` part
   under it. Save, and restart slskd if it asks. The key needs the role `readwrite`: slskd's
   default (read-only) can't search or download.
3. Click **Test connection**. It shows slskd's version and whether it's logged in to Soulseek.
4. **Add slskd's download folder** under *Also look in*, so downloaded songs are found.
   dubplate offers it with one click when it can see that folder. If slskd runs in Docker,
   its folders have other names inside the container than on your computer: pick the same
   folder with **+ Add a folder…** instead.
5. **Save settings.**

**Use it:** after loading a list, click **🔎 Find N on Soulseek** (or **Find on Soulseek**
under one song). Songs are searched one at a time, in list order, because slskd takes one
search at a time; each waiting song shows its place in line. If slskd says it's busy,
dubplate waits and tries again by itself. For each song, dubplate:

- searches with the song's words (artist, title, and the version, e.g. "extended"; without
  noise like "(Original Mix)" or "feat. X"),
- reads the results with the same rules it uses for your library, so a **radio edit is never
  picked when you asked for the Extended Mix**,
- prefers lossless (FLAC/AIFF/WAV), then MP3 320, drops anything under 192 kbps, and then
  prefers people who can send it now,
- shows its pick under the song, ticked if it's an exact match; **All N files ▾** shows the
  others, each with its own tick.

Check the picks, then click **⬇ Download N files from Soulseek** for every ticked file, or
**⬇** on one file to download it straight away (a second version of a song is one more tick).
If none of the files is right, **None of these is right** makes sure nothing is downloaded
for that song, and **Search with other words…** searches again with words you choose.
Progress shows under each song ("waiting in queue", "downloading 45%") and in the **Soulseek**
view, which lists every search and download for the set (**Stop searching** forgets the ones
still waiting). When they're done, dubplate reads your library again and the songs turn
green, ready to copy.

**Move finished downloads into my music folder** (Settings → Soulseek, off unless you turn it
on) moves each download dubplate asked for out of slskd's folder into a folder inside your
main music folder, **Singles** unless you name another, named "Artist - Title" from its tags.
It never overwrites a file and never touches files dubplate didn't ask for.

dubplate only searches and queues what you confirm; slskd does the downloading, with its
own settings and limits. Your API key is stored only on your computer, in dubplate's
settings file, and is never shown again after saving.

## Settings

**Settings** is in the bar at the top, one section at a time:

- **Music folders:** the **main music folder** (your Music folder until you choose another,
  which can be a shared folder on another computer) and folders to **also look in**, such as a second drive or the
  folder your downloader saves to. Songs from them show the folder's name in front of their
  path.
- **DJ apps:** the folders with Traktor's `collection.nml` and Mixxx's library (automatic when
  they're in their usual place), or off, and which wins when both know a song; see
  [Traktor and Mixxx](#traktor-and-mixxx).
- **Soulseek:** slskd's address and API key, and whether finished downloads move into your
  music folder; see [above](#finding-missing-songs-on-soulseek).
- **Analysis:** whether new songs are analysed by themselves; see
  [Library](#library-bpm-key-and-loudness).
- **Display:** light, dark or automatic, and how keys are shown (kept in each browser).
- **Updates:** the version, checking for updates, and going back.

Settings can only be changed on the computer dubplate runs on, not from another device. The
terminal commands use the same folders (`--music` replaces the main one for that run).

## What it remembers

dubplate remembers what it copied **to each destination**: each folder, and each playlist
folder on a stick.

- **Load the same list again later** (after getting the missing songs) and only the new ones
  are offered: songs already copied there are marked **already there** and left unticked on
  the page (**Hide songs already there** hides them) and skipped in the terminal.
- **A different destination has its own memory.** Songs you copied to your DJ folder still
  go on a USB stick, and a set on the stick doesn't stop the same song going into another set.
- A song is offered again if its copy has been deleted. To copy something again anyway,
  tick it on the page, or use `--recopy`.
- Nothing extra is written into your destinations (apart from a rekordbox stick's own
  library and dubplate's `.dubplate` folder on it). The memory, settings, saved song analysis and a saved copy of
  your library's song list live in `~/.cache/dubplate/` (Windows:
  `%LOCALAPPDATA%\dubplate\`). Deleting that folder resets dubplate. Songs converted for a
  rekordbox stick are kept there too (`converted`, the newest 2 GB), so a second stick with
  the same set is copied, not converted again. The library analysis (BPM, key, loudness and
  fingerprints) is `library-facts.json` there; deleting it means analysing again.
- Rekordbox stick backups are kept in `~/.local/share/dubplate/stick-backups/`, not in the
  cache folder, so cleaners leave them be. On Windows they're in
  `%LOCALAPPDATA%\dubplate\stick-backups\`, inside the folder above, so resetting dubplate
  there deletes them too.
- Settings and memory from **songcopy** (dubplate's old name) are brought over the first time
  dubplate runs; the old folder is left in place.

## Windows: music on another computer

dubplate starts with your **Music** folder, on Windows as on Linux and the Mac, and never
looks around your network. If your music is on another computer (a home server or a NAS),
choose its shared folder in **Settings → Music folders**, like `\\myserver\music`, or a
drive letter you've mapped to it. Songs are copied over the network into the folder you
copy to.

If Windows hasn't signed in to that shared folder yet, dubplate can't open it: open it once in
File Explorer (it asks for the other computer's username and password and can remember
them), then save the setting again. Use the computer's name rather than its address (like
`\\myserver.local\music`) and it keeps working when the address changes. `dubplate.exe
--music D:\Music` points one run somewhere else.

Windows may warn that the app is from an "unknown publisher" (it isn't code-signed):
click **More info → Run anyway**.

## Opening the page from another device

By default the page only opens on the computer running dubplate. To open it from your phone
or laptop too, start it with `dubplate serve --host 0.0.0.0` and visit
`http://<that computer's name or address>:8765`.

- Anyone on your network can then use it to copy songs from your library (never delete them)
  into folders on that computer, and browse its folders to pick where. Use it on a network you
  trust.
- Settings, testing the Soulseek connection, rekordbox sticks, updates and installing ffmpeg
  only work on the computer itself (http://localhost:8765); the page switches them off elsewhere.
- **Only your songs can be copied from the network**, not other files on that computer.
- The page answers when opened by this computer's address, its name
  (`myserver`, `myserver.local`, `myserver.fritz.box`…) and local names (`.local`, `.lan`,
  `.home`, `.internal`). It refuses public websites' names, so a website can't trick your
  browser into using dubplate. Behind a reverse proxy with its own domain, allow that name
  with `--allow-host dubplate.example.com`.

## How matching works

- **What it reads.** Names like `Artist - Album - 07 - Title.flac` in
  `Artist/Album (Year)/` folders, the usual Lidarr/beets/Picard style. Loose
  `Artist - Title.mp3` files work too.
- **Spreadsheet columns.** It recognises **Artist**, **Title** (or Song / Track / Name),
  **Album** and **File** (or Path), in any order. Spotify-export headers work. Lines
  without headers are read as `Artist - Title`, a filename, or a path.
- **Forgiving spelling.** Case, accents (`Sigur Ros` = `Sigur Rós`), punctuation, small
  typos, `- Remastered 2011` and `feat. X` don't matter.
- **Versions matter.**
  - `(Original Mix)`, `(Album Version)` and plain are the same.
  - `Extended Mix` = `Extended Version`.
  - `Club Mix`, `Radio Edit`, `Live` and `X Remix` are different versions.
- **Several copies.** When you own a song more than once, it prefers the original studio
  album over live recordings, compilations and remix albums, then your chosen format.
- **Long paths.** Paths over Windows' 260-character limit are handled.

The library is read in about a second for 25,000 songs, and a list of 1,000 songs is
matched in well under a second. The song list is saved, so the
web page opens instantly and refreshes in the background, which matters over a network
share. The saved list lives in `~/.cache/dubplate/` (or `%LOCALAPPDATA%\dubplate\` on Windows).

## Troubleshooting

- **"Windows protected your PC".** The app isn't code-signed. Click **More info → Run
  anyway**; you only see this for the first download, not for updates.
- **A song is red but you have it.** Click **Search the library myself…** under it, or check
  the spelling against your file names. Matching reads file and folder names, not tags.
  Then click **Rescan library** if you added it just now.
- **The deck doesn't show the rekordbox playlist.** Pick the stick's top folder (`E:\`), not
  a folder on it; use a FAT32 stick; eject it properly before unplugging. Choose the stick as
  the deck's source and open **PLAYLIST**, not the folder view.
- **A BPM is half or double.** The analysis fits one tempo to the whole song, the way
  rekordbox's Normal analysis does, and a song that's mostly half-time can read as half the
  tempo. dubplate can't correct a BPM by hand yet.
- **"couldn't write the stick".** The message says why; common causes are a full stick or one
  that's write-protected. If anything on the stick had changed, the message names the backup
  that holds the library from before.
- **A song is purple.** You don't have the exact version asked for (e.g. *Extended Mix*).
  Tick it to copy the version you do have, or pick another from its menu.
- **Songs are unticked and marked "already there".** They were already copied to that
  destination (or your DJ app has them, if you chose to leave those out). Tick any to copy
  them again. If they're missing from the list, click **Show songs already there**.
- **The deck doesn't show the songs.** Use the deck's folder view (not its library/rekordbox
  view), and a stick formatted as FAT32.
- **"couldn't convert it - the file may be damaged".** ffmpeg couldn't read that file; try
  playing it on the computer. Its message is included.
- **"ffmpeg isn't installed".** On Windows click **Install ffmpeg now** on the page. On
  Linux: `sudo apt install ffmpeg`.
- **Windows can't find the server.** Make sure you can open `\\<server>\home\Music` in File
  Explorer. On the server, Samba's `hosts allow` and the firewall must allow your network.
- **Port 8765 is taken.** `dubplate serve --port 8766`.
- **Soulseek: "didn't accept the API key".** The key in Settings → Soulseek must match the one in
  slskd's options exactly, and slskd may need a restart after adding it.
- **Soulseek: "the API key is read-only".** Give the key `role: readwrite` in slskd.
- **Soulseek: downloaded, but still red.** The song is in slskd's download folder, which
  isn't in your library folders: add it under Settings → Music folders → Also look in.
- **Soulseek: "slskd stayed busy".** slskd was busy for over a minute (it does one thing at
  a time, and other apps may be using it too). Click **Try again**.
- **Soulseek: "Nothing on Soulseek right now".** Nobody online shares it at the moment, or
  it's named differently; try again later or edit the song's name on your list.

## Development

You need [Rust](https://rustup.rs). Then:

```
cargo test             # unit tests, on a fake library in a temp folder (never real music)
cargo build --release  # target/release/dubplate
```

- **Code layout** (`src/`):
  - `library.rs`: reading the library and matching.
  - `text.rs`: name normalisation, version tags, and a port of Python's difflib.
  - `lists.rs`: reading lists.
  - `copy.rs`: copying, USB conversion, the copy memory.
  - `server.rs` and `page.html`: the web page.
  - `discover.rs`: settings and the Windows server finder.
  - `slskd.rs`: Soulseek through slskd (search, ranking, downloads), with a fake slskd for tests.
  - `update.rs`: the updater.
  - `rekordbox.rs`: rekordbox sticks (analysis, export, backups, restore) with rbxport's engine.
  - `sticks.rs`: the sticks plugged in and what's on them; a folder's songs.
  - `traktor.rs` / `mixxx.rs`: reading Traktor's collection and Mixxx's library.
  - `playlists.rs`: .m3u8, Traktor .nml and rekordbox .xml playlist files.
  - `analysis.rs`: BPM, key, loudness and fingerprints for the library; songs that fit;
    duplicates.
- **Builds.** Every push builds and tests the Windows, Linux and macOS programs on GitHub's machines
  (`.github/workflows/build.yml`), including a smoke test of each built program
  (`tests/smoke_exe.py`, with a path over Windows' 260-character limit).
- **Releases.** Bump the version in `Cargo.toml`, add its notes to `CHANGELOG.md` (the
  updater shows them), then:

  ```
  git tag v1.0.0-beta.1 && git push origin v1.0.0-beta.1
  ```

  The release gets both programs and a `SHA256SUMS` file the updater checks downloads against.
  Alpha/beta tags (anything with a `-`) are published as **pre-releases**: only alpha/beta
  copies of dubplate are offered them. A plain tag (`v1.0.0`) is a regular release, offered
  to everyone.

Versions before 2.0 were a single Python script; it's in the git history.

## Credits

- **The page's layout and look** are modeled on [puppi3's DJ tools](https://github.com/puppi3-music/puppi3s-dj-tools) by
  DJ Puppi3 (puppi3-music, AGPL-3.0): a bar of views across the top, counts that are also
  filters, a drawer for each song. No code is copied from them. dubplate also reads what
  Puppi3's track analyzer writes into Traktor (hype, colours, genres) and puts it on rekordbox
  sticks.
- **The rekordbox stick engine** is [rbxport](https://github.com/chrisle/rbxport) by Chris Le
  (see [License](#license)).

## License

Copyright (C) 2026 vesper-null. dubplate is free software: you can redistribute it and/or
modify it under the terms of the **GNU Affero General Public License, version 3 or (at your
option) any later version**. See [LICENSE](LICENSE).

The rekordbox stick engine comes from [rbxport](https://github.com/chrisle/rbxport)
(copyright Chris Le and contributors, GNU General Public License version 2 or later). dubplate
uses its `rbl-*` crates unchanged, pinned to release v1.10.0. dubplate's analysis code is
adapted from rbxport's app. Both licences let the combined program be distributed under the
AGPL-3.0-or-later.
