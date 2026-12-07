//! SportsTube app model: show, pads, rundown, outputs, library, logs.
//! What the UI talks to (through `stv-ffi`).
//!
//! Milestone 1.4 (`docs/PHASE1.md`) adds the show file, library, watch
//! folders, rundown, play log and preflight.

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
