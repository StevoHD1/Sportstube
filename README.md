# SportsTube

A high-reliability video playback server for live sports: a native macOS
app that fires clips over SDI through Blackmagic DeckLink cards, including
fill + key, and grows into a controller Mac driving several frame-locked
render nodes. The video counterpart of
[Sportsball Jukebox](https://github.com/StevoHD1/Sportsball-Jukebox).

**Status:** milestone 1.1 done: video formats, timecode and the frame-accurate
playback engine, tested offline. No decoding or output yet (milestones 1.2 and 1.3). See [`docs/BRIEF.md`](docs/BRIEF.md) for the brief,
architecture, phases and open questions.

## Building

- Rust core: `cargo test --workspace` (any platform).
- Mac app: on macOS, `brew install xcodegen && cd apple && xcodegen generate`,
  then open `apple/SportsTube.xcodeproj`. CI builds a `.dmg` on every push;
  see [`docs/install.md`](docs/install.md).
