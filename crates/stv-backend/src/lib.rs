//! Video output abstraction for SportsTube.
//!
//! Milestone 1.3 (`docs/PHASE1.md`) adds the `VideoOutput` trait, an
//! offline output for tests, a window output, and the DeckLink output
//! (macOS, behind the `decklink` feature).

/// Whether this build includes DeckLink SDI output.
pub const DECKLINK_SUPPORT: bool = false;
