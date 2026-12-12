//! What the operator app and a node say to each other.
//!
//! One request per line of JSON, each answered by one line: `{"ok": …}`
//! or `{"error": "…"}`. A preview answer is followed by the picture's raw
//! bytes. A connection carries one request at a time, so the operator
//! keeps separate connections for commands, status and previews.
//!
//! Times are a node's own clock: nanoseconds since the node started.
//! The operator estimates each node's clock (see [`crate::clock`]) to say
//! when a clip should start.

use serde::{Deserialize, Serialize};
use stv_backend::OutputStatus;
use stv_engine::{EndAction, Frames};
use stv_media::MediaInfo;

/// Port a node listens on unless told otherwise.
pub const DEFAULT_PORT: u16 = 53210;
/// The protocol's version; a node refuses an operator from a different
/// one (see [`NodeInfo::protocol`]).
pub const PROTOCOL_VERSION: u32 = 1;
/// Bonjour service type nodes advertise.
pub const SERVICE_TYPE: &str = "_sportstube._tcp.local.";
/// Channels (outputs) one node can run.
pub const MAX_CHANNELS: u32 = 8;

/// How a channel (one output on a node) runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelConfig {
    /// A format name, e.g. "1080p59.94".
    pub format: String,
    pub keyed: bool,
    pub audio_channels: u16,
    pub players: u32,
    pub preroll_depth: usize,
}

/// What a clip does at its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    Stop,
    Hold,
    Loop,
}

impl End {
    pub fn end_action(self) -> EndAction {
        match self {
            Self::Stop => EndAction::Stop,
            Self::Hold => EndAction::HoldLastFrame,
            Self::Loop => EndAction::Loop,
        }
    }
}

/// A media file, as the operator knows it. The node looks for it at
/// `path`, then in its media folders at `relative`, then by its name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative: Option<String>,
}

impl FileRef {
    pub fn new(path: &str) -> Self {
        Self {
            path: path.into(),
            relative: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Answers [`NodeInfo`].
    Hello,
    /// Answers the node's clock (`i64` nanoseconds).
    Time,
    /// Opens a channel, or reopens it if `config` differs (what's playing
    /// on it stops). The same config again changes nothing. Answers
    /// whether it was (re)opened.
    Configure {
        channel: u32,
        config: ChannelConfig,
    },
    Close {
        channel: u32,
    },
    /// Loads a clip onto one of `players`: the one that already has `key`
    /// loaded, else a free one, else the first. Answers [`Loaded`]. SLOW
    /// the first time a file is used (probing, reading its audio).
    Load {
        channel: u32,
        players: Vec<u32>,
        /// The operator's name for what's loaded, reported back in status.
        key: String,
        label: String,
        file: FileRef,
        end: End,
    },
    /// Plays a loaded player from the top at node time `at` (or as soon as
    /// it can), cutting the players in `replace` off on the same frame.
    /// Answers [`Started`].
    Play {
        channel: u32,
        player: u32,
        fade_in: u32,
        #[serde(default)]
        at: Option<i64>,
        #[serde(default)]
        replace: Vec<u32>,
    },
    FadeOut {
        channel: u32,
        player: u32,
        frames: u32,
    },
    Stop {
        channel: u32,
        player: u32,
    },
    Hold {
        channel: u32,
        player: u32,
    },
    Resume {
        channel: u32,
        player: u32,
    },
    Unload {
        channel: u32,
        player: u32,
    },
    /// Answers [`NodeStatus`], with each channel's events after the
    /// sequence number given for it.
    Status {
        #[serde(default)]
        since: Vec<(u32, u64)>,
    },
    /// Answers a [`Probed`] per file.
    Probe {
        files: Vec<FileRef>,
    },
    /// Answers [`PreviewHeader`] (or null if there's no picture yet),
    /// followed by `width * height * 4` bytes of BGRA.
    Preview {
        channel: u32,
        width: u32,
        height: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeInfo {
    pub name: String,
    pub version: String,
    pub protocol: u32,
    pub max_channels: u32,
    pub media_dirs: Vec<String>,
    pub decklink: bool,
    /// The node's clock when it answered.
    pub now: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Loaded {
    pub player: u32,
    /// It was loaded already.
    pub reused: bool,
    /// Where the node found the file.
    pub path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    /// The output frame it starts on.
    pub frame: Frames,
    /// Frames later than asked (the command came too late, or the clip
    /// wasn't ready).
    pub late: Frames,
    /// When that frame is shown, on the node's clock (outputs with a
    /// clock).
    pub at: Option<i64>,
}

/// A frame and when it's shown, on the node's clock: with the rate, this
/// gives every frame's time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timing {
    pub frame: Frames,
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeEventKind {
    Started,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeEvent {
    pub seq: u64,
    pub frame: Frames,
    pub player: u32,
    pub kind: NodeEventKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerUse {
    pub key: Option<String>,
    /// Nothing loaded, or stopped and ready to load something else.
    pub free: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelStatus {
    pub channel: u32,
    pub config: ChannelConfig,
    pub output: OutputStatus,
    pub timing: Option<Timing>,
    pub players: Vec<PlayerUse>,
    pub events: Vec<NodeEvent>,
    /// The sequence number the next event will have.
    pub next: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeStatus {
    pub now: i64,
    pub channels: Vec<ChannelStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Probed {
    /// Where the node found it, if it did.
    pub path: Option<String>,
    pub info: Option<MediaInfo>,
    pub size: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewHeader {
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
}

/// An answer line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Ok(serde_json::Value),
    Error(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_one_line_of_tagged_json() {
        let r = Request::Play {
            channel: 1,
            player: 2,
            fade_in: 0,
            at: Some(5),
            replace: vec![3],
        };
        let line = serde_json::to_string(&r).unwrap();
        assert!(line.starts_with(r#"{"op":"play""#));
        assert!(!line.contains('\n'));
        assert_eq!(serde_json::from_str::<Request>(&line).unwrap(), r);
        // Optional fields may be left out.
        let r: Request =
            serde_json::from_str(r#"{"op":"play","channel":0,"player":1,"fade_in":0}"#).unwrap();
        assert!(matches!(r, Request::Play { at: None, .. }));
        let ok = serde_json::to_string(&Reply::Ok(serde_json::json!(3))).unwrap();
        assert_eq!(ok, r#"{"ok":3}"#);
    }
}
