//! A render node: the outputs on one Mac, driven by requests from the
//! operator app (over the network, or in the same process for "This Mac").
//!
//! The node keeps playing what it was told whatever happens to the
//! operator: requests only change what's scheduled. A housekeeping thread
//! reads each output's events (and re-cues stopped players) so the node
//! looks after itself with nobody connected.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime};

use stv_backend::{Output, OutputConfig, Program};
use stv_engine::{Clip, EventKind, PixelFormat, PlayerId, SourceId, Timeline, VideoFormat};
use stv_media::preroll::OpenSource;
use stv_media::{ClipAudio, MediaInfo};

use crate::media::Media;
use crate::protocol::{
    ChannelConfig, ChannelStatus, FileRef, Loaded, MAX_CHANNELS, NodeEvent, NodeEventKind,
    NodeInfo, NodeStatus, PROTOCOL_VERSION, PlayerUse, Probed, Request, Started, Timing,
};

/// Events kept per channel for operators that poll.
const KEPT_EVENTS: usize = 1024;
/// How often the housekeeping thread looks at the outputs.
const HOUSEKEEPING: Duration = Duration::from_millis(20);

/// How a node's outputs are clocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeClock {
    /// Window outputs on their own clocks (no card).
    Window,
    /// No clock: tests render frames with [`Node::take_program`].
    Offline,
}

#[derive(Debug, Clone)]
pub struct NodeConfig {
    pub name: String,
    /// Folders the node looks for media in.
    pub media_dirs: Vec<PathBuf>,
    pub clock: NodeClock,
}

/// A probed clip with its audio, kept so it loads quickly next time.
#[derive(Clone)]
struct CachedClip {
    stamp: Option<(u64, SystemTime)>,
    info: MediaInfo,
    audio: Arc<ClipAudio>,
}

#[derive(Default)]
struct EventLog {
    next: u64,
    items: VecDeque<NodeEvent>,
}

struct Channel {
    config: ChannelConfig,
    output: Mutex<Output>,
    keys: Mutex<Vec<Option<String>>>,
    events: Mutex<EventLog>,
}

pub struct Node {
    config: NodeConfig,
    epoch: Instant,
    media: Arc<dyn Media>,
    channels: Mutex<Vec<Option<Arc<Channel>>>>,
    cache: Mutex<HashMap<PathBuf, CachedClip>>,
    programs: Mutex<HashMap<u32, Program>>,
    stop: Arc<AtomicBool>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

type NodeResult<T> = Result<T, String>;

fn to_json<T: serde::Serialize>(value: T) -> NodeResult<serde_json::Value> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map_or(path.to_string(), |n| n.to_string_lossy().into_owned())
}

