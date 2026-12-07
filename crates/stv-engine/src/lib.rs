//! Frame-accurate video playback engine for SportsTube.
//!
//! Plain Rust with no platform dependencies, so it is tested on Linux CI.
//! It follows the design of Sportsball Jukebox's audio engine (see
//! `docs/BRIEF.md`): a control thread builds immutable timelines and sends
//! commands; a real-time output thread per output renders frames and never
//! allocates, locks, blocks or does I/O. Positions are `u64` video frames.
//!
//! Milestone 1.1 (`docs/PHASE1.md`) adds video formats, the frame timeline
//! and markers, players, the frame pool and the offline tests.
