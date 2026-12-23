# Architecture

![Crates](architecture.svg)

| Crate | Job |
|---|---|
| `mp-core` | types, metadata rules, track ids, JSON store, mixes, recaps, Spotify import |
| `mp-library` | folder scan, tags, cover art, thumbnails, duplicates |
| `mp-audio` | decoding, resampling, output, volume normalizer |
| `mp-player` | queue and transport logic |
| `mp-mac` | media keys, Now Playing, Dock menu, dialogs, Trash |
| `mp-app` | the window and every screen |

| Area | Library | Why |
|---|---|---|
| Interface | `eframe` / `egui` | immediate mode, easy to draw only the visible rows |
| Decoding | `symphonia` with `symphonia-adapter-libopus` | Symphonia alone has no Opus |
| Output | `cpal` and `rubato`, with our own engine | `rodio` did not fit the Opus adapter |
| Tags | `lofty`, plus byte-level writing for MP3, AAC and FLAC | keeps everything the user did not edit |
| macOS | `souvlaki`, `objc2`, `rfd`, `trash` | |

There is no async runtime: plain threads and channels are enough.

## Threads

![Threads](runtime.svg)

1. The UI thread never touches the disk, decodes, or sorts more than once per change.
2. Playback continues while the window is hidden, when egui may stop updating. So no playback logic
   lives in the UI.
3. The audio callback never locks, allocates or does I/O.
4. A scan result is published as an `Arc<Library>` and swapped in whole.

The types and traits that connect the crates are in `crates/mp-core/src/contracts/`.

## Data files

All in `~/Library/Application Support/Music Player Native/`:

| File | Holds |
|---|---|
| `settings.json` | theme, accent, library folder, player options, favorites, cached mixes, aliases |
| `playlists.json` | playlists, including songs a Spotify import could not find |
| `history.json` | plays: track id, path, start time, milliseconds listened |
| `track-ids.json` | each id's path, fingerprint and when it was last seen |
| `ghost-tracks.json` | tags of duplicates moved to the Trash |

The folder also holds the scan index, extracted covers, thumbnails and playlist covers. The JSON formats
match the 1.x Electron app, whose data is copied in on first launch.

Rules for the JSON files:

- Write to `file.tmp`, then rename.
- Fields the app does not know survive a load and save.
- A file that cannot be parsed is renamed to `*.corrupt`, never overwritten.
- `playlists[].paths` and `settings.favorites` are derived from the id lists on every save.

## Track identity

A track has a random id (`t_…`) that does not depend on its path. On a full scan a known path keeps its
id. An id whose path vanished is matched to new files by title, artist, album and duration, so renames
and moves keep playlists, favorites and history. Anything left gets a new id. Unmatched ids are kept for
365 days, for drives that are not mounted. An ambiguous match counts as no match. Adding files by drag
and drop only matches paths or creates ids.

## Text rules that are easy to get wrong

`crates/mp-core/tests/golden.json` holds recorded results of the original JavaScript. Changing these
rules would break matching against existing data.

- Name normalisation is NFD, strip diacritics, lowercase, collapse whitespace. It does not recompose, so
  `コーヒー` becomes `コヒ`.
- Album and duplicate keys are joined with a NUL byte.
- The primary artist splits on `, ; feat. featuring ft.`, never on `&` or `/`.
- Tie-breaks compare UTF-16 code units, as JavaScript does. Sorting uses `icu_collator`.

## Scanning and covers

Dot files, system folders and anything deeper than 14 levels are skipped. A missing title comes from the
file name.

The cover of an album is its embedded picture, else the cached one, else an image in the folder, else a
placeholder. Thumbnails of 76 and 336 px are written during the scan, so lists never decode a full cover.
