//! SportsTube app model: show, pads, rundown, outputs, library, logs.
//! What the UI talks to (through `stv-ffi`).
//!
//! * [`Show`]: the show document (`*.stvshow`).
//! * [`Session`]: a show playing on an output: pads on two layers, the
//!   rundown, undo, the play log, preflight and the library.

mod log;
mod media;
mod session;
mod show;
mod undo;

pub use log::LogEntry;
pub use media::{FileMedia, Media, TestMedia};
pub use session::{LibraryEntry, PadState, Problem, Result, Session, SessionError, SessionStatus};
pub use show::{
    AtEnd, LayerDoc, PadDoc, RundownItem, SHOW_FORMAT, SHOW_VERSION, Show, ShowError, resolve_file,
    seconds_to_frames,
};

/// What this build of the core can do, for the app's About box and
/// diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildInfo {
    pub version: &'static str,
    /// DeckLink SDI output is compiled in.
    pub decklink: bool,
}

pub fn build_info() -> BuildInfo {
    BuildInfo {
        version: env!("CARGO_PKG_VERSION"),
        decklink: stv_backend::DECKLINK_SUPPORT,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn build_info_has_version() {
        assert!(!super::build_info().version.is_empty());
    }
}
