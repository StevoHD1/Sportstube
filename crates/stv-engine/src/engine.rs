use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::render::{LoadedTimeline, Renderer};
use crate::{Frames, MarkerId, Timeline, VideoFormat};

/// One of an output's players. Each holds one timeline with its own
/// transport and fade. Players are layered by id: a higher id is on top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlayerId(pub u32);

/// Settings for one engine (one output).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineConfig {
    pub format: VideoFormat,
    /// Number of players. Fixed for the life of the engine so the output
    /// thread never allocates.
    pub players: u32,
    /// Capacity of the controller → output command queue.
    pub command_capacity: usize,
    /// Capacity of the output → controller event queue.
    pub event_capacity: usize,
}

impl EngineConfig {
    pub fn new(format: VideoFormat) -> Self {
        Self {
            format,
            players: 32,
            command_capacity: 1024,
            event_capacity: 4096,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    InvalidConfig(&'static str),
    /// The command queue is full: the output thread is not running or has
    /// fallen far behind. The command was not sent.
    QueueFull,
    InvalidPlayer(PlayerId),
    /// A marker acts on a player this engine doesn't have.
    MarkerTargetsMissingPlayer(MarkerId),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(why) => write!(f, "invalid engine config: {why}"),
            Self::QueueFull => write!(f, "engine command queue is full"),
            Self::InvalidPlayer(p) => write!(f, "player {} does not exist", p.0),
            Self::MarkerTargetsMissingPlayer(m) => {
                write!(f, "marker {} acts on a player that does not exist", m.0)
            }
        }
    }
}

impl std::error::Error for EngineError {}

/// Something that happened on the output thread, on output frame `frame`.
/// `Copy`, so sending one never allocates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    /// The output frame it happened on (the frame being prepared when it
    /// happened, as passed to [`Renderer::tick`]).
    pub frame: Frames,
    pub kind: EventKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    TimelineLoaded {
        player: PlayerId,
    },
    /// Started playing at timeline `position` (this frame shows it).
    Started {
        player: PlayerId,
        position: Frames,
    },
    /// Frozen on `position` (still on screen).
    Held {
        player: PlayerId,
        position: Frames,
    },
    /// Left the screen.
    Stopped {
        player: PlayerId,
    },
    Seeked {
        player: PlayerId,
        position: Frames,
    },
    MarkerReached {
        player: PlayerId,
        marker: MarkerId,
        position: Frames,
    },
    /// Played past the end of the timeline (then stopped, froze or looped
    /// as its [`crate::EndAction`] says).
    ReachedEnd {
        player: PlayerId,
    },
    /// A `Start` marker on `by` started or restarted `player`.
    Triggered {
        player: PlayerId,
        by: PlayerId,
    },
    /// A timed start arrived after its frame and started `late` frames
    /// late.
    LateStart {
        player: PlayerId,
        late: Frames,
    },
}

/// How [`Controller::start`] starts a player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Start {
    /// Rewind to the start first (firing a pad). Otherwise play from the
    /// playhead (resume).
    pub from_top: bool,
    /// Output frame to start on; `None` = the next frame prepared.
    pub at: Option<Frames>,
    /// Fade in over this many frames (0 = cut).
    pub fade_in: u32,
}

impl Start {
    /// Play from the playhead, now, with a cut.
    pub const RESUME: Self = Self {
        from_top: false,
        at: None,
        fade_in: 0,
    };
    /// Play from the top, now, with a cut.
    pub const RESTART: Self = Self {
        from_top: true,
        at: None,
        fade_in: 0,
    };

    pub fn at(mut self, frame: Frames) -> Self {
        self.at = Some(frame);
        self
    }

    pub fn fade_in(mut self, frames: u32) -> Self {
        self.fade_in = frames;
        self
    }
}

pub(crate) enum Command {
    Load(PlayerId, Box<LoadedTimeline>),
    Unload(PlayerId),
    Start(PlayerId, Start),
    Hold(PlayerId),
    Stop(PlayerId),
    /// Stop (fading over the frames given) on an output frame.
    StopAt(PlayerId, Frames, u32),
    Seek(PlayerId, Frames),
    Release(PlayerId),
    FadeOut(PlayerId, u32),
    StopAll {
        fade: u32,
    },
}

