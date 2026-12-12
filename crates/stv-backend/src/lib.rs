//! Video outputs for SportsTube.
//!
//! * [`Output`]: the control side of one output: its engine, a pre-roll
//!   per player, and status.
//! * [`Program`]: what runs on the output thread each frame: the engine
//!   tick, picking up pre-rolled frames, drawing and audio mixing.
//! * Outputs: the window output (no card; its own clock) now; the
//!   DeckLink output (milestone 1.3, `decklink` feature) next.

mod output;
mod program;
pub mod video;
mod window;

pub use output::{
    LEAD_FRAMES, Output, OutputConfig, OutputError, OutputSpec, OutputStatus, PlayerStatus,
    PreparedClip, TimedStart,
};
pub use program::{OutputStats, PlayerMedia, Program, ProgramControl};
pub use window::{PreviewFrames, RenderedFrame};

/// Whether this build includes DeckLink SDI output.
pub const DECKLINK_SUPPORT: bool = false;
