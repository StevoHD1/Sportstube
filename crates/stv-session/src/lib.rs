//! SportsTube app model: show, pads, rundown, outputs, library, logs.
//! What the UI talks to (through `stv-ffi`).
//!
//! * [`Show`]: the show document (`*.stvshow`).
//! * [`Session`]: a show playing on its outputs, on this Mac or on render
//!   nodes: pads on two layers, the rundown, undo, the play log, preflight
//!   and the library.

mod log;
mod session;
mod show;
mod undo;

pub use log::LogEntry;
pub use session::{
    LibraryEntry, NodeState, OutputState, PadState, PreviewSource, Problem, Result, Session,
    SessionError, SessionStatus,
};
pub use show::{
    AtEnd, LayerDoc, NodeDoc, OutputDoc, PadDoc, RundownItem, SHOW_FORMAT, SHOW_VERSION, Show,
    ShowError, THIS_MAC, resolve_file, seconds_to_frames,
};
pub use stv_cluster::{FileMedia, LinkStatus, Media, NodeClock, NodeLink, TestMedia};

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
