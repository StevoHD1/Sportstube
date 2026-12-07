//! Media probing and decoding for SportsTube (control side only; never on
//! an output thread).
//!
//! Milestone 1.2 (`docs/PHASE1.md`) adds probing, the `Decoder` trait with
//! an AVFoundation decoder on macOS and a synthetic decoder for tests, the
//! pre-roll buffer and audio preparation for SDI embedding.
