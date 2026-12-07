//! The show document: everything the operator sets up before a game,
//! saved as versioned JSON (`*.stvshow`).
//!
//! Times are in seconds, so a show doesn't depend on its frame rate; they
//! become frames when a pad is loaded onto an output. The Swift app reads
//! and writes these types as JSON with snake_case keys, so field names are
//! part of the file format.
//!
//! Compatibility (as in Sportsball Jukebox): new fields are optional with
//! defaults, so old files keep loading. Breaking changes bump
//! [`SHOW_VERSION`] and add a migration in [`Show::from_json`].

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use stv_engine::{EndAction, FrameRate, Frames, VideoFormat};

pub const SHOW_FORMAT: &str = "sportstube-show";
pub const SHOW_VERSION: u32 = 1;
/// Upper bound on pads in one bank.
pub const MAX_PADS_PER_BANK: u32 = 64;
pub const MAX_BANKS: usize = 32;

fn default_banks() -> Vec<String> {
    vec!["Bank 1".into()]
}
fn default_slots() -> u32 {
    16
}
fn default_columns() -> u32 {
    4
}
fn two() -> u16 {
    2
}
fn is_zero(x: &f64) -> bool {
    *x == 0.0
}

/// A whole show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Show {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub name: String,
    /// The house format every output runs in, e.g. "1080p59.94".
    pub video_format: String,
    /// Outputs carry fill + key (clips with alpha key over the program).
    #[serde(default)]
    pub keyed: bool,
    /// Embedded audio channels, 2 to 16.
    #[serde(default = "two")]
    pub audio_channels: u16,
    /// Pages of pads. A pad's `slot` is `bank * slots + index`.
    #[serde(default = "default_banks")]
    pub banks: Vec<String>,
    /// Pads in each bank.
    #[serde(default = "default_slots")]
    pub slots: u32,
    /// Columns in the pad grid.
    #[serde(default = "default_columns")]
    pub columns: u32,
    #[serde(default)]
    pub pads: Vec<PadDoc>,
    #[serde(default)]
    pub rundown: Vec<RundownItem>,
    /// Media files known to the show (besides those on pads).
    #[serde(default)]
    pub library: Vec<String>,
}

impl Default for Show {
    fn default() -> Self {
        Self::new(VideoFormat::Hd1080p5994)
    }
}

/// Which layer of the output a pad plays on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerDoc {
    /// Full-screen clips. A pad replaces whatever background is playing.
    #[default]
    Background,
    /// Over the background (with fill + key, clips with alpha key over
    /// it). A pad replaces whatever overlay is playing.
    Overlay,
}

impl LayerDoc {
    pub const ALL: [LayerDoc; 2] = [LayerDoc::Background, LayerDoc::Overlay];

    pub fn index(self) -> usize {
        match self {
            Self::Background => 0,
            Self::Overlay => 1,
        }
    }
}

/// What a pad does when its clip ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AtEnd {
    /// Leave the screen (the layer shows nothing; the output goes to its
    /// idle picture if nothing else is up).
    #[default]
    Stop,
    /// Freeze on the last frame until stopped.
    Hold,
    /// Play again from the start until stopped.
    Loop,
}

impl AtEnd {
    pub fn end_action(self) -> EndAction {
        match self {
            Self::Stop => EndAction::Stop,
            Self::Hold => EndAction::HoldLastFrame,
            Self::Loop => EndAction::Loop,
        }
    }
}

/// One pad.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PadDoc {
    pub slot: u32,
    #[serde(default)]
    pub title: String,
    /// The media file: absolute, or relative to the show file's folder.
    pub file: String,
    /// "#RRGGBB", or none for the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default)]
    pub layer: LayerDoc,
    #[serde(default)]
    pub at_end: AtEnd,
    /// Fade in when fired, seconds (0 = cut).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fade_in: f64,
    /// Fade out when stopped, seconds (0 = cut).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fade_out: f64,
}

impl PadDoc {
    pub fn new(slot: u32, file: &str) -> Self {
        let title = Path::new(file)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self {
            slot,
            title,
            file: file.into(),
            color: None,
            layer: LayerDoc::Background,
            at_end: AtEnd::Stop,
            fade_in: 0.0,
            fade_out: 0.0,
        }
    }
}

/// One line of the rundown: a pad to fire, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RundownItem {
    pub slot: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShowError {
    Io(String),
    Parse(String),
    NotAShow,
    TooNew(u32),
    Invalid(String),
}