/// Heap objects the output thread is done with, freed on the control side.
pub(crate) enum Garbage {
    // Held only so it is dropped on the control thread.
    #[allow(dead_code)]
    Timeline(Box<LoadedTimeline>),
}

/// A player's state as the UI sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayState {
    /// Off screen.
    Stopped,
    Playing,
    /// Frozen on a frame, on screen.
    Held,
}

impl PlayState {
    pub(crate) fn to_u8(self) -> u8 {
        self as u8
    }

    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Playing,
            2 => Self::Held,
            _ => Self::Stopped,
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct PlayerShared {
    pub state: AtomicU8,
    pub position: AtomicU64,
    /// Playing with an unreleased vamp ahead.
    pub vamping: AtomicBool,
}

/// What the output thread publishes for the UI without messaging.
#[derive(Debug)]
pub(crate) struct Shared {
    pub players: Box<[PlayerShared]>,
    /// Last output frame prepared.
    pub frame: AtomicU64,
    pub dropped_events: AtomicU64,
    /// Cross-player marker actions beyond the per-frame limit.
    pub dropped_actions: AtomicU64,
    pub leaked_garbage: AtomicU64,
}

/// Creates engines.
pub struct Engine;

impl Engine {
    /// Creates a connected controller / renderer pair. Move the renderer to
    /// the output thread; keep the controller on the control thread.
    pub fn create(config: EngineConfig) -> Result<(Controller, Renderer), EngineError> {
        if config.players == 0 {
            return Err(EngineError::InvalidConfig("players must be non-zero"));
        }
        if config.command_capacity == 0 || config.event_capacity == 0 {
            return Err(EngineError::InvalidConfig(
                "queue capacities must be non-zero",
            ));
        }
        let (cmd_tx, cmd_rx) = RingBuffer::new(config.command_capacity);
        let (evt_tx, evt_rx) = RingBuffer::new(config.event_capacity);
        // Each command produces at most one piece of garbage, and the
        // controller collects garbage before every send, so a garbage queue
        // as large as the command queue cannot overflow.
        let (gc_tx, gc_rx) = RingBuffer::new(config.command_capacity);
        let shared = Arc::new(Shared {
            players: (0..config.players)
                .map(|_| PlayerShared::default())
                .collect(),
            frame: AtomicU64::new(0),
            dropped_events: AtomicU64::new(0),
            dropped_actions: AtomicU64::new(0),
            leaked_garbage: AtomicU64::new(0),
        });
        let controller = Controller {
            config,
            commands: cmd_tx,
            events: evt_rx,
            garbage: gc_rx,
            shared: Arc::clone(&shared),
        };
        let renderer = Renderer::new(config, cmd_rx, evt_tx, gc_tx, shared);
        Ok((controller, renderer))
    }
}

/// Control-thread handle to an engine.
pub struct Controller {
    config: EngineConfig,
    commands: Producer<Command>,
    events: Consumer<Event>,
    garbage: Consumer<Garbage>,
    shared: Arc<Shared>,
}

impl Controller {
    pub fn config(&self) -> EngineConfig {
        self.config
    }

    fn check(&self, player: PlayerId) -> Result<(), EngineError> {
        if player.0 < self.config.players {
            Ok(())
        } else {
            Err(EngineError::InvalidPlayer(player))
        }
    }

    fn send(&mut self, command: Command) -> Result<(), EngineError> {
        self.collect_garbage();
        self.commands
            .push(command)
            .map_err(|_| EngineError::QueueFull)
    }

    fn send_to(&mut self, player: PlayerId, command: Command) -> Result<(), EngineError> {
        self.check(player)?;
        self.send(command)
    }

    /// Loads a timeline into a player, replacing what it held. The player
    /// stops (leaves the screen) and rewinds.
    pub fn load(&mut self, player: PlayerId, timeline: Timeline) -> Result<(), EngineError> {
        self.check(player)?;
        for m in timeline.markers() {
            if let Some(target) = m.action.targets_player()
                && self.check(target).is_err()
            {
                return Err(EngineError::MarkerTargetsMissingPlayer(m.id));
            }
        }
        let loaded = Box::new(LoadedTimeline::new(timeline));
        self.send(Command::Load(player, loaded))
    }

