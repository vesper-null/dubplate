# Changelog

Each version's notes are shown in dubplate's update card before you install it.

## Not released yet

- **Song maps.** dubplate now finds where each song's beat plays and where it stops: its intro,
  its breakdowns, where the drops land and how long its outro gives you to mix out, in bars.
  The song's panel shows it as a strip under the waveform and in words (click a bar to listen
  from there), and the set sheet has a Map column ("in 16 · drop 73 · out 32"). Songs analysed
  before this get their map when you analyse them again (BPM and key stay as they are; about a
  second a song).
- **Memory cues from the song map on rekordbox sticks.** Songs no DJ app has cued get memory
  cues where the beat comes in (green), at each break (blue) and drop (red, the biggest one
  named "Main drop"), and where the beat ends (orange), on the stick's beat grid. On by default;
  Settings → Sticks turns it off. One you move or delete on a deck stays that way.
- **Key at the tempo you'll play it.** In Set, give the tempo you play the set at (or a start
  and end tempo for a set that speeds up), whether key lock is on, and your decks' tempo range.
  Each song's Mix shows how far its tempo moves (red past your decks' range); with key lock off,
  the key it sounds in there, so the key check is right. The set sheet shows the played BPM and
  key. About 6% of tempo is a semitone, which is 7 steps round the Camelot wheel.
- **The set's energy.** A line of each song's energy through the set, above the songs, and on
  the set sheet: the hype your DJ app or puppi3's Track Analyzer gave it, else dubplate's own
  reading (1 calm to 10 all out, fitted to puppi3's hype). The song's panel shows the reading
  too.
- **Spares for each song of a set.** In Set, **Find spares** picks two songs for each song that
  could play in its place when the floor needs something else: each mixes in from the song
  before and out into the song after (at the set's tempo, with a green, amber or grey mark),
  is in the set's genres and has about as much energy, more rather than less. None is in the
  set. ▶ plays the song before mixed into a spare, ⟳ finds others, ✕ takes one out. They're
  kept with the set, printed on the set sheet, and on a rekordbox stick they go in a folder
  "<set> spares" beside its playlist, a playlist for each song ("06 instead of …").
- **The Mix column's coloured dots show again** (green, amber, red, as its tip says).
- **Hear a transition before you play it.** In Set, ▶ mix beside a song's Mix plays the mix
  into it from the song before, as it would go on the decks: a few bars of the song before,
  then this one coming in on its first beat so that the song before's beat ends with the mix,
  the bass swapped halfway, then a few bars of this one. Both are beat-matched at the set's
  tempo with key lock as you set it, on the beat grids a stick would get, and matched in
  loudness. The length comes from the two songs' outro and intro (8, 16 or 32 bars to try).
  A bar above the set shows the two songs as lanes; click it to listen from there.
- **Clipped songs.** The Library has a Clipped count and filter, and the song's panel says how
  often a song's sound is cut off at full scale (a loud master, or a file made louder than it
  can go). For your information: it doesn't make a song Suspect.

- **The guides have dubplate's new look.** The guides website and the guide in the Windows and Mac
  downloads now look like dubplate's page: Night by default, Day with the buttons beside the logo,
  the same fonts and the crescent mark. The one-page guide carries its fonts inside it, so it
  looks the same without the internet.
- **The guides, checked against this version.** What had fallen behind is fixed: rekordbox
  sticks do get cue points (from your DJ apps, and the ones saved on the decks stay), a
  half-time BPM can be fixed (×2), puppi3's Track Analyzer's results and sticks made on a guest
  are in the rekordbox stick guide, the update buttons are in Settings → Updates, a logged-in
  browser can change Settings, and the Docker image has no `latest` before 1.0.0. New: Settings →
  Sticks' deck settings, Your data, terminal use on Windows and the Mac, Mac and Docker in the
  ffmpeg help, and glossary words (cues, Camelot, home and guest, Docker). Each guide's sidebar
  lists all its sections again.
- The page's tips call other-version songs blue, the colour they've had since the new look
  (they said purple).

## 1.0.0-rc.4

- **A Windows installer.** `dubplate-windows-setup.exe` puts dubplate in the Start menu (and on
  the desktop if you like), for you only: it doesn't need an administrator. dubplate still updates
  itself from its page, where it's installed, and Windows Settings → Apps shows the version you
  have and can remove it (your settings, sets and stick backups stay). The program on its own and
  the zip are still there too.
- **puppi3's Track Analyzer's results, read straight in.** When it's on this computer (or its data
  folder is mounted into Docker), dubplate reads what it heard in each song, without changing
  anything of it: its colour and hype fill in where your DJ apps have none, its genres fill in
  songs whose files have none (and genre filters find songs by its genres too), and the song
  panel shows its genres, colour, hype, moods and fitted BPM. Its BPM, fitted to the whole song,
  is used where no DJ app has one and dubplate heard another; your own BPM still comes first, and
  Settings → DJ apps can turn its BPM off. Rekordbox sticks get the same: its colour, its genre
  for songs with none, "Hype NN" in the comment, and a beat grid at its BPM. Only its 2.x
  versions are read; another version is left alone.
- **New tags don't mean a new analysis.** When Lidarr, Picard or another app changes a song's
  tags (or only its date), dubplate now listens to the start of the file instead of analysing it
  all again: the same sound keeps its BPM, key, loudness and stick analysis, with the new tags.
  A song encoded again, or cut shorter, is still analysed again. The Library's analysis line
  counts the songs kept this way.
- **puppi3's Track Analyzer in Docker.** dubplate in Docker no longer offers to install it: the
  download landed inside the container and the install line named a folder the computer doesn't
  have. It now says to install it on the computer itself, and sees it once its data folder is
  mounted into the container (Install → On a home server). It also finds its page through
  Docker's gateway.
- The help pages' spare port is now 8767: 8766 is the Track Analyzer's own page.
- **DJ apps' own files stay out of your library.** rekordbox's sampler sounds, demo tracks and
  recordings, Mixxx's and VirtualDJ's recordings, Serato's `_Serato_` folder, and the mixes and
  loops Traktor lists as its own recordings (wherever it saved them) are no longer read as songs.
  Traktor's own Recordings and Loops lists aren't offered as playlists either.
- **No Track Analyzer 2.0 where it can't start.** On an Intel Mac or a Linux older than Ubuntu
  24.04 (glibc 2.38), Settings → DJ apps links its 1.5 instead of installing 2.0.
- **Long files are analysed one at a time.** An hour-long mix takes about 1.4 GB of memory to
  analyse (a song about 90 MB), so a folder of mixes analysed several at once could fill a
  computer's memory. Files past about 20 minutes now wait for each other; songs still go
  several at a time.
- **A problem report without your name.** Your home folder shows as `~`, and your user name as
  `<you>` where it's a folder elsewhere (a stick at `/media/<you>/…`).

## 1.0.0-rc.3

- **Your data, out of the cache.** Your settings, sets, picks, Recent changes (with its undo
  pictures), the record of what was copied where and the stick backups now live in a data
  folder: `~/.local/share/dubplate` on Linux, `%APPDATA%\dubplate` on Windows,
  `~/Library/Application Support/dubplate` on a Mac. They used to be in dubplate's cache folder
  (`~/.cache/dubplate`, `%LOCALAPPDATA%\dubplate`), which cleanup tools may empty and backups
  usually skip. They move there by themselves the first time this version starts; what can be
  made again (the list of your songs, the analysis, waveforms, converted copies) stays in the
  cache.
- **Settings → Your data: Save everything to a file, and Restore from a file.** One `.json` file
  with all of the above but the stick backups, to keep somewhere safe or to take to another
  computer. Restoring keeps what you had first (`before-restore-<date>.json` in the data
  folder), then restarts dubplate. The file holds your settings with the keys you typed in: keep
  it to yourself.
- **dubplate's own set copies inside your music folder are copies, not new songs.** When you
  copy a set into a folder in your music folder, dubplate knows those files are copies (from its
  record of what it copied where). Library counts each song once and lists the copies under
  **Set copies**; they have their original's BPM and key and are never analysed again; Duplicates
  doesn't show them as duplicates of their original; songs that fit never offer one; and matching
  a list always picks the original. A copy whose original you've since deleted is the song from
  then on.
