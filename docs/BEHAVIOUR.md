# Behaviour

The rules behind each feature. If the code does something else, one of the two is a bug.

## Player

- State: context `queue` + play `order` + `pos`; a separate user queue that always goes first; a back
  stack (max 200); repeat off/all/one; shuffle; autoplay.
- Shuffle puts the current track first and shuffles the rest. Turning it off restores list order.
- `PlayList` replaces the context and resets the autoplay projection. The user queue survives.
- Next: repeat-one replays only on natural end. Then user queue, then context, then repeat-all, then
  the head of the autoplay projection (which becomes a one-track context), else stop at 0:00.
- Previous: past 3 s restarts the track; otherwise pop the back stack.
- Autoplay projection: always 10 visible tracks, existing picks stay put, each pick seeds the next,
  refilled after every queue change. Never contains anything now playing, queued, up next or in the
  last 60 of the back stack, compared by id, path and `source_path`.
- Jumping to a user-queue or autoplay entry discards the entries above it.
- A play is recorded when the track is left, if listened time (pauses excluded) is at least
  `min(30 s, half the duration)` and at least 1 s. Entry: `{id, p, t: start time, ms: listened}`.
  Quitting records the current play.
- A duplicate or ghost streams `source_path` but keeps its own id for history and hearts.
- After a rescan, queued tracks follow their id to the new record; vanished ones drop out.
- Normalizer: compressor, threshold -24 dB, knee 30 dB, ratio 12, attack 3 ms, release 250 ms,
  plus make-up gain.
- Volume slider position `p` maps to gain `10^(-40(1-p)/20)`, with 0 and 1 exact. Persist the gain.
- A file that fails to decode shows a toast and advances.
- Output follows the system's device when headphones are plugged in or out.

## Recommendations

`similarity(a, b)`: +3 same artist key; +4 × genre Jaccard; +`max(0, 1.5 - |year gap| / 8)`.

`recommendNext(seed, exclude)`: skip the seed, its physical file, excluded tracks, and (libraries of
30 or more) anything in the last 50 plays. Score = similarity + `min(1.5, 0.3 × artist plays)` +
for each genre `min(1, 0.15 × genre plays)` + `random × 0.6`. For 30 or more tracks divide by
`1 + 3n`, where `n` counts that artist in the last 50 plays plus in the exclude set. Pick at random
among the top 8. If nothing scores, pick any non-excluded track.

**On Repeat:** plays in the last 30 days, at least 2, top 30. Cached per ISO week.

**Discover Mix:** no history: 30 random. Otherwise only tracks whose play count is at or below the
library median. Taste = `min(3, 0.5 × artist plays)` + per genre `min(2, 0.25 × genre plays)`.
Weight = `(1 + min(1, taste / 5)) / (1 + plays) / eligible tracks on the album`. Weighted random
order (`ln(random) / weight`, highest first), with albums of the replaced mix moved to the end. Then
`pickDiverse`: cap 1 then 2 per artist and per album, finally ignore caps to reach 30. Cached per ISO
week; Refresh forces a new one.

## Recaps

This week (Monday start, local time), this month, this year, lifetime. Minutes, plays, unique tracks,
artists, days active; top 5 artists, top 10 tracks, top 5 albums. Plays that no longer resolve still
count, shown by cleaned file name. "Save as playlist" takes the top 30 and reports skipped ones;
name is `This Week Recap` or `<label> Recap`. "Play top tracks" plays the same list.

## Grouping, sorting, search

- Album key: artist key + NUL + normalised album. Artist key: resolved primary artist of album artist
  or artist. Display the most common spelling. Album year is the earliest.
- Track order: album, disc, track (missing = 9999), title.
- Song sort: title, artist, album, genre, year, duration, both directions.
- Albums sort by title or artist. Genres sort by count, then name.
- Search (120 ms debounce): title, artist, album substring, artist aliases, split credits, genres.
  Shows up to 10 genres, 8 artists, 12 albums, 100 songs.

## Playlists, favorites, duplicates

- Create, edit name/description/cover, delete (with confirm), reorder by drag, add without repeating,
  remove. Unresolved entries show under "Unavailable songs" with Remove. Nothing disappears silently.
- Favorites is a virtual playlist in heart order.
- Duplicates: same normalised title and resolved primary artist, duration under 3 s apart, largest
  file kept. Every record stays listed. "Move all to Trash" confirms first, only trashes a copy whose
  kept file exists, and records a ghost so the record survives. Use the Trash, never delete.

## Spotify import

Each CSV becomes a playlist; unmatched rows go
into the single `kind: "missing"` playlist, deduplicated by title + artist, with up to 4 suggestions
(accept, dismiss one, dismiss all, remove).

## Import by drag and drop

Audio files or folders from Finder are added and remembered in `importedPaths`, then the dropped
album opens. CSV files run the Spotify import. A full-window overlay shows while dragging files.

## Tag editor

Single and bulk. Fields: title, artist, album artist, album, year, track, disc, genre
(comma-separated, stored as multiple values), comment, cover (change or remove). In bulk mode a
differing field shows `<Multiple values>` and is only written if typed in. Only changed fields are
written. Afterwards rescan those files and go back.

## Window, keys, menus

- Closing the window hides it and music continues. Only ⌘Q quits. Clicking the Dock icon reopens.
- Dock menu: current track (disabled), Play/Pause, Next, Previous.
- Keys: Space play/pause; ←/→ seek 5 s; ⌘←/⌘→ previous/next; ⌘[ / ⌘] back/forward; `/` search.
  None fire while typing (except ⌘[ ]).
- Track menu, in order: Play, Play next, Add to queue, (Remove from Queue) | Favorite, Add to
  Playlist ▸ | Go to album, Go to artist | Edit tags… | (Remove from this playlist). The same menu
  in tables, queue rows and the now-playing area.
- Album menu: Play, Play next, Add to queue | Add to Playlist ▸ | Bulk edit tags…
- Playlist menu: Play, Play next, Add to queue | Add to Playlist ▸ | Rename…, Delete.
- Back/forward restores scroll position.
- First run copies `samples/` into `~/Music/Music Player Samples` once, unless `MP_LIBRARY` or
  `MP_DATA_DIR` is set.
