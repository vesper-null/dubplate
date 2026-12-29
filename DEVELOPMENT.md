# Developing dubplate

You need [Rust](https://rustup.rs). Then:

```
cargo test             # unit tests, on a fake library in a temp folder (never real music)
cargo build --release  # target/release/dubplate
```

- **Code layout** (`src/`; each file starts with a line saying what it's for):
  - The page: `server.rs` (the web page and its JSON API, access rules in `handle`) and
    `page.html` (the whole page: HTML, CSS with the Night/Day colours in `:root`, script).
  - Your list and library: `lists.rs` (reading lists), `library.rs` (the library, search, matching),
    `text.rs` (name normalisation, version tags, a port of Python's difflib), `picks.rs` (your
    choice of file for a song), `quality.rs` (suspect files).
  - Copying: `copy.rs` (copies, USB conversion, the memory of what went where), `folders.rs`,
    `playlists.rs` (.m3u8, .nml, .xml, .vdjfolder), `sets.rs` (your sets as a Mixxx list file).
  - Sticks: `rekordbox.rs` (rekordbox sticks with rbxport's engine: analysis, export, backups,
    restore), `enginestick.rs` (the Engine DJ library beside it), `sticks.rs` (sticks plugged in and
    what's on them), `decks.rs` (My decks), `deckcues.rs` (cues saved on decks stay),
    `decksettings.rs` (deck settings and MY SETTINGS), `format.rs` (FAT32 formatting), `mp3.rs`.
  - DJ apps, read only: `traktor.rs`, `mixxx.rs`, `serato.rs`, `rekordbox_app.rs`, `virtualdj.rs`,
    `enginedj.rs`; `puppi3.rs` (installing puppi3's Track Analyzer) and `puppi3data.rs` (its results).
  - The Library: `analysis.rs` (BPM, key, loudness, fingerprints; songs that fit; duplicates),
    `bpmfix.rs` (your BPM), `notes.rs`, `views.rs` (saved views), `wave.rs` (the panel's waveform),
    `songmap.rs` (the song map: beat and breaks in bars, drops, energy, clipping; read while the
    analysis decodes), `mixpreview.rs` (Set's ▶ mix: two songs mixed as on the decks, a WAV kept in
    the cache's `mixes`), `genres.rs` and `outside.rs` (online, when turned on), `tagedit.rs`,
    `lookup.rs` and `coverart.rs` (Edit tags).
  - Your data: `paths.rs` (the data and cache folders, `DATA_FILES`), `discover.rs` (settings),
    `changes.rs` (Recent changes and undo), `mydata.rs` (Save / Restore), `log.rs` (the problem
    report).
  - Elsewhere: `home.rs` and `homesongs.rs` (home and guests, below), `docker.rs`, `slskd.rs`
    (Soulseek, with a fake slskd for tests), `update.rs` (the updater), `main.rs` (the commands),
    `tests.rs`.
- **Fonts and icons.** `assets/fonts` (Space Grotesk, Inter, IBM Plex Mono, with their OFL texts)
  are built into the program and served at `/fonts/<name>`. The app icons in `assets/icons` come
  from `tools/make-icons.py` (the crescent; `build.rs` puts the Windows one in the .exe).
- **`vendor/rbl-core`**: rbxport's `rbl-core` crate (v1.11.0) with one fix, used in place of the git
  copy through `[patch]` in `Cargo.toml`: renames on a stick are flushed, so a FAT32 stick pulled
  out mid-export on Linux isn't broken. What changed and when to drop it: `vendor/rbl-core/DUBPLATE.md`.
- **`vendor/rbl-export`**: rbxport's `rbl-export` crate (v1.11.0) with one fix, used the same way:
  a stick an older dubplate wrote (no library id, songs known by path) is taken over by the songs'
  ids, so none is copied again. See `vendor/rbl-export/DUBPLATE.md`.
- **Builds.** Every push to GitHub builds and tests the Windows and Linux programs on GitHub's
  machines (`.github/workflows/build.yml`), including a smoke test of each built program
  (`tests/smoke_exe.py`, with a path over Windows' 260-character limit). Its Mac job no longer
  starts for this repository (December 2026): the Mac build is made locally (below).
- **Windows build on Linux.** `sh tools/build-windows.sh --test` builds `windows/dubplate.exe` in
  Docker with the mingw-w64 toolchain (`x86_64-pc-windows-gnu`; no Visual Studio, and SQLCipher's
  OpenSSL builds as is), runs the smoke test on it under Wine, and only then puts it in place.
  It also makes the installer, `windows/dubplate-setup.exe` (released as `dubplate-windows-setup.exe`):
  NSIS's `makensis` in a small Debian image, from `tools/windows-installer.nsi`. It installs for one
  user (no administrator) in `%LOCALAPPDATA%\Programs\dubplate`, a folder the updater can write to,
  with a Start-menu entry and a Settings → Apps entry whose version `update::note_installed` keeps
  in step after an update or "Go back". `--test` runs `tests/setup_wine.py` on it under Wine
  (install, the updater's swap on the installed copy, refusing while dubplate is open, uninstall).
  First run about 5 minutes (two Docker images, ~3.8 GB together); later runs rebuild only what changed.
- **Mac build on Linux.** `sh tools/build-macos.sh` builds `mac/dubplate.app` and
  `mac/dubplate-macos.zip`, the app zipped for copying to a Mac (one program for Intel and Apple
  silicon, macOS 11 and newer). The Mac version is always the app: double-clicked, its
  `Contents/MacOS/launch` runs `Contents/MacOS/dubplate` in a Terminal window (as Windows gives it a
  console window), and closing that window stops it. Built in Docker with zig as compiler and linker (cargo-zigbuild); no
  Apple SDK. CoreFoundation, the one Apple framework it links, is a small stand-in in
  `tools/mac-frameworks/` (if the link stops on an undefined `_CF…` symbol, add it there). Linux can't
  run the result, so `tools/macho-check.py` checks it (signature, libraries, macOS version) before it
  is put in place; try it on a real Mac before a release.
- **Engine DJ sticks** (`src/enginestick.rs`) are written the way libdjinterop 0.24.3 writes them.
  `src/engine-schemas/*.sql` are its schemas, read from databases it made. To check a change byte for
  byte, build `tools/engine-check.cpp` against a libdjinterop install (Mixxx's build makes one; the
  build line is at the top of the file), then:

  ```
  for v in 2.18.0 2.20.1 2.20.2 2.20.3 2.21.0 2.21.1 2.21.2 3.0.0; do ./engine-check create ref/$v $v; done
  ENGINE_REF_OUT=$PWD/mine cargo test write_libdjinterop_reference -- --ignored
  python3 tools/engine-compare.py ref mine      # SAME for each version
  ./engine-check dump "E:/Engine Library"       # any stick: libdjinterop loads, verifies and lists it
  ```
- **The tag writer** (`src/tagedit.rs`) can be checked against a whole library: `tools/tag-check.py`
  has dubplate write and undo every field on a trimmed copy of each song, and mutagen and ffmpeg
  check the result (only those fields changed, the same sound, Undo byte for byte). The library is
  only read. Usage at the top of the file; a run over ~28,000 songs takes about an hour.
- **The guides** (`docs/`) are plain HTML and one stylesheet, no build step: the website at
  vesper-null.github.io/dubplate (GitHub Pages, from `docs/` on `main`). `tools/make-guide.py`
  puts them all in one page, `dubplate-guide.html`, that goes in the Windows and Mac zips and in
  each release on its own, with the stylesheet and fonts inside it so it works offline. Their look
  is the page's: the colours in `docs/guide.css` follow `page.html`'s `:root` (Night, and Day as
  `data-theme="light"`), and `docs/fonts` is a copy of `assets/fonts`: change both together. Each
  guide's sidebar lists every guide's `h2` sections; add a section there when you add an `h2`.
- **Where dubplate is published:** github.com/vesper-null/dubplate (from 1.0.0-rc.1). If it ever
  moves, point these at the new home: `update::REPO` (owner/name of a GitHub repository with
  releases as below; `None` turns updates off), the "releases page" links in `docs/install.html`,
  the README's links, the guide's own link in `tools/make-guide.py`, the image name in
  `Dockerfile`'s label and `.github/workflows/docker.yml`, and this line. Copies from
  before 1.0.0-rc.1 ask the old home, which is gone: they need one download by hand.
- **Releases.** Bump the version in `Cargo.toml` (and run `cargo build` once, for
  `Cargo.lock`), add its notes to `CHANGELOG.md` under `## <version>` (the updater shows them),
  commit, push to GitHub's `main`, then from this computer:

  ```
  sh tools/release.sh
  ```

  In one go it builds the Windows, Mac and Linux programs from that commit (the three
  `tools/build-*.sh`, each tested), packs the Windows and Mac zips with the guide, writes
  `SHA256SUMS` (the updater checks downloads against it), shows what it will publish and asks,
  tags the commit, publishes the release with the version's notes, and downloads every file back
  from GitHub to check it arrived the same. The tag has `.github/workflows/docker.yml` build and
  push the Docker image (below); the script waits for it, pulls it and checks it answers as the
  new version. The files stay in `dist/<version>/`. GitHub Actions' own build (`build.yml`) still
  tests each push on real Windows, Linux and Mac machines but no longer publishes: GitHub's Macs
  stopped starting for this repository in December 2026.
  Alpha, beta and rc versions (anything with a `-`) are published as **pre-releases**: only test
  copies (alpha, beta or rc) are offered them. A plain version (`1.0.0`) is a regular release,
  offered to everyone.
- **Local builds.** `sh tools/build-windows.sh --test`, `sh tools/build-macos.sh` and
  `sh tools/build-linux.sh --test` build the last commit for each system in Docker (no Windows
  machine or Mac needed): `windows/dubplate.exe` (tested under Wine), `mac/dubplate.app` and
  `mac/dubplate-macos.zip` (checked with `tools/macho-check.py`), `linux/dubplate-linux-x86_64`
  (static, tested). `--install` on the Linux build also makes it this computer's
  `~/.local/bin/dubplate`.
- **dubplate in Docker** (a home server). `Dockerfile` puts the static Linux build and ffmpeg
  on Alpine; `.github/workflows/docker.yml` builds it for each version tag, checks it starts and
  answers, and pushes `ghcr.io/vesper-null/dubplate:<version>` (and `:latest` for a full
  release). By hand: build `x86_64-unknown-linux-musl`, copy the program into an empty folder as
  `dubplate-linux-x86_64`, then `docker build -f Dockerfile -t dubplate <that folder>`.
  In the image (`src/docker.rs`; `DUBPLATE_DOCKER=1`): updates are off (an update is a new
  image), formatting a stick is refused (the desktop app does it), slskd's address defaults to
  `http://slskd:5030`, and the server's own browser, which arrives through Docker's gateway,
  counts as "this computer" for what only works there (Settings, tags, updates). So publish the
  port on the server's `127.0.0.1` only: other containers (a tunnel's included) arrive from their
  own addresses, and anything passed on by a proxy never counts. Its folders come from the
  environment: `DUBPLATE_DATA` (what you rely on: a volume the backup includes),
  `DUBPLATE_CACHE` (what can be made again), `DUBPLATE_MUSIC` (mount the music at the same path
  as on the server, so saved paths still match) and `DUBPLATE_STICKS` (where sticks appear on
  the server, e.g. `/media/<you>`; mount it with bind propagation `rslave` so sticks plugged in
  later show up). It runs as uid 1000.
- **Home and guests** (`src/home.rs`). The home keeps the shared data files (`home::SHARED`;
  `settings.json` minus `home::local_key`s) and its access file `home-access.json` (PBKDF2
  password hash, SHA-256 of each guest key and login, never the keys). Modules read and write
  their files through `home::read`/`home::write`: on a guest these are its mirror
  (`<data>/from-home`, fetched every 20 s) and a POST to the home with the version it had
  (409-style `conflict`: nothing written, the home's copy comes back). Paths inside the music
  folder travel as `dubplate-music:/rel/path` (strings and keys; keys normcased on the guest,
  case-matched against the library at the home). Access in `server::handle`: `here` = this
  computer; `owner` = here or the `dubplate_login` cookie; requests through a proxy or at the
  public address get 401 for everything but the page, fonts, `/api/login` and
  `/api/home/pair` unless owner; an `X-Dubplate-Key` request only reaches `/api/home/*`.
  Updates, ffmpeg, formatting and puppi3's installer stay `here`-only.
  Sticks anywhere (`src/homesongs.rs`): a guest's rekordbox stick gets each song's analysis from
  the home (`/api/home/track`) and songs it doesn't have (`/api/home/song`, as they are or as MP3
  320), kept in `<cache>/from-home` (20 GB at most); offline changes wait in
  `from-home/waiting.json` and go to the home when it answers.

Versions before 2.0 were a single Python script; it's in the git history.