- **Every Mixxx library on this computer.** dubplate now also finds Mixxx libraries in other
  settings folders beside Mixxx's own (a second Mixxx started with `--settingsPath`, like
  `~/.mixxx-s8`). Settings → DJ apps lists them with their songs and when each was last used, to
  pick one; left to itself, dubplate reads the one used last.
- **Cue points and loops you save on a Pioneer deck stay on the stick.** Updating a rekordbox
  stick used to write your DJ app's cue points over the ones saved on the decks. Now dubplate
  puts the two together, cue by cue: what a deck added or changed stays, what a deck deleted
  stays deleted, and your DJ app's changes go on beside them (where both changed the same hot
  cue, the deck's wins). dubplate keeps a small note of what it wrote in the stick's `.dubplate`
  folder to tell them apart. On a stick made by an older dubplate, cues the DJ app doesn't have
  are kept too. Not tried on a real deck yet.
- **Your note on a song shows on the deck.** The song panel in Library has a **Your note** box
  ("out at the second break"). dubplate keeps it (never in the file), and rekordbox sticks show
  it as the song's comment, before any comment it had.
- **Deck settings on rekordbox sticks.** Settings → Sticks → My decks → **On Pioneer decks**:
  the waveform colour, keys as Camelot (8A) or notes (Am), the overview waveform and where the
  play marker sits, written into every rekordbox stick dubplate updates (left at "As each stick
  has it", a stick's own setting stays). And the MY SETTINGS you save on a deck to a stick:
  dubplate keeps the newest it finds and puts them on the sticks you make next that have none,
  as rekordbox does.
- **Fix a song's BPM.** When dubplate heard a song at half or double its tempo (a 190 BPM song
  at 95), click **×2** or **÷2** under its BPM in the Library's song panel, or type the right one.
  dubplate keeps it (never in the file): the Library, songs that fit and your sets go by it, and
  rekordbox sticks get a beat grid at that tempo from the first downbeat dubplate heard. Songs
  your DJ app has a beat grid for still get the DJ app's on sticks.
- **A faster BPM range.** Settings → Analysis → **BPM range**: 70–180 (rekordbox's, the default),
  90–180, 100–200 or 110–220. Songs faster than the top of the range come out at half, slower
  than the bottom at double. After a change, only the songs it could hear differently are
  analysed again; rekordbox sticks get the new grids the next time you update them.
- **A memory cue on the first downbeat**, if you want it (Settings → Sticks, off unless you turn
  it on): rekordbox sticks give songs that none of your DJ apps has cue points for one memory
  cue on beat 1 of their first bar. One you move or delete on a deck stays that way.
- **dubplate in Docker, for a home server.** Each release also comes as an image,
  `ghcr.io/vesper-null/dubplate:<version>`, with ffmpeg inside. Mount your music at the same
  path as on the server, and pass in the folder where its sticks appear. It runs as your user
  (uid 1000). An update is a new image: its own updater is off. Formatting a stick stays with
  the desktop app. Settings and the tag editor work from the server's own browser, at the port
  published on its `127.0.0.1`.
- **Home and guests: one memory, from anywhere.** One dubplate (the home, usually the one in
  Docker) keeps your sets, picks, notes, BPM fixes, deck settings, Recent changes and shared
  settings; your other computers, paired once with a code the home shows, read and save them
  through it, over your Cloudflare tunnel (Settings → Home and guests, with the steps in the
  guide). Each keeps its own folders, DJ apps, Soulseek and updates. Songs are known by their
  place in the music folder, so a Windows guest's `D:\Music\…` is the home's `~/Music/…`. A
  guest sends the home its Traktor collection whenever it changes. Through the tunnel nothing
  answers but a login until you log in with the home's password (set at the home itself) or the
  guest is paired; logged in, a browser anywhere can change settings, tags and sticks.
- **Sticks anywhere: a guest makes the same sticks as the home.** A rekordbox stick made on a
  guest gets the home's analysis of each song (beat grid, key, waveforms, the DJ apps' cue
  points), so it comes out the same whichever computer made it. Songs are known on a stick by
  their place in the music folder, so a stick made on one computer and updated on the other keeps
  its songs and the decks' cue points, and copies nothing again.
- **Songs a guest doesn't have come from the home.** Away from the music folder, a set's songs
  still show as found ("at the home") and go on sticks: as they are at the home, or as MP3 320s
  made there (Settings → Home and guests). The guest keeps them, up to 20 GB, for the next stick.
- **A guest keeps working when the home can't be reached.** Changes are kept on the guest and
  go to the home when it's back; a set changed on both sides is kept twice, the guest's under a
  name that says so, never merged silently. Sticks are still made from the songs and analyses
  fetched before. A save that crosses a change made on another computer a moment before keeps
  both sides' changes when they're to different things, instead of asking you to do it again.
- **Copy a problem report** (Settings → Updates): the version, your system, your settings and
  the last problems dubplate noted, ready to paste into a message or a GitHub issue. Problems are
  now also kept in `problems.log` in the cache folder, so a report made after a restart or a
  crash still has them. Passwords, keys and the home's address are left out; nothing is sent by
  itself.
- **"Not tried yet"** labels on what hasn't met a real library or deck yet: reading Serato,
  rekordbox, VirtualDJ and Engine DJ libraries, and Engine sticks for Denon, Numark and RANE decks.
- **Installing on a Mac** now goes by the app in `dubplate-macos.zip` and macOS's own
  **Open Anyway** (System Settings → Privacy & Security), no Terminal needed; the Terminal way is
  kept for when that isn't enough. The install guide has a new part, **On a home server**, for
  dubplate in Docker.
- **Privacy** in the help: what stays on each computer, what goes through your home and
  Cloudflare, and what online lookups and Soulseek see.
- **Fixed, from a bug search before 1.0:** a paired guest could ask the home for an audio file
  outside the music folder; wrong passwords (and pairing codes) sent all at once got past the
  limit of five; once its log of problems passed 256 KB, dubplate could stop altogether at the
  next problem; a problem report could show the home's address when a guest couldn't reach it;
  Undo on one computer could use up the undo of a copy made on another (now each change is undone
  where it was made); the home's address is no longer shown to others on the home network.

## 1.0.0-rc.2

Since 1.0.0-rc.1:

- **Fixed: MP3 beat grids and cue points on Engine DJ decks.** On a stick made for Engine DJ
  decks too (Denon, Numark, Rane), an MP3's beat grid, cue points and loops sat 25 to 50 ms late
  on most MP3s. Engine counts an MP3's time from its first sound; the Pioneer decks (and
  rekordbox) also count the MP3's header frame and the silence its encoder put in front. dubplate
  now moves each MP3's grid, cues and loops by what its own header says: 51 ms for most MP3s
  (made with LAME), 25 ms for ones made with ffmpeg, nothing for MP3s without a header or for WAV,
  AIFF and FLAC. These are the amounts measured with click tracks on Denon decks. Beat grids and
  cue points taken from your Engine DJ library are moved the other way for the Pioneer decks. A
  stick is put right the next time you send a set to it; cue points and loops set on the decks
  stay as they are.
- **Fixed: Remove (the songs an undone export left on the stick)** now takes their beat grids
  and waveforms (the analysis files in `PIONEER/USBANLZ`) off as well; they were left behind. A
  file another song on the stick still uses stays.

## 1.0.0-rc.1

**The release candidate for 1.0.** Everything since 1.0.0-beta.1 (there was no beta.2 release):
a set builder with a set sheet to print, each song's waveform and cues in its panel, Edit tags
with Look up online and cover art, a new look by Vesper Null (Night and Day), formatting a stick
from dubplate, Engine DJ sticks that keep what the decks saved, and fixes from three bug searches.
And a new home, with the guides in the download.

- **The waveform in the song panel.** Each song's panel shows its whole waveform, coloured like
  the decks' (lows blue, mids amber, highs white), with your DJ app's hot cues, memory cues and
  loops on it, and a faint line every 8 bars from its beat grid. Click anywhere on it, or on a
  cue in the list under it, to listen from there; a line shows where it's playing. dubplate reads
  the song the first time its panel opens (a second or so) and keeps the picture.
- **Set sheet** (🖨 at the top of Set, or Ctrl+K): the set in order, with each song's BPM, key,
  how it mixes in from the one before and when it starts, to print (only the sheet prints) or
  save as a page of its own. Give the time the set starts for clock times, and tick **Room for
  notes** for a column to write in.
