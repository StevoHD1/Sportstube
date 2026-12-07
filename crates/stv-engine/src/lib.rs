//! Frame-accurate video playback engine for SportsTube.
//!
//! Plain Rust with no platform dependencies, so it is tested on Linux CI.
//! It follows the design of Sportsball Jukebox's audio engine (see
//! `docs/BRIEF.md`):
//!
//! * [`Controller`] lives on the control thread. It builds and validates
//!   timelines, sends commands and receives events. It may allocate.
//! * [`Renderer`] lives on an output's real-time thread. Once per output
//!   frame, [`Renderer::tick`] works out what the output shows (a
//!   [`Composition`] of layers). It never allocates, frees, locks or
//!   blocks; replaced timelines go back to the controller to be freed.
//! * [`FramePool`] moves preallocated frames between a decoder and an
//!   output the same way.
//!
//! All positions are video frames ([`Frames`]); rates are exact fractions
//! ([`FrameRate`]).

mod engine;
mod format;
mod path;
mod pool;
mod render;
mod timecode;
mod timeline;

pub use engine::{
    Controller, Engine, EngineConfig, EngineError, Event, EventKind, PlayState, PlayerId, Start,
};
pub use format::{
    AUDIO_SAMPLE_RATE, FrameRate, PixelFormat, Scan, SdiLink, VideoFormat, video_bits_per_second,
};
pub use path::{Path, PathFrame, PathStart};
pub use pool::{Frame, FrameDesc, FrameFiller, FramePool, FrameReader};
pub use render::{Composition, Layer, Renderer};
pub use timecode::{Timecode, TimecodeBase};
pub use timeline::{
    Clip, EndAction, LoopCount, Marker, MarkerAction, MarkerId, SourceId, Timeline,
    TimelineBuilder, TimelineError,
};

/// A position or duration in video frames.
pub type Frames = u64;