impl fmt::Display for ShowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Parse(e) => write!(f, "not a readable show: {e}"),
            Self::NotAShow => write!(f, "this file is not a SportsTube show"),
            Self::TooNew(v) => write!(
                f,
                "this show was saved by a newer SportsTube (format {v}); update the app"
            ),
            Self::Invalid(e) => write!(f, "invalid show: {e}"),
        }
    }
}

impl std::error::Error for ShowError {}

/// Seconds to whole frames at `rate` (rounded).
pub fn seconds_to_frames(seconds: f64, rate: FrameRate) -> Frames {
    if seconds <= 0.0 || !seconds.is_finite() {
        0
    } else {
        rate.seconds_to_frames(seconds)
    }
}

impl Show {
    pub fn new(format: VideoFormat) -> Self {
        Self {
            format: SHOW_FORMAT.into(),
            version: SHOW_VERSION,
            name: String::new(),
            video_format: format.name(),
            keyed: false,
            audio_channels: 2,
            banks: default_banks(),
            slots: default_slots(),
            columns: default_columns(),
            pads: Vec::new(),
            rundown: Vec::new(),
            library: Vec::new(),
        }
    }

    pub fn from_json(json: &str) -> Result<Self, ShowError> {
        let value: serde_json::Value =
            serde_json::from_str(json).map_err(|e| ShowError::Parse(e.to_string()))?;
        if value.get("format").and_then(|f| f.as_str()) != Some(SHOW_FORMAT) {
            return Err(ShowError::NotAShow);
        }
        let version = value.get("version").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        if version > SHOW_VERSION {
            return Err(ShowError::TooNew(version));
        }
        let mut show: Show =
            serde_json::from_value(value).map_err(|e| ShowError::Parse(e.to_string()))?;
        show.version = SHOW_VERSION;
        show.validate()?;
        Ok(show)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    pub fn load(path: &Path) -> Result<Self, ShowError> {
        let json = std::fs::read_to_string(path).map_err(|e| ShowError::Io(e.to_string()))?;
        Self::from_json(&json)
    }

    /// Saves atomically (a temporary file, then renamed over the old one).
    pub fn save(&self, path: &Path) -> Result<(), ShowError> {
        let tmp = path.with_extension("stvshow.tmp");
        std::fs::write(&tmp, self.to_json())
            .and_then(|()| std::fs::rename(&tmp, path))
            .map_err(|e| ShowError::Io(e.to_string()))
    }

    pub fn video_format(&self) -> Option<VideoFormat> {
        VideoFormat::from_name(&self.video_format)
    }

    pub fn total_slots(&self) -> u32 {
        self.slots * self.banks.len() as u32
    }

    pub fn validate(&self) -> Result<(), ShowError> {
        let bad = |e: String| Err(ShowError::Invalid(e));
        if self.video_format().is_none() {
            return bad(format!("unknown video format {}", self.video_format));
        }
        if !(2..=16).contains(&self.audio_channels) {
            return bad(format!(
                "{} audio channels (2 to 16 allowed)",
                self.audio_channels
            ));
        }
        if self.banks.is_empty() || self.banks.len() > MAX_BANKS {
            return bad(format!("{} banks (1 to {MAX_BANKS})", self.banks.len()));
        }
        if self.slots == 0 || self.slots > MAX_PADS_PER_BANK {
            return bad(format!(
                "{} pads per bank (1 to {MAX_PADS_PER_BANK})",
                self.slots
            ));
        }
        if self.columns == 0 {
            return bad("no columns".into());
        }
        let total = self.total_slots();
        let mut seen = std::collections::HashSet::new();
        for pad in &self.pads {
            if pad.slot >= total {
                return bad(format!("pad {} is beyond the last bank", pad.slot));
            }
            if !seen.insert(pad.slot) {
                return bad(format!("two pads in slot {}", pad.slot));
            }
            if !(pad.fade_in >= 0.0 && pad.fade_out >= 0.0) {
                return bad(format!("pad {} has a negative fade", pad.slot));
            }
        }
        for item in &self.rundown {
            if !seen.contains(&item.slot) {
                return bad(format!("the rundown names empty pad {}", item.slot));
            }
        }
        Ok(())
    }

    pub fn pad(&self, slot: u32) -> Option<&PadDoc> {
        self.pads.iter().find(|p| p.slot == slot)
    }

    /// Puts `pad` in its slot, replacing any pad there.
    pub fn set_pad(&mut self, pad: PadDoc) {
        match self.pads.iter_mut().find(|p| p.slot == pad.slot) {
            Some(old) => *old = pad,
            None => {
                self.pads.push(pad);
                self.pads.sort_by_key(|p| p.slot);
            }
        }
    }

    /// Empties a slot (and takes it out of the rundown).
    pub fn clear_pad(&mut self, slot: u32) -> bool {
        let before = self.pads.len();
        self.pads.retain(|p| p.slot != slot);
        self.rundown.retain(|r| r.slot != slot);
        self.pads.len() != before
    }

    /// Every media file the show uses or knows, once each.
    pub fn files(&self) -> Vec<String> {
        let mut files: Vec<String> = Vec::new();
        for f in self.pads.iter().map(|p| &p.file).chain(&self.library) {
            if !files.contains(f) {
                files.push(f.clone());
            }
        }
        files
    }
}

/// Where `file` is: absolute paths as they are, relative ones next to the
/// show file.
pub fn resolve_file(file: &str, show_dir: Option<&Path>) -> PathBuf {
    let path = Path::new(file);
    match show_dir {
        Some(dir) if path.is_relative() => dir.join(path),
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Show {
        let mut show = Show::new(VideoFormat::Hd1080p5994);
        show.name = "Home opener".into();
        show.set_pad(PadDoc::new(0, "/clips/intro.mov"));
        let mut overlay = PadDoc::new(3, "bugs/score.mov");
        overlay.layer = LayerDoc::Overlay;
        overlay.at_end = AtEnd::Loop;
        overlay.fade_in = 0.5;
        show.set_pad(overlay);
        show.rundown = vec![
            RundownItem {
                slot: 0,
                note: "Walk-out".into(),
            },
            RundownItem {
                slot: 3,
                note: String::new(),
            },
        ];
        show
    }

    #[test]
    fn round_trips() {
        let show = sample();
        let back = Show::from_json(&show.to_json()).unwrap();
        assert_eq!(back, show);
        assert_eq!(back.pad(3).unwrap().title, "score");
    }

    #[test]
    fn minimal_file_gets_defaults() {
        let show = Show::from_json(
            r#"{"format":"sportstube-show","version":1,"video_format":"720p50",
                "pads":[{"slot":2,"file":"a.mov"}]}"#,
        )
        .unwrap();
        assert_eq!(show.banks, ["Bank 1"]);
        assert_eq!(show.slots, 16);
        assert_eq!(show.audio_channels, 2);
        let pad = show.pad(2).unwrap();
        assert_eq!(pad.layer, LayerDoc::Background);
        assert_eq!(pad.at_end, AtEnd::Stop);
    }

    #[test]
    fn rejects_what_it_cant_use() {
        assert_eq!(
            Show::from_json(r#"{"format":"other"}"#),
            Err(ShowError::NotAShow)
        );
        assert_eq!(
            Show::from_json(r#"{"format":"sportstube-show","version":9,"video_format":"720p50"}"#),
            Err(ShowError::TooNew(9))
        );
        let mut show = sample();
        show.video_format = "720p49".into();
        assert!(show.validate().is_err());
        let mut show = sample();
        show.rundown.push(RundownItem {
            slot: 7,
            note: String::new(),
        });
        assert!(show.validate().is_err());
        let mut show = sample();
        show.pads.push(PadDoc::new(0, "dup.mov"));
        assert!(show.validate().is_err());
    }

    #[test]
    fn clearing_a_pad_takes_it_out_of_the_rundown() {
        let mut show = sample();
        assert!(show.clear_pad(3));
        assert_eq!(show.rundown.len(), 1);
        assert!(show.validate().is_ok());
    }

    #[test]
    fn files_resolve_next_to_the_show() {
        let dir = Path::new("/shows");
        assert_eq!(
            resolve_file("bugs/a.mov", Some(dir)),
            Path::new("/shows/bugs/a.mov")
        );
        assert_eq!(resolve_file("/x/a.mov", Some(dir)), Path::new("/x/a.mov"));
        assert_eq!(sample().files().len(), 2);
    }

    #[test]
    fn seconds_become_frames() {
        let rate = FrameRate::new(60_000, 1001);
        assert_eq!(seconds_to_frames(0.5, rate), 30);
        assert_eq!(seconds_to_frames(0.0, rate), 0);
        assert_eq!(seconds_to_frames(f64::NAN, rate), 0);
    }
}