- **Set is a set builder.** Every list you load or paste is a set of its own under **Your sets ▾**
  (open, rename, copy or delete one, or start an empty one), saved as you change it and opened
  again when you come back. Add songs with the **＋ Add a song** box, with **＋ Add to the set** in
  a song's panel (in the Library too) or with the ＋ beside the songs that mix well with it. Drag
  songs into order (or Alt+↑ ↓), take them out with ✕, and undo with Ctrl+Z. A **Mix** column
  shows how each song comes in from the one before (tempo and key: green, amber or red), and
  **Starts** shows when each one begins, with the set's length at the top.
- **The song panel in Set:** click a song for the same panel as in the Library, docked beside the
  list if you like. ‹ › go through the set, and **Between this and the next song** lists songs
  that fit both.
- **Ctrl+K** opens with only the tabs; your sets, things to do and what's waiting for you come up
  as you type.
- **Your sets in Mixxx.** The sets you build in Set (newest first) and every set you copy to a
  folder or put on a stick go into one list file that Mixxx shows in its sidebar: right-click **iTunes** → **Choose Library…** and pick the
  file shown in Settings → DJ apps → Mixxx (once). The playlists use your own files, so Mixxx
  plays them with the cues and beat grids it already has. Nothing is written into Mixxx.
- **Played:** how often Traktor and Mixxx played each song, as a Library column (sortable), in
  the song panel, and as two filters: **Played** and **Not played in 3 months**.
- **Playing in Mixxx now:** while you play in Mixxx, Set shows what's been played so far, with
  times, to **copy as a tracklist** (times from the start, for Mixcloud) or **open as a Set**. It
  stays there for 12 hours after the last song.
- **A new look, by Vesper Null.** Night (dark) is the new default, with **Day** (light) and
  **Automatic** (follows your computer) under View and in Settings → Display. Inter for text,
  Space Grotesk for headings and IBM Plex Mono for numbers (BPM, keys, loudness, lengths, file
  sizes, in the library and the song panel); the fonts come with dubplate, so nothing is
  fetched from the internet. Square corners, quieter colours, and the playing button lights up.
- **App icons:** the Vesper Null crescent on a dark tile, for the Windows program and the Mac
  app (and the browser tab). The crescent also marks the top bar and the empty screens (no
  sticks, nothing searched on Soulseek, nothing written yet), and Settings → Updates says who
  made dubplate, beside its version.
- **Cover art.** Look up online shows each MusicBrainz release's cover from the Cover Art
  Archive, with **Use this cover** (ticked for songs that have none, so a song's own cover is
  only replaced when you tick it). In Edit tags, **Use a picture file…** puts a JPEG or PNG on
  one song or on every song in the editor, and **Remove** takes the cover out. Covers are saved
  at up to 1200 px; only the front cover is replaced (a back cover or artist photo stays),
  through the same checked writer, with Undo in Recent changes putting the old cover back.
  dubplate fetches the covers itself, naming only dubplate and its version.
- **Shrink cover art for older decks**, when making a plain set folder on a stick (on unless
  you untick it): each song's cover goes on the stick as one plain JPEG of at most 500 × 500
  px, which older decks show without stalling. Only the copy on the stick changes; your songs
  keep their art.
- **Look up online, in Edit tags.** dubplate finds the songs on MusicBrainz and shows, for
  each, the release it's on beside what the song says (old → new); you tick the fields to take
  and pick another release from the list when the first isn't the one. With a free AcoustID key
  (Settings → **Look up**, which says how to get one) songs are recognised by their sound;
  without one, by their artist and title (or their file name). When MusicBrainz knows nothing,
  Discogs is asked, with the token saved under Genres. Up to 200 songs at a time, about two
  seconds each. **Genre is only taken when you tick it** (puppi3's analyzer and your DJ apps
  write it), comments are never touched, and a title that only adds its mix name ("(Extended
  Mix)") is kept. Writing goes through the same checked writer as Edit tags, with Undo in
  Recent changes. Only artist, title and length are sent (with AcoustID, a fingerprint of the
  first two minutes).
- Requests to MusicBrainz, Discogs and the other music sites now say only "dubplate" and its
  version.
- **puppi3's Track Analyzer, recommended in Settings → DJ apps.** It hears each song's genre,
  mood, colour and hype and writes them where dubplate picks them up. Settings shows whether
  it's on this computer (with a link to its page while it runs), or installs it in one click:
  the newest version for your computer is downloaded into Downloads, checked against GitHub's
  SHA-256 of the file, and its installer opened (Windows: its setup; Mac: its disk image;
  Linux: the one line to run, as installing a .deb needs your password).
- **Edit tags.** A song's panel has **Edit tags…**: title, artist, album, album artist, genre,
  year, track, comment and label, written into the file. With a filter on, the Library has
  **Edit tags of these N songs…** (up to 1,000): fields the songs share are filled in, and only
  the ones you change are written, the same on every song. MP3, FLAC, M4A, WAV and AIFF.
  Everything else in the file stays as it was: BPM, key, cue points, beat grids, ratings, cover
  art, MusicBrainz ids, and Serato's, Traktor's and puppi3's data. dubplate writes the change
  beside the song and only puts it in the song's place once reading it back shows the sound and
  every other part of the tags unchanged; an MP3's tag keeps its version (2.3 stays 2.3). Undo
  is in Recent changes. The song's analysis is kept (its sound didn't change). DJ apps show the
  new tags once they read the file again.
- **Format a stick as FAT32 (MBR) from dubplate.** When a stick is in a format one of your decks
  won't read, the warning in Sticks has **Format this stick as FAT32 (MBR)…**: the format every
  deck reads, old Pioneer ones too, and every computer. It shows the stick's name, size and
  what's on it; you choose its new name and type *confirm*. Only a drive plugged in by USB, and
  never one with your music folders, dubplate or the computer's system on it. Linux formats it
  through the system's disk service (no password), a Mac with diskutil; on Windows dubplate
  writes the FAT32 itself after asking for permission, so sticks over 32 GB work too.
- **The top stays put, the list scrolls.** On Set, the Library and Duplicates the tab's name,
  counts, filters and column names stay under the top bar; only the list moves, and each column
  scrolls on its own. The page itself no longer scrolls there (in a window at least 981 by 560
  pixels).
- **Set: one band, one line a song.** The list's name, a slim step line (List › Found › Where
  to), Prefer and the counts as filters (the ones at 0 left out) replace the step cards, the four
  tiles and the All / Needs a look chips. The other versions you own sit behind a small **+N** at
  the end of the song's line, so about twice as many songs fit. Where to keeps its Copy button
  in view at the panel's foot; its explanations moved behind the ?.
- **Library: the list comes first.** The big tiles, the analysis card and the genres card became
  one slim line: songs · never analysed [Analyse] · differ from your DJ app · suspect · can't be
  read, each one a filter. The right-hand column (BPM chart, Camelot wheel, folders, genres
  online) is behind **Overview**, shown in place of the list, so the list gets the full width.
  **+ Save this view** sits beside the search box.
- **1 step left.** With one set-up step to go, "What to do next" folds into a chip in the top bar,
  which opens it.
- **Check again** is the one name for reading things again, on every tab.
- **The song panel docks from 1200 pixels wide** beside the Library (1440 beside the other tabs).
  A song with no artist no longer shows a stray "·" before its album.
- Fixed: small buttons (+ Save this view, Skip, Hide, Analyse it again) were drawn squashed flat.
- **Sticks: a playlist opens to its songs.** Click one to see its songs in the stick's order,
  with **Open as a Set** and **Copy tracklist**. The space bar says how much is used and free,
  and the backups card says "Backups of this stick's library" once.
- **Duplicates is a table:** one line per song (its name, how many copies, the best copy's
  format, the space the extra copies take), sorted by that space or by name or copies. Click a
  line to see its copies, their paths cut down to the part that differs. Filters for songs with
  a lower-quality copy, the same file saved twice, and copies in each of your other music
  folders (like Soulseek Downloads), and a search box, all staying at the top with the counts.
  Still report only: nothing is moved or deleted.