    /// Empties a player.
    pub fn unload(&mut self, player: PlayerId) -> Result<(), EngineError> {
        self.send_to(player, Command::Unload(player))
    }

    /// Starts a player (see [`Start`]). Firing a pad is
    /// `start(p, Start::RESTART)`.
    pub fn start(&mut self, player: PlayerId, how: Start) -> Result<(), EngineError> {
        self.send_to(player, Command::Start(player, how))
    }

    /// Freezes a player on its current frame, keeping it on screen.
    pub fn hold(&mut self, player: PlayerId) -> Result<(), EngineError> {
        self.send_to(player, Command::Hold(player))
    }

    /// Takes a player off screen (a cut) and rewinds it.
    pub fn stop(&mut self, player: PlayerId) -> Result<(), EngineError> {
        self.send_to(player, Command::Stop(player))
    }

    /// Takes a player off screen on output frame `at` exactly, fading
    /// out over `fade` frames from there (0 = a cut). With a timed start of
    /// another player on the same frame, that's a frame-accurate
    /// replacement. A later start or stop of this player cancels it.
    pub fn stop_at(&mut self, player: PlayerId, at: Frames, fade: u32) -> Result<(), EngineError> {
        self.send_to(player, Command::StopAt(player, at, fade))
    }

    /// Moves a player's playhead. Markers exactly at the new position do
    /// not fire.
    pub fn seek(&mut self, player: PlayerId, position: Frames) -> Result<(), EngineError> {
        self.send_to(player, Command::Seek(player, position))
    }

    /// Releases a player from its vamp: it continues past the vamp's loop
    /// marker the next time it reaches it.
    pub fn release(&mut self, player: PlayerId) -> Result<(), EngineError> {
        self.send_to(player, Command::Release(player))
    }

    /// Fades a player out over `frames` frames, then stops it.
    pub fn fade_out(&mut self, player: PlayerId, frames: u32) -> Result<(), EngineError> {
        self.send_to(player, Command::FadeOut(player, frames))
    }

    /// Fades every player on screen out over `fade` frames (0 = cut) and
    /// stops them.
    pub fn stop_all(&mut self, fade: u32) -> Result<(), EngineError> {
        self.send(Command::StopAll { fade })
    }

    /// Next event from the output thread, if any.
    pub fn poll_event(&mut self) -> Option<Event> {
        self.events.pop().ok()
    }

    /// Frees objects the output thread has finished with. Called before
    /// each command; the UI should also call it on its refresh timer.
    pub fn collect_garbage(&mut self) -> usize {
        let mut n = 0;
        while self.garbage.pop().is_ok() {
            n += 1;
        }
        n
    }

    fn player(&self, player: PlayerId) -> Option<&PlayerShared> {
        self.shared.players.get(player.0 as usize)
    }

    /// A player's playhead as of the last frame prepared (0 if invalid).
    pub fn position(&self, player: PlayerId) -> Frames {
        self.player(player)
            .map_or(0, |p| p.position.load(Ordering::Relaxed))
    }

    pub fn state(&self, player: PlayerId) -> PlayState {
        self.player(player).map_or(PlayState::Stopped, |p| {
            PlayState::from_u8(p.state.load(Ordering::Relaxed))
        })
    }

    /// Playing with an unreleased vamp ahead.
    pub fn is_vamping(&self, player: PlayerId) -> bool {
        self.player(player)
            .is_some_and(|p| p.vamping.load(Ordering::Relaxed))
    }

    /// The last output frame prepared.
    pub fn frame(&self) -> Frames {
        self.shared.frame.load(Ordering::Relaxed)
    }

    /// Events dropped because the event queue was full. Should stay zero.
    pub fn dropped_events(&self) -> u64 {
        self.shared.dropped_events.load(Ordering::Relaxed)
    }

    /// Cross-player marker actions dropped because more than 256 fired on
    /// one frame. Should stay zero.
    pub fn dropped_actions(&self) -> u64 {
        self.shared.dropped_actions.load(Ordering::Relaxed)
    }

    /// Objects leaked (rather than freed on the output thread) because the
    /// garbage queue was full. Should always be zero.
    pub fn leaked_garbage(&self) -> u64 {
        self.shared.leaked_garbage.load(Ordering::Relaxed)
    }
}
