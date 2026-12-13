//! The live session: a show, the nodes that play it, and what's playing.
//!
//! **Outputs and nodes.** The show names its outputs ("Program",
//! "Ribbon"), each a channel on a node: [`THIS_MAC`] is a node inside this
//! process, any other is a Mac running `stv-node`, found on the network or
//! added by address. The session talks to every node the same way, through
//! a [`NodeLink`]; it holds the show and decides, and nodes play.
//!
//! **Layers and players.** Each output has two layers, background and
//! overlay, each with two players (A and B). Firing a pad loads its clip
//! onto the layer's player that isn't on screen and starts it, while the
//! one that is on screen leaves on exactly the same frame: a
//! frame-accurate replacement. Firing the pad that's playing restarts it.
//! A clip stays loaded after it stops, so firing it again is instant, and
//! the rundown's standby pad is loaded ahead.
//!
//! **Timing.** A pad starts `start_delay` frames after it's fired, on a
//! frame boundary of its output on the node's clock: long enough for the
//! command to reach the node and the clip to pre-roll, and the same for
//! every node, so outputs on different Macs can start together.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use stv_backend::OutputStatus;
use stv_backend::Program;
use stv_cluster::clock::first_frame_after;
use stv_cluster::discovery::{Browser, Discovered};
use stv_cluster::protocol::{
    ChannelConfig, DEFAULT_PORT, End, FileRef, Loaded, NodeEventKind, Probed, Request, Started,
};
use stv_cluster::{
    LinkError, LinkStatus, LocalLink, Media, Node, NodeClock, NodeConfig, NodeLink, RemoteLink,
    call,
};
use stv_engine::{FrameRate, Frames, TimecodeBase, VideoFormat};
use stv_media::{MediaError, MediaInfo};

use crate::log::{LogEntry, PlayLog, now};
use crate::show::{
    AtEnd, LayerDoc, MAX_OUTPUTS, NodeDoc, OutputDoc, PadDoc, RundownItem, Show, ShowError,
    THIS_MAC, resolve_file, seconds_to_frames,
};
use crate::undo::UndoHistory;