- **Settings shows one section at a time.** The list on the left picks it, with a line under
  each name saying how it's set. **Save settings** shows only once something is changed, at the
  foot of the window, with where ("Not saved yet: Soulseek").
- **The Soulseek tab and the top bar agree.** A new window's Soulseek tab lists the songs
  dubplate is looking for for another window (or for a list open before), with how far each
  search is. The top bar now counts only the songs still waiting or being searched, including
  the one slskd is still busy with after **Stop**.
- Fixed: Duplicates took a folder named like your music folder ("Music2" beside "Music") for the
  music folder itself, when choosing which copy to keep first.

- **Check before writing, and Undo.** Copying to a folder or putting a set on a stick first
  shows a table of every song and what happens to it (copy, convert for older decks, already
  there). Untick any to leave them out; nothing is written before you say. Afterwards **Undo**
  takes back that one write: a copy's songs and playlist file go again (a file changed since
  stays), a stick's library goes back to the backup made just before, and your list's ticks
  come back as they were. **Recent changes** (View menu, Ctrl+K, the job bar) lists every write.
- **Old stick backups are no longer deleted on their own.** Past ten, Sticks offers **Tidy up
  old backups…**: choose how many to keep and see what each choice deletes first.
- **Library tiles say more.** Each has a small chart and a plain line under it, and "to go" is
  split into songs never analysed and those that need a refresh (each one a filter). Your
  library's keys show round a Camelot wheel.
- **Simple view folds** the rarely used cards (genres online, songs that fit, what the decks
  played) under **Details**. **Settings** are folded sections, each with a one-line summary.
- **The keyboard:** `/` finds, ↑ ↓ go through the Library with the song panel open, Space plays
  or stops it, Esc closes. In a list, Shift-click ticks a run and Ctrl-click (⌘) only that song.
- **The Library remembers** its grouping, filters and sort, and the browser's Back button steps
  back through them and closes the song panel. **Cover art** shows in the song panel (View menu).

- **A song already on a rekordbox stick is never copied onto it again.** Before, dubplate only
  knew the songs of the stick's last set: one from an earlier set went on a second time (a
  "-3" copy, two entries in the decks' library, cue points on only one). Each song now keeps an
  id on the stick. Sticks made before this keep their songs from the last set; one from an
  older set that is sent again goes on once more, and is known from then on.
- **Engine DJ sticks keep what the decks saved.** Cue points and loops set on Denon, Numark or
  RANE decks now stay when dubplate writes the stick again, and each song keeps its place in the
  stick's Engine library. When a song's cues changed both on the decks and in rekordbox since,
  the decks' win; the report says how many songs kept theirs.

**Your choices stick.** Songs no longer go back to yellow after a Soulseek download or when the
list is loaded again. Songs you untick in a set (or tick, among those your DJ app already has)
stay as you left them when dubplate checks the folder again, after a copy or an Undo. Undo and
tidying up stick backups work only on the computer dubplate runs on, as restoring a stick does.

- **A new way round the page.** The top bar has **Search or do** (Ctrl+K, ⌘K on a Mac): songs,
  tabs, saved views, what's waiting for you and anything the page can do, from the keyboard.
  Under it, one bar shows everything running (reading the library, analysis, genres, copies,
  sticks, Soulseek), with Stop where it can stop. **View** switches Simple or Full, compact
  rows, the theme and how keys show (Camelot, Open Key or by name).
- **What to do next.** Until dubplate is set up, Set and Library show the steps left: your
  music folder, the analysis, Soulseek and your decks (the last two can be skipped).
- **The Library is grouped.** By artist to start (artists with one song fold into one row),
  album, genre or folder, or every song. Type filters in the search box (`bpm:150-160 key:9A~
  genre:metal format:flac`), each shown as a chip with ✕, and save a search as a view. The list
  scrolls on its own, one line a song.
- **A song panel.** Click a song and its panel opens on the right: ‹ › to go through the list,
  what needs a look, songs that mix well with it round a Camelot wheel (click a key to list
  them), its other versions and where dubplate copied it. From 1440 pixels wide it can be
  docked beside the page, at a width you drag.
- **Set in three steps:** your list, what was found, where to. One **Where to** panel does a
  USB stick, a folder or a playlist file (new: a playlist naming the songs where they are in
  your library, nothing copied). **Sticks** shows what's on your sticks; **Put a set on it…**
  opens Where to with that stick.
- **dubplate remembers which file is which song.** A suggestion you click, another version
  you pick from the menu, or **That's the one** on a best guess is kept: when the library is
  read again, when you load the list again, in other lists with the same song, and in the
  terminal. **Forget my choice** goes back to dubplate's own match.
- **A Soulseek download becomes its song's file.** The first file that finishes for a song is
  used for it, even when its name or tags are a mess (say "PSY-TRANCE ◉ Eminem - Without Me").
  This works whether or not downloads are moved into your music folder.
- **↻ Look again** in Set reads your library folders again and looks for the whole list once
  more, so you don't have to go to the Library view for that.
- **Songs that fit go by genre too.** Suggestions have to share a genre with the set, so a
  psytrance set no longer gets gothic rock. Genres that tell songs apart count the most
  (Psytrance, Goa Trance), and ones on a big part of your library ("Electronic", "Pop") don't
  count at all. The set's genres are shown above the suggestions, and beside each song the
  ones it shares. Sets without genres get suggestions as before.
- **Every genre a song has.** Files that keep each genre in a field of its own (GENRE=Electronic,
  GENRE=Psytrance) were read as their first genre only. Now all of them are used, in the
  Library view and on rekordbox sticks too. Click **Analyse** once in the Library view to
  read your songs' genres again: a quick pass over the tags, not a new analysis.
- **Genres online, if you want them.** Turn on MusicBrainz (no account), Discogs (your own
  token) or Last.fm (your own API key) in **Settings → Genres**, then click **Check genres**
  in the Library view for the songs shown or the whole library. Genres are looked up per
  artist and album, kept by dubplate, and never written into your files.
  - **Genre differs** lists songs whose own genre has nothing in common with what was found.
  - **Songs that fit** uses them too: a song tagged only "Psychedelic" fits a psytrance set
    when that's what was found for it.
- **Songs you don't have.** Turn it on in **Settings → Genres**, then click **Find songs you
  don't have** under Songs that fit in Set: songs by the artists ListenBrainz listeners play
  next to the set's artists (no account needed), and Last.fm's similar songs when that finds
  few (with your key). Only songs in the set's main genres that your library doesn't have, at
  most two per artist. **🔎 Find on Soulseek** adds one to your set and looks for it.
- **Names that mean the same genre count as one**: "Psy-Trance", "Psychedelic Trance" and
  "Psytrance"; "Goa" and "Goa Trance"; "DnB" and "Drum & Bass".
- **Look a song up**: its details have links that search Beatport, Bandcamp, Discogs, Rate
  Your Music and Chosic for it.
