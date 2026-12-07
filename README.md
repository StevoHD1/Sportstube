# SportsTube

A high-reliability video playback server for live sports: a native macOS
app that fires clips over SDI through Blackmagic DeckLink cards, including
fill + key, and grows into a controller Mac driving several frame-locked
render nodes. The video counterpart of
[Sportsball Jukebox](https://github.com/StevoHD1/Sportsball-Jukebox).

**Status:** milestone 1.3 under way. Clips play in a window (**Playback
test**): ProRes decoding with pre-roll, frame-accurate starts, hold,
fades, loops, two layers and embedded-audio mixing. There's also a decode
test (**Media check**). Next: shows, pads and the rundown. SDI output
through the DeckLink card comes once there's a card to test with.

See [`docs/BRIEF.md`](docs/BRIEF.md) for the brief, architecture, phases
and open questions.

## Building

- Rust core: `cargo test --workspace` (any platform).
- Mac app: on macOS, `brew install xcodegen && cd apple && xcodegen generate`,
  then open `apple/SportsTube.xcodeproj`. CI builds a `.dmg` on every push;
  see [`docs/install.md`](docs/install.md).