/// Players per layer (A/B), and per output.
const PER_LAYER: u32 = 2;
const PLAYERS: u32 = PER_LAYER * LayerDoc::ALL.len() as u32;
/// Frames each player decodes ahead.
const PREROLL_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub enum SessionError {
    Show(ShowError),
    Media(MediaError),
    /// A node refused, or couldn't be reached.
    Node(String),
    NoPad(u32),
    NothingStandingBy,
    /// Pads that can't be fired together.
    Together(String),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Show(e) => write!(f, "{e}"),
            Self::Media(e) => write!(f, "{e}"),
            Self::Node(e) => write!(f, "{e}"),
            Self::NoPad(slot) => write!(f, "pad {} is empty", slot + 1),
            Self::NothingStandingBy => write!(f, "nothing is standing by"),
            Self::Together(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<ShowError> for SessionError {
    fn from(e: ShowError) -> Self {
        Self::Show(e)
    }
}
impl From<MediaError> for SessionError {
    fn from(e: MediaError) -> Self {
        Self::Media(e)
    }
}

pub type Result<T> = std::result::Result<T, SessionError>;

/// A node error, naming the output.
fn node_error(output: &str, e: LinkError) -> SessionError {
    SessionError::Node(format!("{output}: {e}"))
}

/// What the session knows about one of the show's outputs.
struct OutputRt {
    doc: OutputDoc,
    /// What each player has loaded: the pad as it was when loaded (an
    /// edited pad is loaded again).
    players: Vec<Option<PadDoc>>,
    /// The link generation and config the channel was last set up with.
    configured: Option<(u64, ChannelConfig)>,
    error: Option<String>,
}

impl OutputRt {
    fn new(doc: OutputDoc) -> Self {
        Self {
            doc,
            players: vec![None; PLAYERS as usize],
            configured: None,
            error: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PadState {
    pub slot: u32,
    /// Index of the output it's on.
    pub output: usize,
    /// "playing", "held", "loaded" (ready to fire) or "idle".
    pub state: &'static str,
    pub position: Frames,
    pub length: Frames,
    /// Seconds left (when playing or held).
    pub remaining: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct OutputState {
    pub name: String,
    pub node: String,
    pub channel: u32,
    pub link: LinkStatus,
    /// None while the node can't be reached.
    pub status: Option<OutputStatus>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NodeState {
    pub name: String,
    pub address: Option<String>,
    /// Found on the network.
    pub discovered: bool,
    /// Added by address in the show.
    pub added: bool,
    /// Outputs of the show on it.
    pub outputs: Vec<String>,
    /// How the link is doing, if the show uses the node.
    pub link: Option<LinkStatus>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionStatus {
    pub name: String,
    pub path: Option<String>,
    pub dirty: bool,
    pub undo: Option<String>,
    pub redo: Option<String>,
    pub standby: Option<usize>,
    pub outputs: Vec<OutputState>,
    /// Pads that are loaded or on screen.
    pub pads: Vec<PadState>,
    pub nodes: Vec<NodeState>,
    pub log_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Problem {
    pub slot: Option<u32>,
    pub title: String,
    pub file: String,
    /// The node the problem is on, if it's about one.
    pub node: Option<String>,
    pub problem: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LibraryEntry {
    pub file: String,
    pub name: String,
    pub info: Option<MediaInfo>,
    /// Why it can't be played (missing, unreadable, wrong format).
    pub problems: Vec<String>,
    /// Pads that use it.
    pub pads: Vec<u32>,
}

/// The output a preview comes from, without the session's lock.
pub type PreviewSource = (Arc<dyn NodeLink>, u32);

pub struct Session {
    show: Show,
    path: Option<PathBuf>,
    dirty: bool,
    media: Arc<dyn Media>,
    local: Arc<Node>,
    links: HashMap<String, Arc<dyn NodeLink>>,
    browser: Option<Browser>,
    outputs: Vec<OutputRt>,
    standby: Option<usize>,
    history: UndoHistory,
    log: PlayLog,
}

fn channel_config(show: &Show) -> Result<ChannelConfig> {
    let format = show
        .video_format()
        .ok_or_else(|| ShowError::Invalid(format!("unknown format {}", show.video_format)))?;
    Ok(ChannelConfig {
        format: format.name(),
        keyed: show.keyed,
        audio_channels: show.audio_channels,
        players: PLAYERS,
        preroll_depth: PREROLL_DEPTH,
    })
}

/// A short, stable name for a pad as loaded (so a node reports what it
/// has, and an edited pad doesn't match).
fn pad_key(pad: &PadDoc) -> String {
    let json = serde_json::to_string(pad).unwrap_or_default();
    // FNV-1a.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in json.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{}:{h:016x}", pad.slot)
}

fn end_of(at_end: AtEnd) -> End {
    match at_end {
        AtEnd::Stop => End::Stop,
        AtEnd::Hold => End::Hold,
        AtEnd::Loop => End::Loop,
    }
}

impl Session {
    /// A session with "This Mac" playing to window outputs, finding other
    /// nodes on the network.
    pub fn new_window(show: Show, media: Arc<dyn Media>) -> Result<Session> {
        Self::new(show, media, NodeClock::Window, true)
    }

    /// A session whose outputs on "This Mac" have no clock: the caller
    /// renders frames with the returned [`Program`] of the first output
    /// (tests; see [`Session::local_node`] for the others).
    pub fn new_offline(show: Show, media: Arc<dyn Media>) -> Result<(Session, Program)> {
        let session = Self::new(show, media, NodeClock::Offline, false)?;
        let program = session
            .local
            .take_program(session.show.outputs[0].channel)
            .ok_or_else(|| SessionError::Node("the first output isn't on This Mac".into()))?;
        Ok((session, program))
    }

    pub fn new(
        show: Show,
        media: Arc<dyn Media>,
        clock: NodeClock,
        discover: bool,
    ) -> Result<Session> {
        show.validate()?;
        let local = Node::start(
            NodeConfig {
                name: THIS_MAC.into(),
                media_dirs: Vec::new(),
                clock,
            },
            Arc::clone(&media),
        );
        let mut session = Session {
            show,
            path: None,
            dirty: false,
            media,
            local,
            links: HashMap::new(),
            browser: discover.then(Browser::start),
            outputs: Vec::new(),
            standby: None,
            history: UndoHistory::default(),
            log: PlayLog::new(MAX_OUTPUTS * PLAYERS as usize),
        };
        session.sync_outputs();
        Ok(session)
    }

    /// The node inside this process ("This Mac").
    pub fn local_node(&self) -> &Arc<Node> {
        &self.local
    }

    pub fn show(&self) -> &Show {
        &self.show
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn format(&self) -> VideoFormat {
        self.show.video_format().unwrap_or(VideoFormat::Hd1080p5994)
    }

    fn rate(&self) -> FrameRate {
        self.format().frame_rate()
    }

    fn show_dir(&self) -> Option<&Path> {
        self.path.as_deref().and_then(Path::parent)
    }

    fn file_path(&self, file: &str) -> PathBuf {
        resolve_file(file, self.show_dir())
    }

    /// How a node finds a pad's file: where it is on this Mac, and its
    /// path relative to the show's folder.
    fn file_ref(&self, file: &str) -> FileRef {
        let path = self.file_path(file);
        let relative = self
            .show_dir()
            .and_then(|dir| path.strip_prefix(dir).ok())
            .map(|r| r.to_string_lossy().into_owned())
            .or_else(|| Path::new(file).is_relative().then(|| file.to_string()));
        FileRef {
            path: path.to_string_lossy().into_owned(),
            relative,
        }
    }

    // -----------------------------------------------------------------
    // Nodes and outputs
    // -----------------------------------------------------------------

    fn link(&self, node: &str) -> Option<Arc<dyn NodeLink>> {
        self.links.get(node).cloned()
    }

    fn output_link(&self, i: usize) -> Result<(Arc<dyn NodeLink>, u32, String)> {
        let rt = self
            .outputs
            .get(i)
            .ok_or_else(|| SessionError::Node(format!("no output {}", i + 1)))?;
        let link = self.link(&rt.doc.node).ok_or_else(|| {
            SessionError::Node(format!("{}: no node {}", rt.doc.name, rt.doc.node))
        })?;
        Ok((link, rt.doc.channel, rt.doc.name.clone()))
    }

    fn discovered(&self) -> Vec<Discovered> {
        self.browser
            .as_ref()
            .map(Browser::found)
            .unwrap_or_default()
    }

    /// Where a node is: added by address in the show, or found.
    fn node_address(&self, name: &str, found: &[Discovered]) -> Option<String> {
        if let Some(n) = self.show.nodes.iter().find(|n| n.name == name) {
            let a = n.address.trim();
            return Some(if a.contains(':') && !a.ends_with(']') {
                a.to_string()
            } else {
                format!("{a}:{DEFAULT_PORT}")
            });
        }
        found
            .iter()
            .find(|d| d.name == name)
            .map(|d| d.address.clone())
    }

    /// Makes the links and output records match the show's outputs.
    fn sync_outputs(&mut self) {
        let mut old: Vec<OutputRt> = std::mem::take(&mut self.outputs);
        for doc in self.show.outputs.clone() {
            let same = old
                .iter()
                .position(|o| o.doc.node == doc.node && o.doc.channel == doc.channel);
            let rt = match same {
                Some(i) => {
                    let mut rt = old.swap_remove(i);
                    rt.doc = doc;
                    rt
                }
                None => OutputRt::new(doc),
            };
            self.outputs.push(rt);
        }
        // Outputs no longer in the show: stop using them. This Mac's are
        // closed (nobody else uses them); other nodes keep theirs.
        for rt in old {
            if rt.doc.node == THIS_MAC {
                let _ = self.local.handle(Request::Close {
                    channel: rt.doc.channel,
                });
            }
        }
        let used: Vec<String> = self.outputs.iter().map(|o| o.doc.node.clone()).collect();
        self.links.retain(|name, _| used.contains(name));
        let found = self.discovered();
        for name in used {
            if self.links.contains_key(&name) {
                continue;
            }
            let link: Arc<dyn NodeLink> = if name == THIS_MAC {
                Arc::new(LocalLink::new(Arc::clone(&self.local)))
            } else {
                Arc::new(RemoteLink::new(&name, self.node_address(&name, &found)))
            };
            self.links.insert(name, link);
        }
        self.update_addresses();
        for i in 0..self.outputs.len() {
            let _ = self.configure(i);
        }
    }

    fn update_addresses(&self) {
        let found = self.discovered();
        for (name, link) in &self.links {
            if name != THIS_MAC {
                link.set_address(self.node_address(name, &found));
            }
        }
    }

    /// Sets up output `i` on its node if it isn't (new output, new
    /// format, or the node came back).
    fn configure(&mut self, i: usize) -> Result<()> {
        let (link, channel, name) = self.output_link(i)?;
        let generation = link.generation();
        if generation == 0 {
            let why = link
                .link_status()
                .error
                .unwrap_or_else(|| "connecting".into());
            self.outputs[i].error = Some(why.clone());
            return Err(SessionError::Node(format!("{name}: {why}")));
        }
        let config = channel_config(&self.show)?;
        let rt = &self.outputs[i];
        if rt.configured.as_ref() == Some(&(generation, config.clone())) {
            return Ok(());
        }
        let result: std::result::Result<bool, LinkError> = call(
            link.as_ref(),
            &Request::Configure {
                channel,
                config: config.clone(),
            },
        );
        let rt = &mut self.outputs[i];
        let reopened = match result {
            Ok(r) => r,
            Err(e) => {
                rt.error = Some(e.to_string());
                return Err(node_error(&name, e));
            }
        };
        rt.error = None;
        rt.configured = Some((generation, config));
        if !reopened {
            // The output was running already (the node came back, or we
            // did): find out what it has loaded. A remote node's status
            // was read just before the link reported in.
            let status = link.channel_status(channel);
            let pads = &self.show.pads;
            rt.players = (0..PLAYERS as usize)
                .map(|p| {
                    let key = status.as_ref()?.players.get(p)?.key.clone()?;
                    pads.iter().find(|pad| pad_key(pad) == key).cloned()
                })
                .collect();
        } else {
            // A new or reopened output is empty.
            rt.players = vec![None; PLAYERS as usize];
        }
        Ok(())
    }

    /// Where previews of output `i` come from, for showing them without
    /// the session's lock.
    pub fn preview_source(&self, i: usize) -> Option<PreviewSource> {
        let rt = self.outputs.get(i)?;
        Some((self.link(&rt.doc.node)?, rt.doc.channel))
    }

    // -----------------------------------------------------------------
    // Shows
    // -----------------------------------------------------------------

    /// Stops and unloads everything on every output.
    fn clear_outputs(&mut self) {
        self.close_log_entries();
        for i in 0..self.outputs.len() {
            let Ok((link, channel, _)) = self.output_link(i) else {
                continue;
            };
            for p in 0..PLAYERS {
                let _ = link.request(&Request::Stop { channel, player: p });
                if self.outputs[i].players[p as usize].take().is_some() {
                    let _ = link.request(&Request::Unload { channel, player: p });
                }
            }
        }
    }

    /// Replaces the show (open or new): stops everything, sets up its
    /// outputs, forgets undo history.
    fn replace_show(&mut self, show: Show, path: Option<PathBuf>) -> Result<()> {
        show.validate()?;
        self.clear_outputs();
        self.show = show;
        self.path = path;
        self.dirty = false;
        self.history = UndoHistory::default();
        self.standby = None;
        self.sync_outputs();
        Ok(())
    }

    pub fn new_show(&mut self, format: VideoFormat) -> Result<()> {
        self.replace_show(Show::new(format), None)
    }

    pub fn open_show(&mut self, path: &Path) -> Result<()> {
        let show = Show::load(path)?;
        self.replace_show(show, Some(path.to_path_buf()))
    }

    /// Saves to `path` (or where it was opened from).
    pub fn save_show(&mut self, path: Option<&Path>) -> Result<()> {
        let path = match path {
            Some(p) => p.to_path_buf(),
            None => self
                .path
                .clone()
                .ok_or_else(|| ShowError::Io("the show hasn't been saved yet".into()))?,
        };
        self.show.save(&path)?;
        self.path = Some(path);
        self.dirty = false;
        Ok(())
    }

    // -----------------------------------------------------------------
    // Edits (each one undoable)
    // -----------------------------------------------------------------

    /// Applies `edit` to a copy of the show; if the result is valid, it
    /// becomes the show and the old one is recorded for undo as `label`.
    fn edit(&mut self, label: &str, edit: impl FnOnce(&mut Show)) -> Result<()> {
        let mut show = self.show.clone();
        edit(&mut show);
        if show == self.show {
            return Ok(());
        }
        show.validate()?;
        let before = std::mem::replace(&mut self.show, show);
        self.after_change(&before);
        self.history.record(label, before);
        self.dirty = true;
        Ok(())
    }

    /// Follows up a change of the show from `before`.
    fn after_change(&mut self, before: &Show) {
        let format_changed = channel_config(before).ok() != channel_config(&self.show).ok();
        if format_changed {
            self.close_log_entries();
        }
        if format_changed || before.outputs != self.show.outputs || before.nodes != self.show.nodes
        {
            self.sync_outputs();
        }
        if self.standby.is_some_and(|i| i >= self.show.rundown.len()) {
            self.standby = None;
        }
    }

    pub fn set_pad(&mut self, pad: PadDoc) -> Result<()> {
        let label = if self.show.pad(pad.slot).is_some() {
            "Edit Pad"
        } else {
            "Add Pad"
        };
        self.edit(label, |s| s.set_pad(pad))
    }

    pub fn clear_pad(&mut self, slot: u32) -> Result<()> {
        self.edit("Clear Pad", |s| {
            s.clear_pad(slot);
        })
    }

    pub fn set_rundown(&mut self, items: Vec<RundownItem>) -> Result<()> {
        self.edit("Edit Rundown", |s| s.rundown = items)
    }

    pub fn set_name(&mut self, name: &str) -> Result<()> {
        self.edit("Rename Show", |s| s.name = name.to_string())
    }

    /// Banks (their names), pads per bank and grid columns. Pads beyond
    /// the new size are refused (clear them first).
    pub fn set_banks(&mut self, banks: Vec<String>, slots: u32, columns: u32) -> Result<()> {
        self.edit("Edit Banks", |s| {
            s.banks = banks;
            s.slots = slots;
            s.columns = columns;
        })
    }

    /// The house format, fill + key, and audio channels. Every output is
    /// reopened (everything stops).
    pub fn set_output_format(
        &mut self,
        format: VideoFormat,
        keyed: bool,
        channels: u16,
    ) -> Result<()> {
        self.edit("Change Output Format", |s| {
            s.video_format = format.name();
            s.keyed = keyed;
            s.audio_channels = channels;
        })
    }

    /// The outputs, nodes added by address, and the start delay. Pads on
    /// an output that's renamed follow it; pads on one that's removed
    /// move to the first.
    pub fn set_outputs(
        &mut self,
        outputs: Vec<OutputDoc>,
        nodes: Vec<NodeDoc>,
        start_delay: u32,
    ) -> Result<()> {
        let renamed: Vec<(String, String)> = self
            .show
            .outputs
            .iter()
            .filter_map(|old| {
                let new = outputs
                    .iter()
                    .find(|o| o.node == old.node && o.channel == old.channel)?;
                (new.name != old.name).then(|| (old.name.clone(), new.name.clone()))
            })
            .collect();
        self.edit("Edit Outputs", |s| {
            for pad in &mut s.pads {
                if let Some((_, new)) = renamed.iter().find(|(old, _)| *old == pad.output) {
                    pad.output = new.clone();
                }
                if !outputs.iter().any(|o| o.name == pad.output) {
                    pad.output = String::new();
                }
            }
            s.outputs = outputs;
            s.nodes = nodes;
            s.start_delay = start_delay;
        })
    }

    pub fn add_to_library(&mut self, files: &[String]) -> Result<usize> {
        let new: Vec<String> = files
            .iter()
            .filter(|f| !self.show.library.contains(f))
            .cloned()
            .collect();
        let added = new.len();
        self.edit("Add to Library", |s| s.library.extend(new))?;
        Ok(added)
    }

    pub fn remove_from_library(&mut self, file: &str) -> Result<()> {
        self.edit("Remove from Library", |s| s.library.retain(|f| f != file))
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.history.undo_label()
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.history.redo_label()
    }

    pub fn undo(&mut self) -> Result<Option<String>> {
        let Some((label, before)) = self.history.undo(self.show.clone()) else {
            return Ok(None);
        };
        let current = std::mem::replace(&mut self.show, before);
        self.after_change(&current);
        self.dirty = true;
        Ok(Some(label))
    }

    pub fn redo(&mut self) -> Result<Option<String>> {
        let Some((label, after)) = self.history.redo(self.show.clone()) else {
            return Ok(None);
        };
        let current = std::mem::replace(&mut self.show, after);
        self.after_change(&current);
        self.dirty = true;
        Ok(Some(label))
    }

    // -----------------------------------------------------------------
    // Playing
    // -----------------------------------------------------------------

    fn layer_players(layer: LayerDoc) -> [u32; 2] {
        let first = layer.index() as u32 * PER_LAYER;
        [first, first + 1]
    }

    fn pad(&self, slot: u32) -> Result<PadDoc> {
        self.show
            .pad(slot)
            .cloned()
            .ok_or(SessionError::NoPad(slot))
    }

    /// The player of output `i` that has `pad` loaded as it is now.
    fn player_with(&self, i: usize, pad: &PadDoc) -> Option<u32> {
        Self::layer_players(pad.layer)
            .into_iter()
            .find(|&p| self.outputs[i].players[p as usize].as_ref() == Some(pad))
    }

    /// Loads `pad` on output `i` (if it isn't) and returns its player.
    /// SLOW if the node hasn't used the file yet.
    fn load_pad(&mut self, i: usize, pad: &PadDoc) -> Result<u32> {
        if let Some(p) = self.player_with(i, pad) {
            return Ok(p);
        }
        self.configure(i)?;
        let (link, channel, name) = self.output_link(i)?;
        let loaded: Loaded = call(
            link.as_ref(),
            &Request::Load {
                channel,
                players: Self::layer_players(pad.layer).to_vec(),
                key: pad_key(pad),
                label: pad.title.clone(),
                file: self.file_ref(&pad.file),
                end: end_of(pad.at_end),
            },
        )
        .map_err(|e| node_error(&name, e))?;
        self.outputs[i].players[loaded.player as usize] = Some(pad.clone());
        Ok(loaded.player)
    }

    /// When each of `outputs` should start something fired now, on its
    /// node's clock: one instant, `start_delay` frames ahead, on a frame
    /// boundary of the first output that has a clock. With genlocked
    /// outputs that instant is a frame boundary on every node, and each
    /// node starts on the frame shown then. None for an output with no
    /// clock (it starts as soon as it can).
    fn start_times(&self, outputs: &[usize]) -> Vec<Option<i64>> {
        let rate = self.rate();
        let delay = i64::try_from(rate.frame_to_nanos(Frames::from(self.show.start_delay)))
            .unwrap_or(i64::MAX / 4);
        let now = Instant::now();
        let clocked: Vec<Option<(Arc<dyn NodeLink>, i64)>> = outputs
            .iter()
            .map(|&i| {
                let (link, channel, _) = self.output_link(i).ok()?;
                let timing = link.channel_status(channel)?.timing?;
                let node_now = link.node_time_at(now)?;
                Some((
                    link,
                    first_frame_after(timing, rate, node_now + delay).1 - node_now,
                ))
            })
            .collect();
        // The instant: the first clocked output's boundary.
        let Some(ahead) = clocked.iter().flatten().map(|(_, ahead)| *ahead).next() else {
            return vec![None; outputs.len()];
        };
        let target = now + Duration::from_nanos(u64::try_from(ahead).unwrap_or(0));
        clocked
            .into_iter()
            .map(|c| c.and_then(|(link, _)| link.node_time_at(target)))
            .collect()
    }

    /// Fires a pad: starts it `start_delay` frames from now, replacing
    /// what's on its layer on the same frame. Returns the output frame it
    /// starts on. Can be SLOW if the clip isn't loaded yet.
    pub fn fire(&mut self, slot: u32) -> Result<Frames> {
        Ok(self.fire_many(&[slot])?[0])
    }

    /// Fires pads together: each starts at the same instant on its own
    /// output (frame-locked across nodes when their outputs are
    /// genlocked), replacing what's on its layer. Pads must be on
    /// different layers or outputs. Returns each pad's start frame on its
    /// output. Every pad is tried; the first error is returned. SLOW if a
    /// clip isn't loaded yet (all are loaded before any starts).
    pub fn fire_many(&mut self, slots: &[u32]) -> Result<Vec<Frames>> {
        self.poll();
        let mut unique: Vec<u32> = Vec::new();
        for &s in slots {
            if !unique.contains(&s) {
                unique.push(s);
            }
        }
        let pads: Vec<PadDoc> = unique.iter().map(|&s| self.pad(s)).collect::<Result<_>>()?;
        self.show
            .check_together(&unique)
            .map_err(SessionError::Together)?;
        let mut plan = Vec::new();
        for pad in &pads {
            let i = self.show.output_of(pad);
            plan.push((i, self.load_pad(i, pad)?));
        }
        let mut outputs: Vec<usize> = Vec::new();
        for &(i, _) in &plan {
            if !outputs.contains(&i) {
                outputs.push(i);
            }
        }
        let times = self.start_times(&outputs);
        let rate = self.rate();
        let mut frames = Vec::new();
        let mut first_error = None;
        for (pad, &(i, player)) in pads.iter().zip(&plan) {
            let [a, b] = Self::layer_players(pad.layer);
            let other = if player == a { b } else { a };
            let at = outputs.iter().position(|&o| o == i).and_then(|k| times[k]);
            let result = self.output_link(i).and_then(|(link, channel, name)| {
                call::<Started>(
                    link.as_ref(),
                    &Request::Play {
                        channel,
                        player,
                        fade_in: seconds_to_frames(pad.fade_in, rate) as u32,
                        at,
                        replace: vec![other],
                    },
                )
                .map_err(|e| node_error(&name, e))
            });
            match result {
                Ok(started) => frames.push(started.frame),
                Err(e) => {
                    frames.push(0);
                    first_error.get_or_insert(e);
                }
            }
        }
        first_error.map_or(Ok(frames), Err)
    }

    /// Sends `request` for each player of output `i` that has a pad
    /// matching `which` loaded.
    fn each_loaded(
        &self,
        i: usize,
        which: impl Fn(u32, &PadDoc) -> bool,
        request: impl Fn(u32, u32) -> Request,
    ) -> Result<()> {
        let (link, channel, name) = self.output_link(i)?;
        for (p, pad) in self.outputs[i].players.iter().enumerate() {
            let p = p as u32;
            if pad.as_ref().is_some_and(|pad| which(p, pad)) {
                link.request(&request(channel, p))
                    .map_err(|e| node_error(&name, e))?;
            }
        }
        Ok(())
    }

    /// Stops a pad (with its fade-out) if it's on screen.
    pub fn stop(&mut self, slot: u32) -> Result<()> {
        self.poll();
        let pad = self.pad(slot)?;
        let frames = seconds_to_frames(pad.fade_out, self.rate()) as u32;
        let i = self.show.output_of(&pad);
        self.each_loaded(
            i,
            |_, p| p.slot == slot,
            |channel, player| Request::FadeOut {
                channel,
                player,
                frames,
            },
        )
    }

    /// The state of player `p` of output `i`, as last reported.
    fn player_state(&self, i: usize, p: u32) -> Option<String> {
        let (link, channel, _) = self.output_link(i).ok()?;
        let status = link.channel_status(channel)?;
        Some(status.output.players.get(p as usize)?.state.clone())
    }

    /// Holds or resumes a pad that's on screen.
    pub fn toggle_hold(&mut self, slot: u32) -> Result<()> {
        self.poll();
        let pad = self.pad(slot)?;
        let i = self.show.output_of(&pad);
        let states: Vec<Option<String>> = (0..PLAYERS).map(|p| self.player_state(i, p)).collect();
        self.each_loaded(
            i,
            |p, pad| {
                pad.slot == slot
                    && matches!(states[p as usize].as_deref(), Some("playing" | "held"))
            },
            |channel, player| match states[player as usize].as_deref() {
                Some("held") => Request::Resume { channel, player },
                _ => Request::Hold { channel, player },
            },
        )
    }

    /// Stops a layer, or everything, on every output, fading over
    /// `seconds`. Every output is tried; the first error is returned.
    pub fn stop_all(&mut self, layer: Option<LayerDoc>, seconds: f64) -> Result<()> {
        self.poll();
        let frames = seconds_to_frames(seconds, self.rate()) as u32;
        let players: Vec<u32> = LayerDoc::ALL
            .into_iter()
            .filter(|l| layer.is_none_or(|only| only == *l))
            .flat_map(Self::layer_players)
            .collect();
        let mut first_error = None;
        for i in 0..self.outputs.len() {
            let (link, channel, name) = match self.output_link(i) {
                Ok(x) => x,
                Err(e) => {
                    first_error.get_or_insert(e);
                    continue;
                }
            };
            for &player in &players {
                if let Err(e) = link.request(&Request::FadeOut {
                    channel,
                    player,
                    frames,
                }) {
                    first_error.get_or_insert(node_error(&name, e));
                    break;
                }
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    // -----------------------------------------------------------------
    // Rundown
    // -----------------------------------------------------------------

    pub fn standby(&self) -> Option<usize> {
        self.standby
    }

    /// Puts a rundown line on standby and loads its pad ahead, so GO is
    /// instant. Can be SLOW (loading).
    pub fn set_standby(&mut self, index: Option<usize>) -> Result<()> {
        self.standby = index.filter(|&i| i < self.show.rundown.len());
        self.preload_standby()
    }

    fn preload_standby(&mut self) -> Result<()> {
        let Some(item) = self.standby.and_then(|i| self.show.rundown.get(i)) else {
            return Ok(());
        };
        for slot in item.slots() {
            let pad = self.pad(slot)?;
            let i = self.show.output_of(&pad);
            if self.player_with(i, &pad).is_some() {
                continue;
            }
            // Only onto a free player: never over what's on screen.
            let (link, channel, _) = self.output_link(i)?;
            let free = link.channel_status(channel).is_some_and(|s| {
                Self::layer_players(pad.layer)
                    .iter()
                    .any(|&p| s.players.get(p as usize).is_some_and(|u| u.free))
            });
            if free {
                self.load_pad(i, &pad)?;
            }
        }
        Ok(())
    }

    /// Fires the standby line (all its pads together), moves standby to
    /// the next line and loads it. Returns the output frame its first pad
    /// starts on.
    pub fn go(&mut self) -> Result<Frames> {
        let index = self.standby.ok_or(SessionError::NothingStandingBy)?;
        let slots = self
            .show
            .rundown
            .get(index)
            .ok_or(SessionError::NothingStandingBy)?
            .slots();
        let at = self.fire_many(&slots)?[0];
        let next = index + 1;
        self.standby = (next < self.show.rundown.len()).then_some(next);
        // A failed preload shows up on GO; the fire itself worked.
        let _ = self.preload_standby();
        Ok(at)
    }

    // -----------------------------------------------------------------
    // Status, log, checks
    // -----------------------------------------------------------------

    /// Keeps up with the nodes: their addresses, setting up outputs on
    /// nodes that (re)appear, and what they played (for the play log).
    /// Called by the other methods; call it regularly too.
    pub fn poll(&mut self) {
        self.update_addresses();
        for i in 0..self.outputs.len() {
            let _ = self.configure(i);
        }
        let per_frame = self.rate().frames_to_seconds(1);
        let tc = TimecodeBase::for_rate(self.rate());
        for i in 0..self.outputs.len() {
            let Ok((link, channel, output)) = self.output_link(i) else {
                continue;
            };
            for event in link.take_events(channel) {
                let index = i * PLAYERS as usize + event.player as usize;
                match event.kind {
                    NodeEventKind::Started => {
                        let Some(pad) = self.outputs[i]
                            .players
                            .get(event.player as usize)
                            .cloned()
                            .flatten()
                        else {
                            continue;
                        };
                        let slots = self.show.slots.max(1);
                        let entry = LogEntry {
                            started: now(),
                            start_frame: event.frame,
                            start_timecode: tc.timecode(event.frame).to_string(),
                            frames: 0,
                            seconds: 0.0,
                            show: self.show.name.clone(),
                            slot: pad.slot,
                            bank: pad.slot / slots + 1,
                            pad: pad.slot % slots + 1,
                            title: pad.title.clone(),
                            file: pad.file.clone(),
                            layer: match pad.layer {
                                LayerDoc::Background => "background",
                                LayerDoc::Overlay => "overlay",
                            }
                            .into(),
                            output: output.clone(),
                            node: self.outputs[i].doc.node.clone(),
                            open: true,
                        };
                        self.log.start(index, entry, per_frame);
                    }
                    NodeEventKind::Stopped => {
                        self.log.stop(index, event.frame, per_frame);
                    }
                }
            }
        }
    }

    fn close_log_entries(&mut self) {
        let per_frame = self.rate().frames_to_seconds(1);
        for i in 0..self.outputs.len() {
            let frame = self
                .output_link(i)
                .ok()
                .and_then(|(link, channel, _)| link.channel_status(channel))
                .map_or(0, |s| s.output.frame);
            for p in 0..PLAYERS as usize {
                self.log.stop(i * PLAYERS as usize + p, frame, per_frame);
            }
        }
    }

    /// Folder for daily play log files (`YYYY-MM-DD.jsonl`, UTC days).
    pub fn set_log_dir(&mut self, dir: Option<PathBuf>) {
        self.log.dir = dir;
    }

    pub fn log_entries(&self) -> &[LogEntry] {
        self.log.entries()
    }

    pub fn clear_log(&mut self) {
        self.log.clear();
    }

    /// Nodes the show uses, added, or found on the network.
    pub fn nodes(&self) -> Vec<NodeState> {
        let found = self.discovered();
        let mut names: Vec<String> = vec![THIS_MAC.into()];
        let more = self
            .show
            .outputs
            .iter()
            .map(|o| &o.node)
            .chain(self.show.nodes.iter().map(|n| &n.name))
            .chain(found.iter().map(|d| &d.name));
        for name in more {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        names
            .into_iter()
            .map(|name| {
                let link = self.link(&name).map(|l| l.link_status());
                let discovered = found.iter().find(|d| d.name == name);
                NodeState {
                    address: if name == THIS_MAC {
                        None
                    } else {
                        self.node_address(&name, &found)
                    },
                    discovered: discovered.is_some(),
                    added: self.show.nodes.iter().any(|n| n.name == name),
                    outputs: self
                        .show
                        .outputs
                        .iter()
                        .filter(|o| o.node == name)
                        .map(|o| o.name.clone())
                        .collect(),
                    version: link
                        .as_ref()
                        .and_then(|l| l.version.clone())
                        .or_else(|| discovered.and_then(|d| d.version.clone())),
                    link,
                    name,
                }
            })
            .collect()
    }

    pub fn status(&mut self) -> SessionStatus {
        self.poll();
        let rate = self.rate();
        let mut outputs = Vec::new();
        let mut pads: Vec<PadState> = Vec::new();
        for (i, rt) in self.outputs.iter().enumerate() {
            let link = self.link(&rt.doc.node);
            let status = link
                .as_ref()
                .and_then(|l| l.channel_status(rt.doc.channel))
                .map(|s| s.output);
            if let Some(out) = &status {
                for (p, pad) in rt.players.iter().enumerate() {
                    let (Some(pad), Some(ps)) = (pad, out.players.get(p)) else {
                        continue;
                    };
                    let state = match ps.state.as_str() {
                        "playing" => "playing",
                        "held" => "held",
                        _ => "loaded",
                    };
                    let remaining = if state == "loaded" {
                        0.0
                    } else {
                        rate.frames_to_seconds(ps.length.saturating_sub(ps.position + 1))
                    };
                    let s = PadState {
                        slot: pad.slot,
                        output: i,
                        state,
                        position: ps.position,
                        length: ps.length,
                        remaining,
                    };
                    // A pad loaded on two players: report the one on screen.
                    match pads.iter_mut().find(|x| x.slot == pad.slot) {
                        Some(x) if x.state == "loaded" => *x = s,
                        Some(_) => {}
                        None => pads.push(s),
                    }
                }
            }
            outputs.push(OutputState {
                name: rt.doc.name.clone(),
                node: rt.doc.node.clone(),
                channel: rt.doc.channel,
                link: link.map_or_else(
                    || LinkStatus {
                        node: rt.doc.node.clone(),
                        state: "offline",
                        address: None,
                        version: None,
                        rtt_ms: None,
                        clock_error_ms: None,
                        error: Some("no link".into()),
                    },
                    |l| l.link_status(),
                ),
                status,
                error: rt.error.clone(),
            });
        }
        SessionStatus {
            name: self.show.name.clone(),
            path: self.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            dirty: self.dirty,
            undo: self.undo_label().map(str::to_string),
            redo: self.redo_label().map(str::to_string),
            standby: self.standby,
            outputs,
            pads,
            nodes: self.nodes(),
            log_error: self.log.last_error.clone(),
        }
    }

    /// Everything that would stop the show from playing, checked on the
    /// node of each pad's output: missing or unreadable files, clips that
    /// don't fit the format, copies that differ from this Mac's, nodes
    /// that can't be reached. SLOW (probes).
    pub fn preflight(&mut self) -> Vec<Problem> {
        self.poll();
        let format = self.format();
        let mut problems = Vec::new();
        for i in 0..self.outputs.len() {
            let pads: Vec<PadDoc> = self
                .show
                .pads
                .iter()
                .filter(|p| self.show.output_of(p) == i)
                .cloned()
                .collect();
            if pads.is_empty() {
                continue;
            }
            let node = self.outputs[i].doc.node.clone();
            let output = self.outputs[i].doc.name.clone();
            let probed: std::result::Result<Vec<Probed>, String> = self
                .output_link(i)
                .map_err(|e| e.to_string())
                .and_then(|(link, _, _)| {
                    let files = pads.iter().map(|p| self.file_ref(&p.file)).collect();
                    call(link.as_ref(), &Request::Probe { files }).map_err(|e| e.to_string())
                });
            let probed = match probed {
                Ok(p) => p,
                Err(e) => {
                    problems.push(Problem {
                        slot: None,
                        title: String::new(),
                        file: String::new(),
                        node: Some(node.clone()),
                        problem: format!("{output} can't be checked: {e}"),
                    });
                    continue;
                }
            };
            for (pad, found) in pads.iter().zip(probed) {
                let mut found_problems = match (&found.info, &found.error) {
                    (_, Some(e)) => vec![e.clone()],
                    (Some(info), None) => info.problems_for(format),
                    (None, None) => vec!["couldn't be read".into()],
                };
                if node != THIS_MAC
                    && let (Some(size), Some((ours, _))) = (
                        found.size,
                        self.media
                            .stamp(&self.file_path(&pad.file).to_string_lossy()),
                    )
                    && size != ours
                {
                    found_problems.push(format!(
                        "the copy on {node} isn't the same as this Mac's ({size} bytes, here {ours})"
                    ));
                }
                for problem in found_problems {
                    problems.push(Problem {
                        slot: Some(pad.slot),
                        title: pad.title.clone(),
                        file: pad.file.clone(),
                        node: Some(node.clone()),
                        problem,
                    });
                }
            }
        }
        if self.show.pads.is_empty() {
            problems.push(Problem {
                slot: None,
                title: String::new(),
                file: String::new(),
                node: None,
                problem: "the show has no pads".into(),
            });
        }
        problems
    }

    /// The show's media files on this Mac, with their properties. SLOW
    /// (probes).
    pub fn library(&mut self) -> Vec<LibraryEntry> {
        let format = self.format();
        let files = self.show.files();
        files
            .into_iter()
            .map(|file| {
                let path = self.file_path(&file);
                let (info, problems) = match self.media.probe(&path.to_string_lossy()) {
                    Ok(info) => {
                        let problems = info.problems_for(format);
                        (Some(info), problems)
                    }
                    Err(e) => (None, vec![e.to_string()]),
                };
                let pads = self
                    .show
                    .pads
                    .iter()
                    .filter(|p| p.file == file)
                    .map(|p| p.slot)
                    .collect();
                let name = Path::new(&file)
                    .file_name()
                    .map_or(file.clone(), |n| n.to_string_lossy().into_owned());
                LibraryEntry {
                    file,
                    name,
                    info,
                    problems,
                    pads,
                }
            })
            .collect()
    }
}
