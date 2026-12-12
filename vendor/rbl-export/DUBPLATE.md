# rbl-export, carried by dubplate with one fix

This is the `rbl-export` crate from [rbxport](https://github.com/chrisle/rbxport) by Chris Le, tag
v1.11.0 (commit 243aa6bd1b1ae8efc9666aeacc52662b6e2c5f13), licensed GPL-2.0-or-later (see
[LICENSE](LICENSE) and [COPYING](COPYING)). dubplate's `Cargo.toml` puts it in place of the git
copy with `[patch."https://github.com/chrisle/rbxport"]`. Only `src/`, this crate's `README.md`
and a `Cargo.toml` with the workspace settings written out are here; its tests and examples need
the whole rbxport workspace.

## What dubplate changed (2026-12-12)

Only `src/lib.rs`, one block marked "Changed for dubplate" in `export_with_options_cancellable`,
right after the stick's manifest (`rbxport/manifest.json`) is loaded. In memory only:

- A manifest with no library (`db_id` 0) takes the `db_id_override` the export names.
- An entry the earlier export wrote itself (not one it only carried) with no library id gets the
  library id of the selected track with the same source path.

## Why

dubplate gave rbxport songs with id 0, so rbxport knew a song on the stick only from the last
export's manifest, by its path; any other was copied again (`name-3.wav`, a second library entry
with the cues on only one). dubplate now gives every song a fixed id (`.dubplate/rekordbox-ids.json`
on the stick) and names one library (`STICK_DB_ID`), which rbxport writes into the stick's rows
and uses to find the song again, as it does for a rekordbox library. Without this block, a stick
written by an older dubplate would be refused ("belongs to a different or older unverified master
library"), and once allowed, every song of its last export would be copied again on the first
export after the update. A song an older dubplate had already stopped tracking (in neither the
last export nor any id) is still copied once more if it is sent again; after that it is known.

rbxport's own tests, run in a v1.11.0 checkout with this `lib.rs` (and `vendor/rbl-core`'s
`src`), workspace cut down to `crates/rbl-export`: `cargo test -p rbl-export`, 429 passed, 0
failed (2026-12-12). dubplate's tests `a_song_already_on_the_stick_is_never_copied_again` and
`a_stick_from_before_song_ids_keeps_its_songs` cover the change itself.

## When to drop it

When an rbxport release can take over a stick that has no library id, or never needs to, delete
`vendor/rbl-export` and its line in the `[patch]` section of `Cargo.toml`, bump the `rbl-*` tags,
and run `cargo update -p rbl-export`.