- **Traktor and rekordbox playlists work on another computer.** When dubplate runs on one
  computer (say a music server) and Traktor on another, Traktor imported dubplate's playlists
  empty: they named the songs by paths only the first computer has. Now songs in your Traktor
  collection are named the way Traktor names them, so they also keep their beat grids and cue
  points (a set copied outside your music folder for Traktor on the same computer, like a stick
  for another laptop, still names its copies). For the rest, say where the DJ computer finds your music folder in **Settings → DJ
  apps → On the DJ computer, your music folder is at** (for example `D:\` when the shared
  folder is mapped as drive D:). Songs copied outside your music folder can't be named that
  way: the copy report says so. `.m3u8` playlists already worked
  everywhere: they name songs relative to themselves.
- **A playlist file lists the whole set, also songs copied before.** Songs already copied to
  the folder on an earlier run go into the playlist where they are, without being copied
  again, and when nothing is new **Make the playlist** just writes it. Before, the playlist
  held only the songs copied that time. Same for `dubplate copy --playlist`.
- **Mixxx gets everything Traktor gets.**
  - **Playlist files for Mixxx**: pick **for Mixxx (.m3u8)** next to **Also make a playlist
    file** (or `--playlist=mixxx`). The songs your Mixxx library has are listed the way Mixxx
    names them, so they come with their beat grids and cue points. In Mixxx, right-click
    Playlists → Import Playlist; the playlist is named after the file. This also works when
    Mixxx runs on another computer (**Settings → DJ apps**).
  - **Mixxx's colours on rekordbox sticks**: hot cues keep their colour (the nearest one the
    decks show), and track colours become the nearest of Traktor's seven, in the Library view
    too. Before, both were dropped.
  - **Mixxx and Traktor playlists in the terminal**: `dubplate copy mixxx E:\ --rekordbox
    --from-playlist "Crates / Psy"` takes a playlist or crate straight from Mixxx (`traktor`
    does the same with your Traktor collection), like **From Mixxx…** in Set.
  - **.pls playlists** (one of Mixxx's export formats) can be loaded as a list.
- **Serato too.** dubplate reads your Serato library, never changing it or your songs.
  - **From Serato…** in Set loads a crate (subcrates too), as does `serato` in the terminal:
    `dubplate copy serato E:\ --rekordbox --from-playlist "Crates / Techno / Peak"`.
  - **Rekordbox sticks get Serato's prep**: its beat grid, key, hot cues (as A–H, with their
    names and colours), saved loops and track colour, read from the songs' own tags, where
    Serato keeps them. A grid that changes tempo is left to dubplate's own analysis.
  - The Serato library in your Music folder and the one on each drive are all found by
    themselves. **Settings → DJ apps** can choose one or switch Serato off, and says whose
    grids and cues win when more than one app knows a song. Terminal: `--skip-serato`.
- **rekordbox too (6 and 7).** dubplate reads a copy of rekordbox's library, so rekordbox can
  stay open and its own files are never changed.
  - **From rekordbox…** in Set loads a playlist (playlists in folders, and the History), as does
    `rekordbox` in the terminal: `dubplate copy rekordbox E:\ --rekordbox --from-playlist "Gigs / Friday"`.
  - **Rekordbox sticks get rekordbox's prep**: its beat grid, key, hot cues (A–H and on, with
    their names and colours), memory cues, loops, rating and track colour.
  - **A rekordbox XML works too** (rekordbox: File → Export Collection in xml format), for older
    rekordbox and for DJUCED, Cross DJ or Lexicon, which export the same: drop it on Set as a
    list, or choose it in **Settings → DJ apps** as the library.
  - **rekordbox playlist files** made in dubplate name the songs rekordbox already has the way
    its library does, so importing one brings in those songs with their grids and cues instead
    of new copies. Terminal: `--skip-rekordbox`.
- **And VirtualDJ.** dubplate reads VirtualDJ's database and lists and never writes to them, so
  VirtualDJ can stay open.
  - **From VirtualDJ…** in Set loads a list (lists in folders, and the History), as does
    `virtualdj` in the terminal: `dubplate copy virtualdj E:\ --rekordbox --from-playlist "Gigs / Friday"`.
    The playlists and virtual folders of VirtualDJ 2023 and older are read too, and a
    `.vdjfolder` file can be dropped on Set as a list.
  - **Rekordbox sticks get VirtualDJ's prep**: its beat grid (the fluid grids of VirtualDJ
    2026 too), key, hot cues with their names and colours, cue points, saved loops, rating and
    track colour.
  - VirtualDJ's home folder and the VirtualDJ folder on each drive are found by themselves;
    **Settings → DJ apps** can choose the home folder or switch VirtualDJ off.
  - **VirtualDJ playlist files** (`.vdjfolder`): put one in VirtualDJ's MyLists folder and it
    shows in Lists, naming the songs VirtualDJ already has the way its database does.
    Terminal: `--playlist=virtualdj`, `--skip-virtualdj`.
- **And Engine DJ** (2.0 and later, Engine DJ 4 included). dubplate reads a copy of Engine DJ's
  library and never writes to it, so Engine DJ can stay open.
  - **From Engine DJ…** in Set loads a playlist (playlists in playlists show as
    *Gigs / Friday*), as does `engine` in the terminal:
    `dubplate copy engine E:\ --rekordbox --from-playlist "Gigs / Friday"`.
  - **Rekordbox sticks get Engine DJ's prep**: its beat grid, key, hot cues with their names
    and colours, the cue point, saved loops and rating.
  - The Engine Library in Music and the one on each drive prepared for the players are found by
    themselves (a drive's playlists are named after it); **Settings → DJ apps** can choose the
    library or switch Engine DJ off. Terminal: `--skip-engine`.
- **Sticks for Denon, Numark and RANE decks too.** A rekordbox stick can also get an Engine DJ
  library, beside the rekordbox one and pointing at the same song files, so one stick plays on
  Pioneer and Engine DJ decks with the same playlists, beat grids, keys, hot cues, loops and
  waveforms. Choose **Also for Denon, Numark and RANE decks** on the stick and the Engine DJ
  version the decks run (2.0 to 4.2). Once a stick has one, every playlist put on it after goes
  into both, and Restore puts both back. dubplate never changes an Engine DJ library it didn't
  make, and doesn't read its own as yours. Written the way libdjinterop (Mixxx's Engine DJ
  export) writes it, byte for byte, for each of the eight versions. Terminal:
  `--rekordbox --engine=4.1`.
- **A folder for each set, made in dubplate.** **Browse…** in Set has **＋ New folder** (named
  after your list; change it if you like) and **✎ Rename this folder**, so there's no need to
  open Explorer or Finder first. What dubplate remembers about a folder (songs already copied
  there) follows it when it's renamed. Nothing is ever deleted, a name that's taken is refused,
  and dubplate won't rename your library folders or anything in them.
- **USB sticks are made in Sticks.** Set's panel is now **Copy to a folder**, with a line to
  **Sticks** for the decks. There, **Add to this stick** goes in three steps: what (the set from
  Set, or a folder), how (a rekordbox playlist or a plain set folder), then the name and **Make**.
  The stick gets every ticked song, and also the ones unticked only because they're already in
  your folder or DJ app: a stick has its own memory. A plain stick says how many of the set's
  songs it has already, and leaves those out. Traktor, Mixxx, Serato and rekordbox playlists still open in
  Set to check first, and Set then offers **Put it on ‹stick› →**. The Sticks page shows the
  stick once (its folder and free space are under **On the stick**), and the ? tips sit beside
  their labels. A stick or rekordbox stick you had chosen in Set before is now the folder there.
- **Tidier views.** In Set, **Prefer** (FLAC or MP3) sits just above the songs, **#** is each
  song's place in the list (the number a numbered file gets), **Songs that fit this set** has
  its own card, and in a narrow window a bar at the bottom shows what's ticked, with **Copy…** to
  jump to the panel. The Library's analysis and genres lines take less room, so the songs come up
  sooner, and long genres end in "…". Soulseek shows its counts once something has been
  searched, and Duplicates shows it's working while it compares.
- **Suspect files are caught: fake FLACs and low bitrates.** The analysis now also measures where
  a song's sound stops. An MP3 or AAC encoder cuts the highs off sharply (about 16 kHz at 128k,
  18.6 at 192k), and turning the file into a FLAC later doesn't bring them back. A song whose
  sound stops that early is **suspect**, with the reason ("a FLAC, but the sound stops at
  16.7 kHz, like a 128k MP3"), and so is a lossy file below 160k. Library has a **Highs** column,
  a **suspect** tile and filter, and the reason in a song's details. After a Soulseek download,
  dubplate analyses the file at once: if it's suspect, Set says so under the song and offers the
  next file found, which becomes the song's file when it comes. Before a stick is made, Sticks
  lists the suspect songs going on it (and can analyse the ones that weren't yet). It says
  "suspect", never "fake": a few masters are cut that low on purpose. Songs analysed before are
  only decoded again to measure this (no new BPM or key), about 0.2 s a song.
- **What you played, from the stick.** After a gig, **Sticks** shows what the decks played from a
  rekordbox stick (the history Pioneer decks write on it), session by session: copy it as a
  tracklist for Mixcloud, 1001Tracklists or your notes, save it as a playlist of the songs in your
  library (.m3u8 for Mixxx, Traktor .nml or rekordbox XML), or open it as a Set.
- **Buy links next to Find on Soulseek.** A missing song in Set (and another version or a best
  guess) has links that search Bandcamp, Beatport, Juno and Qobuz for it, with or without
  Soulseek. They're plain search links: no account, and dubplate asks these shops nothing.
  Choose which shops in **Settings → Buy links**; a song's details in Library and the songs you
  don't have use the same ones.
- **A stick your decks can't read is caught before the gig.** Tick your decks in **Settings →
  Sticks → My decks** (Pioneer models, and Denon, Numark or RANE decks). When a stick is in a
  format one of them won't read, Sticks says so before anything is written ("This stick is
  exFAT, and your XDJ-1000 won't read it: format it FAT32 with an MBR partition map"), the
  stick is marked ⚠ in the list, and the command line says it too. It knows exFAT (only the
  CDJ-3000 generation of Pioneer decks reads it), GPT partition maps (big drives formatted on a
  Mac or by Windows; Pioneer decks want MBR) and NTFS, APFS or ext4. With no decks ticked it
  says which decks won't read the stick. **On the stick** shows its format, like FAT32 (MBR).
  The decks also set what a rekordbox stick converts: FLAC stays FLAC when every one of them
  plays it, else it becomes AIFF, and choosing "Leave them as they are" for an XDJ-1000 says
  it won't play them. Denon, Numark or RANE decks turn on the stick's Engine DJ library.
- **MP3 cue points and beat grids land on the beat.** About one MP3 in four starts with a frame
  of encoder notes that rekordbox and the decks count as time and the DJ apps don't, or the
  other way round, so Traktor's, Mixxx's and Serato's grids and cues went onto sticks 26 ms off
  the beat (a flam on every kick, sync pulling against the grid). Each MP3's start is read and
  its times moved by that frame where needed; the stick report says how many. Measured on a
  Mixxx library of 747 MP3s against the stick's own analysis, and on sticks read back. VirtualDJ
  and Engine DJ haven't been measured, so their times go on as they are.
- **Pasted tracklists just work.** Lines copied from 1001tracklists, Mixcloud or a YouTube
  description lose their track numbers, times and record labels before dubplate looks for them,
  so `01. [00:00] Bicep - Glue [Ninja Tune]` and `Kerri Chandler - Rain [MADHOUSE] 0:52:10`
  find their songs. Labels in round brackets go only on lines that look like a tracklist's, and
  versions stay (`(Four Tet Remix)`, `[Extended Mix]`); names like 808 State keep their number.
  Songs nobody has named (`ID - ID`, `Bicep - ID`) are left out instead of counted as missing.
- **The stick engine is rbxport 1.11.0**: the current OneLibrary database version, the right
  type for MP4 and M4A files, playlists kept in order, Windows drive names, cue colours on every
  slot, and the audio kept when a song whose file moved is used again.
- **How many songs are left.** While dubplate makes a stick, the bar says how many songs are
  done and how many are left in every stage (`12 of 40 songs · 28 left`), with the song it's
  working on. Converting songs for older decks counted milliseconds of one song instead of
  songs, so the bar started again with every song; it counts songs now (in the terminal too).
- **Beat grids line up on songs converted to MP3.** On a rekordbox stick with **MP3 320 kbps**
  chosen, a converted song's beat grid, cue points and waveform were 51 ms early: they came
  from the original file, and an MP3 plays a little later than the file it was made from. Each
  converted song is now analysed as it is on the stick, and the cue points and grids from your
  DJ app move with it. Rarer, the other way: an MP3 the decks can't play (22, 24 or 32 kHz)
  converted to AIFF or WAV was 50 ms late. Make the playlist again to correct a stick made
  before. Songs are now converted while they're analysed, and the stick gets that same file.
- **Fixed, from a bug search:** a playlist with an accented name in the wrong place (`Ünïcödé
  Ärtist/song.flac`) no longer fails to load; a tracklist line ending in `(Acoustic)`,
  `(Unplugged)`, `(Sped Up)` and the like finds that version when you have it, instead of the
  plain one (the brackets were taken for a record label); a linked folder inside your music
  can't be used to play or copy a file from outside it; and a damaged beat grid or sample rate
  in a DJ app's collection is left out (the stick's own analysis is used) instead of hanging or
  crashing.
- **Fixed, from a second bug search (sticks and Engine DJ):** a stick whose rekordbox library
  is in a hidden `.PIONEER` folder shows its playlists in the Sticks view and gets its Engine DJ
  library (it said it couldn't read the library). Before the stick's Engine DJ library is made
  again, the one there is copied to your computer when it changed since dubplate made it (the
  decks save cue points, loops and what was played in it), and the report says where; a stick pulled out while that
  library was being written no longer counts it as someone else's. What was played on older
  Pioneer decks (written in `export.pdb` only) names the right songs. A song converted for the
  decks on another computer isn't converted again as `x (2).aiff`; two edits of a song (clean
  and explicit) of the same size are both copied; a long playlist name cut down no longer ends
  the stick's folder name in a space or dot; two playlist folders in the same place keep their
  playlists apart; a damaged playlist tree or beat grid can't hang the Engine DJ library or
  run its grid off the end; and the missing-songs and duplicates CSV files can't be run as
  spreadsheet formulas (a cell starting `=`, `+`, `-` or `@` is written as text).
- **Fixed, from a third bug search (Edit tags and formatting sticks),** tested by writing and
  undoing every field on copies of a 28,000-song library, checked by a second tag reader: a
  FLAC's track number written as `7/12` or `07` can be changed (every FLAC was refused); Undo
  puts a song back byte for byte (a date with a time, an old-style year, iTunes' comments, a song
  with no tags and a tag with no room to spare came back slightly different), and no longer
  refuses a song where an empty field hid a second one; clearing every field and the cover and
  then Undo puts each one back where it sat (an ID3 2.4 tag left empty was dropped, and Undo then
  made a 2.3 one); Undo brings back every value of a field that held several (an ID3 2.3 artist
  list, an M4A's labels and genres), where it kept only the first or joined them; a comment of
  several lines keeps its lines (the editor showed it on one line, and saving any field wrote it
  back that way: 181 of the 28,000 songs had one); a value with a hidden control character in it
  is refused instead of being written; an M4A keeps its tags in their order (its gapless info
  could move after the cover, and Mixxx then started the song about 60 ms off) and takes a track
  number as `7` or `7/12`; a shortcut to a song stays a shortcut; a song with two tags in a row,
  or a tag with parts dubplate can't read (a damaged frame, a WAV whose size is wrong), is left
  as it is with a message instead of losing what came after; a song that trips up the reader
  part-way through many no longer loses the Recent changes entry for those already written; the
  decks' copy takes the front cover, not the first picture; and an update waits for tag changes
  and formatting to finish before restarting. **Formatting** checks it's still the stick it
  showed (its volumes' serial numbers too, not only its size), won't format a drive holding a
  folder your library is read from, and on Linux makes a stick under 512 MB FAT32 too (it came
  out FAT16; this needs udisks 2.10 or newer: Ubuntu 24.04, Debian 13, Fedora 39 and later), no
  longer stops half-way when the new name starts with `-`, and a bug part-way through no longer
  blocks formatting until dubplate is restarted.
- **Edit tags: a FLAC's year and album artist** are changed, or cleared, under every name the
  song keeps them under (DATE and YEAR, ALBUMARTIST and ALBUM ARTIST), so a DJ app reading the
  other name doesn't keep showing the old one; YEAR gets the year only, as taggers write it. A
  label is changed only where dubplate reads it: PUBLISHER and ORGANIZATION often name the music
  publisher or a rights society (ASCAP) instead, so they're left alone, and clearing a label
  that's also kept under one of them says so (it failed with "didn't read back as written").
- **Edit tags: an MP3 with an old-format tag (ID3 2.2)** can be changed now (it was refused):
  the tag is brought up to 2.3 with everything in it, checked by a second tag reader, and Undo
  puts the old one back byte for byte.
- **A new home: [github.com/vesper-null/dubplate](https://github.com/vesper-null/dubplate).**
  Updates come from there now. Copies from before this one asked the old home, which is gone:
  download this version once by hand, and it updates itself from then on (your settings are kept).
  The guides are online again at [vesper-null.github.io/dubplate](https://vesper-null.github.io/dubplate/).
- **The guides come with the program.** The Windows and Mac downloads are now a zip with the
  program and `dubplate-guide.html`, all the guides in one page that opens without the internet
  (it's also in each release on its own). On a Mac the zip holds **dubplate.app**: drag it into
  Applications and double-click it.
- **Fixed: a FAT32 stick pulled out right after "done" (Linux)** came back with an empty
  library and empty songs: Linux writes a renamed file's size to the stick up to 30 seconds
  later. dubplate now waits until everything is on the stick before it says done (exports,
  restores, USB copies), and says so if the stick went away before that.
- **Fixed: a FAT32 stick pulled out while a rekordbox export was being finished (Linux)** came
  back broken: read-only, with empty songs, or with a library that couldn't be read. Every file
  and folder moved into place on the stick is now written out straight away, so the stick keeps
  its library from before and running the export again finishes it. In the rare case it can't,
  **Restore anyway** puts the stick back.
- **Sticks that were pulled out, are full or are write-protected:** what went wrong is said in
  plain words (pulled out, read-only, full, a library that can't be read) instead of system
  error numbers and rbxport's terms. A write-protected or read-only stick is flagged in its
  panel and refused before anything starts; a set clearly too big for the stick is refused
  before its songs are analysed; a USB copy to a stick that isn't plugged in says so instead of
  failing song by song. A stick whose cut-off export can't be finished or undone can be put
  back to a backup with **Restore anyway**, and after a restore the songs the undone export
  left on the stick, in no playlist, are listed with a button to remove them. Restore errors
  are shown again (they were cleared the moment they appeared).

## 1.0.0-beta.1

**Beta: everything planned for 1.0.** A new layout, sticks you can manage on their own, BPM,
key and loudness for your whole library, Mixxx, duplicates, and Soulseek searches that no
longer trip over each other. (There was no alpha.4: it all comes together here.)

- **A new layout.** A bar across the top with one view per job: **Set** (your list),
  **Library**, **Sticks**, **Soulseek** and **Settings**. Each view keeps its place while
  you're in another.
- **Where the set goes sits beside the list.** Choosing a folder, a plain USB stick or a
  rekordbox stick no longer changes the list: songs already there are marked "already there"
  and left unticked, and **Hide songs already there** hides them if you like.
- **Sticks view.** Shows what's on each stick plugged in (its rekordbox playlists, read from
  the stick itself, or its set folders), its backups with Restore, and puts **a whole folder**
  on a stick as a rekordbox playlist or a plain set, no list needed.
- **From Traktor…** in Set loads a playlist straight from your Traktor collection.
- **Soulseek view.** Every search and download for the set in one place, with a count in the
  top bar.
- **BPM, key and loudness for your whole library.** The Library view analyses every song (or one
  folder) with the same analysis rekordbox sticks get, plus a loudness meter (EBU R128): a
  table you can search, sort and filter by BPM and Camelot key, a drawer for each song with
  Traktor's values next to dubplate's, and charts of your library's BPMs and keys. Only the
  results are kept (a few hundred bytes a song); it can be paused, and **Settings → Analysis**
  can analyse new songs by themselves (off unless you turn it on).
- **Mixxx.** dubplate reads your Mixxx library (never changing it): **From Mixxx…** in Set
  loads a playlist, crate or history session, and rekordbox sticks get Mixxx's beat grid, key
  and cue points (hot cues as A–H, with their names) for songs Mixxx knows, as they do
  Traktor's. **Settings → DJ apps** finds it by itself, and says which app wins when both
  know a song. Terminal: `--skip-mixxx`.
- **Duplicates.** A new view lists songs saved more than once, found by their audio (an audio
  fingerprint the analysis takes), not their names: the same song as FLAC and MP3, from two
  releases, or downloaded twice, with the best copy marked and how much room the others take.
  Instrumental, acoustic, live and remix versions aren't counted as copies. It only reports:
  nothing is moved or deleted. **Save as CSV** keeps the list.
- **Songs that fit.** Next to your set: songs from your library at a close BPM, in keys next to
  the set's on the Camelot wheel and about as loud, with **+ Add**. In the Library, "Songs that
  fit after this one" does the same for one song. Found songs in Set show their BPM and key.

- **Songs are searched on Soulseek one at a time, in list order.** slskd takes one search at
  a time and turned the rest down ("slskd answered 429: Only one concurrent operation is
  permitted"). Now the next search starts only once slskd has answered the last, even across
  several clicks, and each waiting song shows its place in line.
- **When slskd is busy, dubplate waits and tries again** (for up to a minute), for searches
  and downloads, instead of giving up. The song says so while it waits.
- Searching a song again while it's still waiting replaces the waiting search.
- **Several files for one song.** Under a song found on Soulseek, **All N files ▾** shows every
  file found: tick as many as you like for **⬇ Download N files**, or press **⬇** on one file to
  download it straight away. **None of these is right** greys them out so nothing is
  downloaded, and **Search with other words…** searches again with your own words.
- **Downloads can go into your music folder** (Settings → Soulseek, off unless you turn it
  on): a finished download dubplate asked for is moved from slskd's folder into a folder inside
  your main music folder (**Singles** unless you name another), named "Artist - Title" from
  its tags. Nothing is overwritten, and files dubplate didn't ask for are left alone.
- **Browse the Library** by artist, album, genre, folder, key or colour, with counts, in a
  column on the left; search, BPM, key and hype still apply. The analysis also reads each
  song's genre and year from its tags.
- **Colours, hype, stars and genre from Traktor and Mixxx.** If you run your songs through
  puppi3's track analyzer (or set them yourself), Traktor's track colour, "Hype NN" in the
  comment, rating and genre show in Set and the Library; hype is a column and a filter and
  counts in Songs that fit; and rekordbox sticks get the colour, stars, genre and comment.
- **Keys in Camelot, Open Key or musical names.** Hover any key to see all three
  (8A · 1m · A minor); **Settings → Display → Show keys as** chooses the one shown.
- **No more looking for a music server on Windows.** When it started, dubplate on Windows
  scanned your network for a server and asked for its address: left over from when it was
  made for one setup. Now it starts with your Music folder, as on Linux and the Mac, and a
  shared folder on another computer (`\\myserver\music`) is chosen in **Settings → Music
  folders** like any folder. If an earlier version found your server, that shared folder
  becomes your music folder setting, so nothing changes for you. When the music folder has no
  songs, the page says so and links to the setting.
- **A light or dark page,** or automatic: **Settings → Display**, which also has the key
  notation.
- **Browse → Folders** opens one folder at a time, with a trail back up.
- **On a phone,** each song of the set is one block (the file under the song), the Library
  table leaves loudness and length to the song's drawer, and Duplicates wraps.
- **Credits** for puppi3's DJ tools, which dubplate's layout and look are modeled on, in
  **Settings → Updates** and the README.
- **If your music folder can't be opened** (a shared folder whose computer is off, or on
  another network), dubplate says so at the top of Set instead of quietly showing an empty
  library, and doesn't wait long for it when it starts.
- **Duplicates** no longer counts an instrumental named without brackets ("Song
  Instrumental") or another numbered part ("Part 2", "Route One 046") as a copy.
- Fixed: **▶** plays on the first press, shows … while the song loads, and stops on the next
  press. Menus, ticks and typing in Set are no longer lost while Soulseek searches (the list
  was drawn again every 1.5 s). All four Library tiles are filters now, the one in use
  outlined. "Differs from Traktor" says Mixxx when Mixxx is the app that knows the song.

## 1.0.0-alpha.3

**Test build.** Traktor comes to dubplate, and dubplate comes to the Mac.

- **Traktor playlists as song lists.** Drop a playlist exported from Traktor (.nml), or your
  whole `collection.nml` and pick a playlist. Terminal: `--from-playlist NAME`.
- **Rekordbox sticks get Traktor's beat grid, BPM, key and cue points** for songs in your
  Traktor collection: hot cues 1–8 become A–H, other cues and loops memory cues, names kept.
  The collection is found in Traktor's usual folder, or chosen in **⚙ Settings → Traktor**.
  Check the cues on your decks before a gig.
- **Playlist files for Traktor and rekordbox.** *Copy to a folder → Also make a playlist
  file* can now write a Traktor `.nml` (Import Playlist) or a rekordbox `.xml`, as well as
  `.m3u8`. Terminal: `--playlist=traktor`, `--playlist=rekordbox`.
- **Leave out songs Traktor already has.** Songs in your Traktor collection (the same file, or
  the same artist and title) can be left out of a copy. Terminal: `--skip-traktor`.
- **A Mac version** (`dubplate-macos`, Intel and Apple silicon), with updates like the others.
- **Faster rekordbox sticks.** More songs are analysed at once on computers with many cores,
  and converted songs are kept (the newest 2 GB), so a backup stick with the same set takes
  seconds.
- **Folders added under Settings → Also look in are really saved** (before, Save said
  "Nothing changed." and kept only the slskd key).
- **A yellow best guess that's wrong** has its own **🔎 Find on Soulseek** link.

## 1.0.0-alpha.2

**Test build.** Fixes found by a full bug check, and Soulseek downloads are found again.

- **Songs you download are found.** Files that aren't named "Artist - Album - 07 - Title"
  (slskd keeps the uploader's names, like `02. Kill for Love.flac`) are now recognised by
  their tags. Add slskd's download folder under **⚙ Settings → Also look in**, then Save.
- **Rekordbox sticks take more formats:** Ogg Vorbis directly; Opus, WMA and unusual WAV/AIFF
  through ffmpeg (named when it's missing). Damaged files are reported as damaged.
- Warnings before export for files the decks can't play as they are (Ogg, above 96 kHz/24-bit,
  very low sample rates) when you choose **leave them as they are**.
- A stick that is, holds or sits inside one of your library folders is refused.
- **Restore** also puts back files rbxport recovered, and never overwrites.
- Converted copies of songs are kept in dubplate's `decoded` folder; a song's new copy replaces
  its old one. Deleting that folder is always safe (it fills again when needed).
- **From another device** (phone, laptop) the page says what you can do there: updates,
  Settings, ffmpeg installs and rekordbox sticks only work on the computer dubplate runs on.
- The updater ignores a check made by another version, waits 30 minutes after a failed one,
  and never offers test builds to regular ones.
- Saving settings and other files can't be broken by a leftover temp file.
- Guides and help match what dubplate really does.

## 1.0.0-alpha.1

**Test build.** dubplate is in alpha until 1.0: builds are published as pre-releases and
only test builds offer them as updates. Version numbers start again at 1.0.0-alpha.1 (the
versions below were earlier development builds). Copies numbered 2.x don't find these versions by themselves:
download this one once by hand; it updates itself from then on.

**Rekordbox USB sticks, without rekordbox.** A third choice in step 3, **🎛 Rekordbox USB**,
makes a stick the decks read like one made in rekordbox:

- Your set is a **playlist in the deck's library browser**, in your list's order.
- **BPM, key, beat grid and waveforms** for every song. Each song is analysed once and
  remembered, so the next stick is quick.
- **Several sets per stick.** A new name adds a playlist, and the same name replaces it.
  Playlists already on the stick stay.
- Songs older decks can't play (FLAC, ALAC, AAC, Ogg, hi-res; Opus and WMA through ffmpeg) are **converted for the stick**:
  AIFF, MP3 320 or WAV. Or leave them as FLAC for decks that play it.
- The stick's library is **backed up before every export**. **Restore…** under the stick (or
  `dubplate restore-stick`) puts it back.

Terminal: `dubplate copy set.csv E:\ --rekordbox [--name NAME] [--convert aiff|mp3|wav|none]`.

Built on [rbxport](https://github.com/chrisle/rbxport)'s engine. It's tested on the CDJ-3000,
so **try a stick on your decks before a gig.**

## Earlier development builds

### 2.2.0

**Find missing songs on Soulseek.** If you use slskd (a Soulseek client), connect it in the
new **⚙ Settings**, then click **🔎 Find on Soulseek**:

- dubplate searches for the songs you don't have and **picks the best file for each**. It uses
  the same rules as for your library, so it **never picks a radio edit when you asked for the
  Extended Mix**. It prefers lossless, then MP3 320, skips anything under 192 kbps, and
  prefers people who can send it now.
- You **check the picks** (other choices are in a menu), then click Download. Nothing
  downloads until you do.
- Progress shows under each song. When the downloads finish, dubplate reads your library
  again and they turn green, ready to copy.

**⚙ Settings** (top of the page):

- **Main music folder**, and **Also look in** for other folders that count as your library:
  a second drive, or where your downloader saves songs.
- **Soulseek:** slskd's address and API key, with **Make a key for me** (it shows exactly
  what to add to slskd) and **Test connection**.

Settings can only be changed on the computer dubplate runs on. Your API key stays on your
computer.

### 2.1.1

**Making a USB after copying to your DJ folder now works the way you'd expect.** Step 3 is
two clear choices, **📁 Copy to a folder** and **💾 Make a USB for the decks**, each with its
own destination and its own memory. Songs you copied to your DJ folder still go on the stick.
Each playlist folder on a stick has its own memory too, so a song can be in several sets.

**Help everywhere.** Every option has a **?** that explains it (hover, or tap on a phone),
and **How dubplate works** at the top of the page is a short guide.

**A big round of bug fixes** (found by two full code reviews and by deliberately breaking
things):

- A copy cut off midway (stick full or pulled out, window closed) no longer leaves a broken
  song under its real name. Copies are written to a temporary file first and are only
  renamed once they're completely on the disk.
- Copying never replaces an existing file, even one created at the same moment.
- Very long file names (one in a 25,000-song library was 253 characters) no longer fail
  when numbered or put on a USB.
- USB without ffmpeg still copies MP3, WAV and AIFF instead of failing everything. With
  ffmpeg but no ffprobe, FLAC is still converted.
- Converted files are really written to the stick on Windows before they count as done.
- A different song with the same name and size is no longer mistaken for "already there",
  and re-runs don't create "(3)", "(4)"… copies.
- VLC-style playlists (`file:///…`) are read.
- macOS "._" leftover files aren't counted as songs; a folder that links back into itself
  no longer lists songs dozens of times. Band names starting with a dot (".38 Special") are
  kept.
- The page is safer when opened from other devices (`--host 0.0.0.0`): other websites can't
  use it, only songs from your library can be copied, and previews can't reach files outside
  it. New `--allow-host` option for a reverse-proxy domain.
- Updates: a failed update or "Go back" never loses the backup; "Go back" also works after
  updating from songcopy, and back again.
- Settings and the copy memory can no longer be corrupted by two windows saving at the same
  moment.
- Clearer error messages when a file can't be converted.

### 2.1.0

**songcopy is now called dubplate.** A dubplate is a one-off record cut just for a DJ to
play out, and that's what this makes: a one-off USB or folder of exactly your set, from your
own library. Nothing else changes.

- Your settings, the "already copied" memory and your saved song list come along by
  themselves. The old `songcopy` folder is left as it was.
- Updating from songcopy works as usual. The program file keeps whatever name you gave it;
  rename it to `dubplate.exe` if you like.
- Downloads are now `dubplate-windows-x86_64.exe` and `dubplate-linux-x86_64`.
- The project lives at github.com/vesper-null/dubplate (old links still work).

### 2.0.2

- Fix: after **Update now** or **Go back**, songcopy on Linux could fail to restart by
  itself ("No such file or directory"). The update itself was installed; starting songcopy
  again by hand was needed. Windows had the same risk.

### 2.0.0

songcopy is now a native program, rewritten in Rust. One small download for Windows
(`songcopy-windows-x86_64.exe`) and Linux (`songcopy-linux-x86_64`), with nothing else
to install. It finds the same songs as before, about 4 times faster.

- **Updates built in.** The page tells you when a new version is out and what's in it.
  Click **Update now** and songcopy downloads it, checks it isn't damaged, swaps itself and
  restarts. **Go back to …** in the footer returns to the version you had. It checks at most
  every 6 hours; untick "check automatically" to turn that off. In a terminal:
  `songcopy update` (`--check`, `--rollback`).
- **Safer page.** Other websites open in your browser can no longer send requests to
  songcopy's page.
- Your settings, the "already copied" memory and the saved song list carry over.

**Windows:** if you used the old `songcopy.exe` (1.1), download this version once by hand.
From now on it updates itself.

### 1.1.0

- Remembers what was copied to each destination: re-running a list only copies the new finds.
- Files are numbered by their position in the list.
- USB stick for CDJs/XDJs: converts what older decks can't play (FLAC, Opus, ALAC, hi-res).
- Windows `songcopy.exe`.

### 1.0.0

- First version: web page and terminal, forgiving matching, version-aware (Extended Mix,
  Original Mix, remixes), missing-songs report.