impl Node {
    /// Starts a node and its housekeeping thread (which ends when the
    /// node is dropped).
    pub fn start(config: NodeConfig, media: Arc<dyn Media>) -> Arc<Node> {
        let stop = Arc::new(AtomicBool::new(false));
        let node = Arc::new(Node {
            config,
            epoch: Instant::now(),
            media,
            channels: Mutex::new((0..MAX_CHANNELS).map(|_| None).collect()),
            cache: Mutex::new(HashMap::new()),
            programs: Mutex::new(HashMap::new()),
            stop: Arc::clone(&stop),
        });
        let weak: Weak<Node> = Arc::downgrade(&node);
        let _ = std::thread::Builder::new()
            .name("stv-node-housekeeping".into())
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match weak.upgrade() {
                        Some(node) => node.housekeeping(),
                        None => break,
                    }
                    std::thread::sleep(HOUSEKEEPING);
                }
            });
        node
    }

    pub fn name(&self) -> &str {
        &self.config.name
    }

    /// The node's clock: nanoseconds since it started.
    pub fn now(&self) -> i64 {
        self.time_at(Instant::now())
    }

    /// An instant on the node's clock (nanoseconds since it started).
    pub fn time_at(&self, t: Instant) -> i64 {
        i64::try_from(t.saturating_duration_since(self.epoch).as_nanos()).unwrap_or(i64::MAX)
    }

    fn to_instant(&self, ns: i64) -> Instant {
        self.epoch + Duration::from_nanos(u64::try_from(ns).unwrap_or(0))
    }

    pub fn info(&self) -> NodeInfo {
        NodeInfo {
            name: self.config.name.clone(),
            version: env!("CARGO_PKG_VERSION").into(),
            protocol: PROTOCOL_VERSION,
            max_channels: MAX_CHANNELS,
            media_dirs: self
                .config
                .media_dirs
                .iter()
                .map(|d| d.to_string_lossy().into_owned())
                .collect(),
            decklink: stv_backend::DECKLINK_SUPPORT,
            now: self.now(),
        }
    }

    fn channel(&self, channel: u32) -> NodeResult<Arc<Channel>> {
        lock(&self.channels)
            .get(channel as usize)
            .cloned()
            .flatten()
            .ok_or_else(|| format!("output {} isn't open on this node", channel + 1))
    }

    /// Answers a request (anything but a preview, which the server and
    /// links handle with [`Node::preview`]).
    pub fn handle(&self, request: Request) -> NodeResult<serde_json::Value> {
        match request {
            Request::Hello => to_json(self.info()),
            Request::Time => to_json(self.now()),
            Request::Configure { channel, config } => to_json(self.configure(channel, config)?),
            Request::Close { channel } => {
                if let Some(slot) = lock(&self.channels).get_mut(channel as usize) {
                    *slot = None;
                }
                lock(&self.programs).remove(&channel);
                to_json(())
            }
            Request::Load {
                channel,
                players,
                key,
                label,
                file,
                end,
            } => to_json(self.load(channel, &players, key, label, &file, end)?),
            Request::Play {
                channel,
                player,
                fade_in,
                at,
                replace,
            } => to_json(self.play(channel, player, fade_in, at, &replace)?),
            Request::FadeOut {
                channel,
                player,
                frames,
            } => self.with_output(channel, |o| o.fade_out(PlayerId(player), frames)),
            Request::Stop { channel, player } => {
                self.with_output(channel, |o| o.stop(PlayerId(player)))
            }
            Request::Hold { channel, player } => {
                self.with_output(channel, |o| o.hold(PlayerId(player)))
            }
            Request::Resume { channel, player } => {
                self.with_output(channel, |o| o.resume(PlayerId(player)).map(|_| ()))
            }
            Request::Unload { channel, player } => {
                let ch = self.channel(channel)?;
                lock(&ch.output)
                    .unload(PlayerId(player))
                    .map_err(|e| e.to_string())?;
                if let Some(k) = lock(&ch.keys).get_mut(player as usize) {
                    *k = None;
                }
                to_json(())
            }
            Request::Status { since } => to_json(self.status(&since)),
            Request::Probe { files } => {
                to_json(files.iter().map(|f| self.probe(f)).collect::<Vec<_>>())
            }
            Request::Preview { .. } => Err("previews are sent as pictures".into()),
        }
    }

    fn with_output(
        &self,
        channel: u32,
        f: impl FnOnce(&mut Output) -> Result<(), stv_backend::OutputError>,
    ) -> NodeResult<serde_json::Value> {
        let ch = self.channel(channel)?;
        f(&mut lock(&ch.output)).map_err(|e| e.to_string())?;
        to_json(())
    }

    /// Opens or reopens a channel; true if it was (re)opened, false if it
    /// was already running with that config.
    fn configure(&self, channel: u32, config: ChannelConfig) -> NodeResult<bool> {
        if channel >= MAX_CHANNELS {
            return Err(format!("this node has {MAX_CHANNELS} outputs at most"));
        }
        if let Ok(ch) = self.channel(channel)
            && ch.config == config
        {
            return Ok(false);
        }
        let format = VideoFormat::from_name(&config.format)
            .ok_or_else(|| format!("unknown format {}", config.format))?;
        let mut out = OutputConfig::new(format);
        out.keyed = config.keyed;
        out.audio_channels = config.audio_channels;
        out.players = config.players.max(1);
        out.preroll_depth = config.preroll_depth.max(2);
        // Close the old one first: its frames and threads go before the
        // new ones are made.
        if let Some(slot) = lock(&self.channels).get_mut(channel as usize) {
            *slot = None;
        }
        let output = match self.config.clock {
            NodeClock::Window => Output::open_window(out).map_err(|e| e.to_string())?,
            NodeClock::Offline => {
                let (output, program) =
                    Output::create(out, PixelFormat::Bgra8).map_err(|e| e.to_string())?;
                lock(&self.programs).insert(channel, program);
                output
            }
        };
        let ch = Channel {
            keys: Mutex::new(vec![None; out.players as usize]),
            config,
            output: Mutex::new(output),
            events: Mutex::new(EventLog::default()),
        };
        lock(&self.channels)[channel as usize] = Some(Arc::new(ch));
        Ok(true)
    }

    /// The program of an offline channel, for a test to render its frames.
    pub fn take_program(&self, channel: u32) -> Option<Program> {
        lock(&self.programs).remove(&channel)
    }

    /// Where the node finds `file`, if it does.
    pub fn resolve(&self, file: &FileRef) -> Option<PathBuf> {
        let mut candidates: Vec<PathBuf> = vec![PathBuf::from(&file.path)];
        for dir in &self.config.media_dirs {
            if let Some(rel) = &file.relative {
                candidates.push(dir.join(rel));
            }
            candidates.push(dir.join(file_name(&file.path)));
        }
        candidates
            .into_iter()
            .find(|p| self.media.exists(&p.to_string_lossy()))
    }

    /// A clip's properties and audio, probed once per version of the
    /// file. SLOW the first time.
    fn clip(&self, path: &Path) -> NodeResult<CachedClip> {
        let p = path.to_string_lossy();
        let stamp = self.media.stamp(&p);
        if let Some(c) = lock(&self.cache).get(path)
            && c.stamp == stamp
        {
            return Ok(c.clone());
        }
        let info = self.media.probe(&p).map_err(|e| e.to_string())?;
        let audio = if info.audio_channels > 0 {
            self.media
                .open(&p, PixelFormat::Bgra8)
                .and_then(|mut d| d.read_audio())
                .map_err(|e| e.to_string())?
        } else {
            ClipAudio::default()
        };
        let clip = CachedClip {
            stamp,
            info,
            audio: Arc::new(audio),
        };
        lock(&self.cache).insert(path.to_path_buf(), clip.clone());
        Ok(clip)
    }

    fn load(
        &self,
        channel: u32,
        players: &[u32],
        key: String,
        label: String,
        file: &FileRef,
        end: crate::protocol::End,
    ) -> NodeResult<Loaded> {
        let ch = self.channel(channel)?;
        let first = *players.first().ok_or("no players to load on")?;
        let path = self
            .resolve(file)
            .ok_or_else(|| format!("{} isn't on this node", file_name(&file.path)))?;
        let found = path.to_string_lossy().into_owned();
        {
            let keys = lock(&ch.keys);
            if let Some(&p) = players
                .iter()
                .find(|&&p| keys.get(p as usize).cloned().flatten().as_deref() == Some(&key))
            {
                return Ok(Loaded {
                    player: p,
                    reused: true,
                    path: found,
                });
            }
        }
        let player = {
            let mut out = lock(&ch.output);
            players
                .iter()
                .copied()
                .find(|&p| out.is_free(PlayerId(p)))
                .unwrap_or(first)
        };
        let clip = self.clip(&path)?;
        let format = lock(&ch.output).config().format;
        let problems = clip.info.problems_for(format);
        if !problems.is_empty() {
            return Err(format!("{} {}", file_name(&file.path), problems.join("; ")));
        }
        let timeline = Timeline::builder()
            .clip(Clip::new(SourceId(0), clip.info.frames))
            .end_action(end.end_action())
            .build()
            .map_err(|e| e.to_string())?;
        let spec = lock(&ch.output).spec();
        let media = Arc::clone(&self.media);
        let pixel = spec.pixel;
        let open_path = found.clone();
        let open: OpenSource = Box::new(move |_| media.open(&open_path, pixel));
        let prepared = spec.prepare(timeline, vec![(SourceId(0), clip.audio)], open, Some(label));
        lock(&ch.output)
            .load_prepared(PlayerId(player), prepared)
            .map_err(|e| e.to_string())?;
        if let Some(k) = lock(&ch.keys).get_mut(player as usize) {
            *k = Some(key);
        }
        Ok(Loaded {
            player,
            reused: false,
            path: found,
        })
    }

    fn play(
        &self,
        channel: u32,
        player: u32,
        fade_in: u32,
        at: Option<i64>,
        replace: &[u32],
    ) -> NodeResult<Started> {
        let ch = self.channel(channel)?;
        let mut out = lock(&ch.output);
        let frame = at.and_then(|ns| out.frame_at(self.to_instant(ns)));
        let mut replaced: Vec<PlayerId> = replace
            .iter()
            .filter(|&&p| p != player)
            .map(|&p| PlayerId(p))
            .collect();
        replaced.retain(|&p| !out.is_free(p));
        let first = replaced.first().map(|&p| (p, 0));
        let start = out
            .play_at(PlayerId(player), fade_in, first, frame)
            .map_err(|e| e.to_string())?;
        for &p in replaced.iter().skip(1) {
            out.stop_at(p, start.frame, 0).map_err(|e| e.to_string())?;
        }
        Ok(Started {
            frame: start.frame,
            late: start.late,
            at: out.frame_time(start.frame).map(|t| self.time_at(t)),
        })
    }

    fn probe(&self, file: &FileRef) -> Probed {
        let Some(path) = self.resolve(file) else {
            return Probed {
                path: None,
                info: None,
                size: None,
                error: Some(format!("{} isn't on this node", file_name(&file.path))),
            };
        };
        let p = path.to_string_lossy().into_owned();
        let size = self.media.stamp(&p).map(|(size, _)| size);
        match self.clip_info(&path) {
            Ok(info) => Probed {
                path: Some(p),
                info: Some(info),
                size,
                error: None,
            },
            Err(e) => Probed {
                path: Some(p),
                info: None,
                size,
                error: Some(e),
            },
        }
    }

    /// Probes without reading audio (cached if it was loaded).
    fn clip_info(&self, path: &Path) -> NodeResult<MediaInfo> {
        let p = path.to_string_lossy();
        let stamp = self.media.stamp(&p);
        if let Some(c) = lock(&self.cache).get(path)
            && c.stamp == stamp
        {
            return Ok(c.info.clone());
        }
        self.media.probe(&p).map_err(|e| e.to_string())
    }

    fn open_channels(&self) -> Vec<(u32, Arc<Channel>)> {
        lock(&self.channels)
            .iter()
            .enumerate()
            .filter_map(|(i, c)| c.clone().map(|c| (i as u32, c)))
            .collect()
    }

    /// Moves each output's events into the channel's log.
    fn drain(ch: &Channel) {
        let events = lock(&ch.output).take_events();
        if events.is_empty() {
            return;
        }
        let mut log = lock(&ch.events);
        for e in events {
            let (kind, player) = match e.kind {
                EventKind::Started { player, .. } => (NodeEventKind::Started, player),
                EventKind::Stopped { player } => (NodeEventKind::Stopped, player),
                _ => continue,
            };
            let seq = log.next;
            log.next += 1;
            log.items.push_back(NodeEvent {
                seq,
                frame: e.frame,
                player: player.0,
                kind,
            });
            if log.items.len() > KEPT_EVENTS {
                log.items.pop_front();
            }
        }
    }

    fn housekeeping(&self) {
        for (_, ch) in self.open_channels() {
            Self::drain(&ch);
        }
    }

    /// Every open channel's status, with its events from the sequence
    /// number given for it on (all kept events for channels not named).
    pub fn status(&self, since: &[(u32, u64)]) -> NodeStatus {
        let channels = self
            .open_channels()
            .into_iter()
            .map(|(i, ch)| {
                Self::drain(&ch);
                let after = since.iter().find(|(c, _)| *c == i).map_or(0, |&(_, s)| s);
                self.channel_status(i, &ch, after)
            })
            .collect();
        NodeStatus {
            now: self.now(),
            channels,
        }
    }

    fn channel_status(&self, index: u32, ch: &Channel, after: u64) -> ChannelStatus {
        let mut out = lock(&ch.output);
        let output = out.status();
        let frame = out.frame();
        let timing = out.frame_time(frame).map(|t| Timing {
            frame,
            at: self.time_at(t),
        });
        let keys = lock(&ch.keys).clone();
        let players = keys
            .into_iter()
            .enumerate()
            .map(|(p, key)| PlayerUse {
                key,
                free: out.is_free(PlayerId(p as u32)),
            })
            .collect();
        drop(out);
        let log = lock(&ch.events);
        ChannelStatus {
            channel: index,
            config: ch.config.clone(),
            output,
            timing,
            players,
            events: log
                .items
                .iter()
                .filter(|e| e.seq >= after)
                .cloned()
                .collect(),
            next: log.next,
        }
    }

    /// Copies a channel's newest picture into `dst` (`width * height * 4`
    /// bytes of BGRA, keyed over black). False if there's none.
    pub fn preview(&self, channel: u32, dst: &mut [u8], width: u32, height: u32) -> bool {
        match self.channel(channel) {
            Ok(ch) => lock(&ch.output).preview(dst, width, height),
            Err(_) => false,
        }
    }

    /// When output frame `frame` of a channel is shown, on the node's
    /// clock (tests and diagnostics).
    pub fn frame_time(&self, channel: u32, frame: stv_engine::Frames) -> Option<i64> {
        let ch = self.channel(channel).ok()?;
        let t = lock(&ch.output).frame_time(frame)?;
        Some(self.time_at(t))
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
