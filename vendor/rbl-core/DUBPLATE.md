# rbl-core, carried by dubplate with one fix

This is the `rbl-core` crate from [rbxport](https://github.com/chrisle/rbxport) by Chris Le, tag
v1.11.0 (commit 243aa6bd1b1ae8efc9666aeacc52662b6e2c5f13), licensed GPL-2.0-or-later (see
[LICENSE](LICENSE) and [COPYING](COPYING)). dubplate's `Cargo.toml` puts it in place of the git
copy with `[patch."https://github.com/chrisle/rbxport"]`, so every `rbl-*` crate uses it.

## What dubplate changed (2026-12-11)

Only `src/durable.rs`, marked "Changed for dubplate" there:

- New `sync_moved(from, to)`: after a rename it flushes the moved file (or syncs the moved
  directory) at its new path, then syncs the new and the old parent directories.
- Called after the rename in `rename`, `replace`, and the three journal renames of a publication
  (start publishing, set aside an interrupted one, finish).

## Why

On Linux, the FAT driver writes the entry a rename makes with size 0 and no first cluster, and
fills it in only when the moved file or directory itself is written back, up to about 30
seconds later. Flushing the parent directory alone, as v1.11.0 did, leaves that entry empty on
the stick. A FAT32 stick pulled out during an export's publish step then came back with empty
songs, an unreadable library, or folders that point at the root (the kernel remounts the
stick read-only). exFAT, macOS and Windows weren't affected.

dubplate's fault rig (pulls at every point of a Set B export over Set A, FAT32): without the
fix, every pull in the publish window broke the stick. With it, 16 of 17 recover when the export
is run again. The one left is a pull between the new entry and the old entry reaching the stick
(a FAT rename isn't atomic): dubplate's **Restore anyway** handles that one. The fix costs about
165 more flushes for a 7-song export.

## When to drop it

When an rbxport release fixes this, delete `vendor/rbl-core` and the `[patch]` section in
`Cargo.toml`, bump the `rbl-*` tags, and run `cargo update -p rbl-core`.
