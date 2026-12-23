<div align="center">
  <img src="assets/icon/icon-1024.png" width="128" alt="Music Player icon" />
  <h1>Music Player</h1>
  <p>A fast, offline music player for the files you own. Native macOS app, written in Rust.</p>
</div>

![Songs view](docs/screenshots/songs.png)

It reads the tags and cover art in your music folder and gives you one searchable library with
playlists, a queue, automatic mixes and listening recaps. Everything is computed and stored on your
Mac: no account and no network access.

## Features

- **Library** by songs, albums, artists and genres, with search that ignores accents and case.
- **Playlists and favorites** with descriptions, custom covers and drag to reorder.
- **Queue** with *Play next*, *Add to queue*, and autoplay of similar songs when it runs out.
- **On Repeat and Discover Mix**, weekly lists built from what you play.
- **Recaps** of your week, month, year and all time.
- **Tag editor** for one song or many, including cover art.
- **Duplicate finder** that moves extra copies to the Trash and keeps them listed on their albums.
- **Spotify playlist import** from [Exportify](https://exportify.net) CSV files, matched to songs you have.
- **macOS integration**: media keys, Control Center, Dock menu, and playback with the window closed
  (⌘Q quits).
- **Light and dark themes** with 13 accents.

Plays FLAC, MP3, M4A/AAC, ALAC, Ogg Vorbis, Opus, WAV and AIFF. WMA files are listed but do not play.

| Album | Recap |
|---|---|
| ![Album view](docs/screenshots/album.png) | ![Recap view](docs/screenshots/recap.png) |

## Install

Download the `.dmg` from [Releases](https://github.com/chrisaperez/local-music-player/releases/latest),
open it, and drag the app to Applications.

The app is not notarized by Apple, so macOS blocks the first launch. Open it once, then go to
**System Settings → Privacy & Security** and click **Open Anyway**.

It reads `~/Music` by default; pick another folder in **Settings**. On first launch it copies four
Creative Commons songs to `~/Music/Music Player Samples` so there is something to play.

## Build from source

You need macOS, [Rust](https://rustup.rs) 1.95 or newer, the Xcode command line tools
(`xcode-select --install`) and CMake (`brew install cmake`).

```bash
git clone https://github.com/chrisaperez/local-music-player.git
cd local-music-player
cargo run --release -p mp-app
```

To build the app bundle and `.dmg` into `target/bundle/`:

```bash
packaging/build-app.sh
```

## Your files and data

- Your music is changed only when you save in the tag editor or move duplicates to the Trash.
- Settings, playlists, play history and cached covers are in
  `~/Library/Application Support/Music Player Native/`. Delete that folder to start over.
- A play is recorded after 30 seconds, or half of a shorter song. It feeds the mixes and recaps.
- Data from the 1.x Electron version is copied over on first launch. The old folder is left alone.

## Development

```bash
brew install ffmpeg   # the tests make small audio files with it
cargo test --workspace
```

To try the app on a made-up library without touching your own data:

```bash
cargo run -p mp-library --example demo_library -- target/demo
MP_LIBRARY=target/demo/music MP_DATA_DIR=target/demo/data cargo run -p mp-app
```

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): crates, threads and data files
- [docs/BEHAVIOUR.md](docs/BEHAVIOUR.md): the exact rules of each feature
- [crates/mp-app/README.md](crates/mp-app/README.md): interface code and developer switches

Bug reports and pull requests are welcome. Run `cargo fmt` and `cargo clippy --workspace --all-targets`
before sending one.

## Limitations

- Arabic, Hindi and other complex scripts are not shaped correctly.
- Menus have no keyboard navigation.
- Tested only on Apple Silicon.

## License

[MIT](LICENSE). The sample songs are by Kevin MacLeod, [CC BY 4.0](samples/CREDITS.md). The interface
font, Roboto Slab, is under the [Apache License 2.0](assets/fonts/LICENSE.txt).
