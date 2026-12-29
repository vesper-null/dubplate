# dubplate

**Set prep for DJs.** Give dubplate a list of songs and it finds them in your music library,
then copies them to a folder, a USB stick for your decks, or a **rekordbox stick** with
playlists, BPM, key, beat grids and waveforms, without rekordbox. It also tells you exactly
which songs you don't have, and can fetch them from Soulseek.

It's one small program for Windows, macOS and Linux that opens its page in your browser. It
reads your library, Traktor, Mixxx, Serato, rekordbox, VirtualDJ and Engine DJ, and **never changes any of them**
on its own: the one change it makes to your songs is a tag you edit yourself.

**[Guides](https://vesper-null.github.io/dubplate/)** · **[Download](../../releases)** ·
**[What's new](CHANGELOG.md)**

> dubplate is a **release candidate** for 1.0: everything planned for 1.0 is in. Builds are published as
> pre-releases; try anything for a gig beforehand.

## What it does

- **Finds your set.** Spreadsheets (.csv, .xlsx), text lists, .m3u playlists, or playlists
  straight from Traktor, Mixxx, Serato, rekordbox, VirtualDJ or Engine DJ. Every song comes back found, a best guess, another version
  only, or missing; it never swaps an Extended Mix for a radio edit.
- **Sends it where it needs to go.** A folder (say, your Traktor music folder), a plain USB
  stick (songs older decks can't play are converted), or a rekordbox stick that Pioneer CDJs
  and XDJs read, with Traktor's, Mixxx's, Serato's, rekordbox's, VirtualDJ's or Engine DJ's beat grids, hot cues, colours and ratings on it.
  The same stick can play on Denon, Numark and RANE decks too (an Engine DJ library beside the rekordbox one).
  Cue points and loops saved on Pioneer decks stay when dubplate updates the stick, and your
  notes on songs show on the deck as their comment. Songs no DJ app has cued get memory cues
  from their song map (beat in, breaks, drops, beat ends).
  The Sticks view shows what's on each stick, with backups and restore.
- **Knows your library.** BPM, key (Camelot, Open Key or by name) and loudness for every
  song; browse by artist, album, genre or folder, with typed filters and saved views; a half-time BPM fixed with one click (×2); a song
  panel with what mixes well (a Camelot wheel), its versions and where it is; songs that fit your set; and
  songs you've saved twice, found by their audio. Each song's map shows its intro, breakdowns,
  drops and outro in bars, with an energy reading and a check for clipped sound.
- **Plans the set.** Give the tempo you'll play it at: each song shows how far its tempo moves
  (and whether your decks reach it) and, with key lock off, the key it really sounds in, with a
  line of the set's energy. The set sheet prints it all.
- **Edits tags.** Title, artist, album, album artist, genre, year, track, comment and label, on
  one song or on all the songs a Library filter shows (a whole album, say). Only the fields you
  change are written; BPM, key, cue points, ratings, cover art and Serato's and Traktor's data in
  the file stay byte for byte, and each song is checked before the changed one takes its place.
  Undo is in Recent changes.
- **Fills the gaps.** Through your own [slskd](https://github.com/slskd/slskd), it searches
  Soulseek for the missing songs, shows the files it found and downloads the ones you pick.
- **Reads what your DJ tools know.** Traktor's collection and the Mixxx, Serato, rekordbox, VirtualDJ and Engine DJ libraries
  (playlists, crates, grids, keys, cues), and the genres, colours, hype and fitted BPM
  [puppi3's Track Analyzer](https://github.com/puppi3-music/puppi3s-dj-tools) hears, read straight
  from its data folder.
- **Keeps your prep safe.** Settings, sets, notes and stick backups live in a data folder to back
  up, and Settings → Your data saves them all to one file to keep or take to another computer.

## Get it

Download the program for your computer from the [releases page](../../releases):

| | File | Then |
|---|---|---|
| Windows | `dubplate-windows-setup.exe` (or `dubplate-windows-x86_64.exe`, the program on its own) | Double-click it. If Windows says "Windows protected your PC" (it isn't code-signed), click **More info → Run anyway**. The installer puts it in the Start menu, for you only: no administrator needed. |
| macOS 11+ | `dubplate-macos.zip` | Unzip it and drag **dubplate** into Applications. The first time, macOS says it can't open it (it isn't signed by a paid Apple developer ID): click **Done**, then **System Settings → Privacy & Security → Open Anyway**. |
| Linux | `dubplate-linux-x86_64` | `install -m 755 dubplate-linux-x86_64 ~/.local/bin/dubplate`, then run `dubplate`. |

It updates itself: the page says when a new version is out and shows what changed. Converting
songs for older decks needs [ffmpeg](https://ffmpeg.org) (on Windows, the page installs it for
you). The [install guide](https://vesper-null.github.io/dubplate/install.html) has the details.

On a music server, dubplate can also run in Docker (`ghcr.io/vesper-null/dubplate`) and keep one
memory for all your computers, reached through your own Cloudflare tunnel. That's optional: the
download above does everything on one computer. [On a home server](https://vesper-null.github.io/dubplate/install.html#home-server)
has the steps.

## Quick start

1. Run dubplate. Your browser opens its page.
2. Drop your song list onto it, or load a playlist **From Traktor…**, **From Mixxx…**, **From Serato…**, **From rekordbox…**, **From VirtualDJ…** or **From Engine DJ…**.
3. Check what it found: green found, amber a guess to check, blue another version, red
   missing.
4. Beside the list, choose **a folder**, **a plain USB stick** or **a rekordbox stick**, and
   send the set.

Every option on the page has a **?** that explains it. The
[guides](https://vesper-null.github.io/dubplate/) walk through everything step by step, from a
first set to rekordbox sticks, Soulseek and the terminal commands.

## What it never does

dubplate only reads your music library, Traktor, Mixxx, Serato, rekordbox, VirtualDJ and Engine DJ. It copies; it never moves,
deletes or overwrites your songs. The exceptions are ones you choose: a rekordbox stick's own
library, which is backed up before every change, and (if you turn it on) moving finished
Soulseek downloads into your music folder, and tags you change with **Edit tags** (only those
fields; checked before the song is replaced, and undone from Recent changes).

It has no account and no server of its own. What it sends online, only when you use it (update
checks, genre and tag lookups, your own slskd), is listed under
[Privacy](https://vesper-null.github.io/dubplate/help.html#privacy).

## Building it

You need [Rust](https://rustup.rs):

```
cargo test
cargo build --release   # target/release/dubplate
```

[DEVELOPMENT.md](DEVELOPMENT.md) explains how the code is laid out and how releases are made.

## Credits

- The page's layout is modeled on [puppi3's DJ tools](https://github.com/puppi3-music/puppi3s-dj-tools)
  by DJ Puppi3 (no code is copied from them); its look is Vesper Null's.
- Fonts: Space Grotesk, Inter and IBM Plex Mono, under the SIL Open Font License (texts in
  `assets/fonts` and `docs/fonts`).
- Rekordbox sticks are made with [rbxport](https://github.com/chrisle/rbxport) by Chris Le
  (GPL-2.0-or-later), whose `rbl-*` crates dubplate uses, pinned to v1.11.0. Two of them are
  carried with a fix each (see their `DUBPLATE.md`): `rbl-core` in `vendor/rbl-core`, for sticks
  pulled out mid-export, and `rbl-export` in `vendor/rbl-export`, so songs already on a stick
  aren't copied again; the rest are unchanged. dubplate's analysis code is adapted from rbxport's app.

## License

Copyright (C) 2026 vesper-null. dubplate is free software under the **GNU Affero General Public
License, version 3 or (at your option) any later version**: see [LICENSE](LICENSE). rbxport's
licence and the AGPL let the combined program be distributed under the AGPL-3.0-or-later.
