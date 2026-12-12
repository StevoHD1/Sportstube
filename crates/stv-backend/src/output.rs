//! An output, from the control side: load clips onto players, play them,
//! read status and the picture.
//!
//! It owns the engine's [`Controller`], a pre-roll per loaded player and
//! the clock that drives the output thread. Starts are timed a few frames
//! ahead so the pre-roll has the first frames ready: from the top of a
//! clip that isn't on screen, its pre-roll was already cued (on load and
//! after every stop), so the lead is short.

use std::path::Path as FsPath;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use stv_engine::{
    Clip, Controller, EndAction, Engine, EngineConfig, EngineError, Event, EventKind, FrameDesc,
    Frames, PathStart, PixelFormat, PlayState, PlayerId, SourceId, Start, TimecodeBase, Timeline,
    VideoFormat,
};
use stv_media::preroll::{OpenSource, Preroll, PrerollConfig, PrerollReader};
use stv_media::{ClipAudio, MediaError, MediaInfo};

use crate::program::{OutputStats, PlayerMedia, Program, ProgramControl};
use crate::window::{PreviewFrames, RenderedFrame, WindowClock};

/// Frames between a GO and the start, when the pre-roll is ready.
pub const LEAD_FRAMES: Frames = 3;
/// Before a start, wait for this many frames to be decoded…
const READY_FRAMES: u64 = 2;
/// …but no longer than this.
const READY_WAIT: std::time::Duration = std::time::Duration::from_millis(500);
/// Events kept for `take_events` (older ones are dropped if nobody reads).
const MAX_EVENTS: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputConfig {
    pub format: VideoFormat,
    /// Fill + key (BGRA) rather than fill only (v210).
    pub keyed: bool,
    /// Embedded audio channels, 2 to 16.
    pub audio_channels: u16,
    pub players: u32,
    /// Frames each player decodes ahead.
    pub preroll_depth: usize,
}

impl OutputConfig {
    pub fn new(format: VideoFormat) -> Self {
        Self {
            format,
            keyed: false,
            audio_channels: 2,
            players: 4,
            preroll_depth: 8,
        }
    }

    /// The pixel format frames are decoded and output in.
    pub fn pixel(&self) -> PixelFormat {
        if self.keyed {
            PixelFormat::Bgra8
        } else {
            PixelFormat::V210
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputError {
    Engine(EngineError),
    Media(MediaError),
    /// The clip doesn't fit the output (size, rate or scan).
    Unfit(Vec<String>),
    /// Nothing is loaded on the player.
    NothingLoaded,
    /// Too many changes waiting for the output thread.
    Busy,
}

impl std::fmt::Display for OutputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Engine(e) => write!(f, "{e}"),
            Self::Media(e) => write!(f, "{e}"),
            Self::Unfit(p) => write!(f, "the clip {}", p.join("; ")),
            Self::NothingLoaded => write!(f, "nothing is loaded on that player"),
            Self::Busy => write!(f, "the output is busy; try again"),
        }
    }
}

impl std::error::Error for OutputError {}

impl From<EngineError> for OutputError {
    fn from(e: EngineError) -> Self {
        Self::Engine(e)
    }
}

impl From<MediaError> for OutputError {
    fn from(e: MediaError) -> Self {
        Self::Media(e)
    }
}

#[derive(Default)]
struct Slot {
    preroll: Option<Preroll>,
    timeline: Option<Arc<Timeline>>,
    name: Option<String>,
    /// The pre-roll is cued from the top and the player isn't on screen.
    ready_at_top: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerStatus {
    pub player: u32,
    pub clip: Option<String>,
    /// "stopped", "playing" or "held".
    pub state: String,
    pub position: Frames,
    pub length: Frames,
    pub vamping: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputStatus {
    pub format: String,
    pub keyed: bool,
    pub frame: Frames,
    pub timecode: String,
    pub rendered: u64,
    /// Frames the clock skipped (rendering fell behind).
    pub skipped: u64,
    /// Frames shown again because the next wasn't decoded in time.
    pub repeated: u64,
    /// Frames with a layer that had no picture at all.
    pub empty: u64,
    pub decoded: u64,
    pub decode_errors: u64,
    pub last_error: Option<String>,
    /// Peak levels of channels 1 and 2 since the last status.
    pub peaks: [f32; 2],
    pub players: Vec<PlayerStatus>,
}

/// Where a timed start landed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimedStart {
    /// The output frame it starts on.
    pub frame: Frames,
    /// Frames later than asked (0 when on time).
    pub late: Frames,
}

/// What a clip is prepared for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputSpec {
    pub format: VideoFormat,
    pub pixel: PixelFormat,
    pub preroll_depth: usize,
}

/// A clip ready to load: probed, its audio read and its pre-roll's frames
/// allocated. Preparing is slow, so it's done without holding the output.
pub struct PreparedClip {
    spec: OutputSpec,
    pub info: Option<MediaInfo>,
    timeline: Arc<Timeline>,
    audio: Vec<(SourceId, Arc<ClipAudio>)>,
    preroll: Preroll,
    reader: PrerollReader,
    name: Option<String>,
}

impl OutputSpec {
    /// Prepares a media file as a one-clip timeline. SLOW (reads the
    /// clip's audio).
    pub fn prepare_file(&self, path: &str, end: EndAction) -> Result<PreparedClip, OutputError> {
        let info = stv_media::probe(path)?;
        let problems = info.problems_for(self.format);
        if !problems.is_empty() {
            return Err(OutputError::Unfit(problems));
        }
        let pixel = self.pixel;
        let audio = if info.audio_channels > 0 {
            stv_media::open(path, pixel)?.read_audio()?
        } else {
            ClipAudio::default()
        };
        let timeline = Timeline::builder()
            .clip(Clip::new(SourceId(0), info.frames))
            .end_action(end)
            .build()
            .map_err(|e| OutputError::Media(MediaError::Open(e.to_string())))?;
        let owned = path.to_string();
        let open: OpenSource = Box::new(move |_| stv_media::open(&owned, pixel));
        let name = FsPath::new(path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        let mut clip = self.prepare(timeline, vec![(SourceId(0), Arc::new(audio))], open, name);
        clip.info = Some(info);
        Ok(clip)
    }

    /// Prepares a timeline; `open` opens its sources' decoders (on the
    /// pre-roll thread) and `audio` is their audio.
    pub fn prepare(
        &self,
        timeline: Timeline,
        audio: Vec<(SourceId, Arc<ClipAudio>)>,
        open: OpenSource,
        name: Option<String>,
    ) -> PreparedClip {
        let desc = FrameDesc {
            width: self.format.width(),
            height: self.format.height(),
            pixel: self.pixel,
        };
        let (preroll, reader) = Preroll::spawn(
            PrerollConfig {
                desc,
                depth: self.preroll_depth,
            },
            open,
        );
        PreparedClip {
            spec: *self,
            info: None,
            timeline: Arc::new(timeline),
            audio,
            preroll,
            reader,
            name,
        }
    }
}

/// An output with its engine, pre-rolls and clock.
pub struct Output {
    config: OutputConfig,
    pixel: PixelFormat,
    controller: Controller,
    program: ProgramControl,
    stats: Arc<OutputStats>,
    slots: Vec<Slot>,
    events: Vec<Event>,
    preview: Option<PreviewFrames>,
    /// When frame 0 was shown, for outputs on a clock.
    epoch: Option<Instant>,
    // Dropped last: stops the output thread after everything else.
    _clock: Option<WindowClock>,
}

impl Output {
    /// A window output (no card), on its own clock. It renders BGRA so the
    /// app can show it, whatever `config.keyed` says.
    pub fn open_window(config: OutputConfig) -> Result<Output, OutputError> {
        let (output, program) = Self::create(config, PixelFormat::Bgra8)?;
        let mut output = output;
        let (clock, preview) =
            WindowClock::start(program, config.format, Arc::clone(&output.stats));
        output.preview = Some(preview);
        output.epoch = Some(clock.epoch);
        output._clock = Some(clock);
        Ok(output)
    }

    /// An output without a clock: the caller renders frames with the
    /// returned [`Program`] (tests, and outputs that bring their own clock).
    pub fn create(
        config: OutputConfig,
        pixel: PixelFormat,
    ) -> Result<(Output, Program), OutputError> {
        let mut engine = EngineConfig::new(config.format);
        engine.players = config.players.max(1);
        let (controller, renderer) = Engine::create(engine)?;
        let (program, control) = Program::new(renderer, config.audio_channels.clamp(2, 16));
        let stats = Arc::clone(control.stats());
        let output = Output {
            config,
            pixel,
            controller,
            program: control,
            stats,
            slots: (0..engine.players).map(|_| Slot::default()).collect(),
            events: Vec::new(),
            preview: None,
            epoch: None,
            _clock: None,
        };
        Ok((output, program))
    }

    pub fn config(&self) -> OutputConfig {
        self.config
    }

    fn slot(&mut self, player: PlayerId) -> Result<&mut Slot, OutputError> {
        self.slots
            .get_mut(player.0 as usize)
            .ok_or(OutputError::Engine(EngineError::InvalidPlayer(player)))
    }

    /// What preparing a clip for this output needs (copy it out, then
    /// prepare without holding the output).
    pub fn spec(&self) -> OutputSpec {
        OutputSpec {
            format: self.config.format,
            pixel: self.pixel,
            preroll_depth: self.config.preroll_depth,
        }
    }

    /// Loads a media file as a one-clip timeline on `player`.
    pub fn load_file(
        &mut self,
        player: PlayerId,
        path: &str,
        end: EndAction,
    ) -> Result<MediaInfo, OutputError> {
        let prepared = self.spec().prepare_file(path, end)?;
        let info = prepared.info.clone();
        self.load_prepared(player, prepared)?;
        info.ok_or(OutputError::NothingLoaded)
    }

    /// Loads `timeline` on `player`; `open` opens its sources' decoders
    /// (on the pre-roll thread) and `audio` is their audio.
    pub fn load(
        &mut self,
        player: PlayerId,
        timeline: Timeline,
        audio: Vec<(SourceId, Arc<ClipAudio>)>,
        open: OpenSource,
        name: Option<String>,
    ) -> Result<(), OutputError> {
        let prepared = self.spec().prepare(timeline, audio, open, name);
        self.load_prepared(player, prepared)
    }

    /// Loads a prepared clip on `player`. Quick.
    pub fn load_prepared(
        &mut self,
        player: PlayerId,
        clip: PreparedClip,
    ) -> Result<(), OutputError> {
        self.update();
        self.slot(player)?;
        if clip.spec != self.spec() {
            return Err(OutputError::Media(MediaError::WrongFrame(
                "prepared for another output".into(),
            )));
        }
        let PreparedClip {
            timeline,
            audio,
            preroll,
            reader,
            name,
            ..
        } = clip;
        if !self
            .program
            .install(player, Some(PlayerMedia { reader, audio }))
        {
            return Err(OutputError::Busy);
        }
        self.controller.load(player, (*timeline).clone())?;
        preroll.cue_fresh(Arc::clone(&timeline), PathStart::TOP);
        let slot = self.slot(player)?;
        // The old pre-roll's thread stops here; its reader comes back
        // through the program's garbage.
        slot.preroll = Some(preroll);
        slot.timeline = Some(timeline);
        slot.name = name;
        slot.ready_at_top = true;
        Ok(())
    }

    /// Takes `player`'s clip off it.
    pub fn unload(&mut self, player: PlayerId) -> Result<(), OutputError> {
        self.slot(player)?;
        self.controller.unload(player)?;
        if !self.program.install(player, None) {
            return Err(OutputError::Busy);
        }
        *self.slot(player)? = Slot::default();
        Ok(())
    }

    /// Plays `player` from the top (a GO). Returns the output frame it
    /// starts on.
    pub fn play(&mut self, player: PlayerId, fade_in: u32) -> Result<Frames, OutputError> {
        self.play_replacing(player, fade_in, None)
    }

    /// Plays `player` from the top and takes `replaced` (with its fade-out
    /// frames) off on the same frame: a frame-accurate replacement on a
    /// layer. Returns the output frame it starts on.
    pub fn play_replacing(
        &mut self,
        player: PlayerId,
        fade_in: u32,
        replaced: Option<(PlayerId, u32)>,
    ) -> Result<Frames, OutputError> {
        Ok(self.play_at(player, fade_in, replaced, None)?.frame)
    }

    /// Like [`play_replacing`](Self::play_replacing), starting on output
    /// frame `at` (if given). A frame too soon for the pre-roll is moved
    /// to the first possible one, and the start says by how much.
    pub fn play_at(
        &mut self,
        player: PlayerId,
        fade_in: u32,
        replaced: Option<(PlayerId, u32)>,
        at: Option<Frames>,
    ) -> Result<TimedStart, OutputError> {
        self.update();
        let on_screen = self.controller.state(player) != PlayState::Stopped;
        let i = player.0 as usize;
        self.slot(player)?;
        {
            let slot = &mut self.slots[i];
            let (Some(preroll), Some(timeline)) = (&slot.preroll, &slot.timeline) else {
                return Err(OutputError::NothingLoaded);
            };
            if !on_screen {
                if !slot.ready_at_top {
                    preroll.cue_fresh(Arc::clone(timeline), PathStart::TOP);
                }
                // Usually ready already (cued on load and after each
                // stop); right after a load, give the decoder a moment.
                preroll.wait_ready(READY_FRAMES, READY_WAIT);
            }
        }
        let now = self.controller.frame();
        // Restarting: the old path keeps playing until the start frame,
        // and the new one is decoded behind it, so it needs longer.
        let earliest = now
            + if on_screen {
                LEAD_FRAMES * 2
            } else {
                LEAD_FRAMES
            };
        let wanted = at.unwrap_or(earliest);
        let start = wanted.max(earliest);
        let slot = &mut self.slots[i];
        if on_screen && let (Some(preroll), Some(timeline)) = (&slot.preroll, &slot.timeline) {
            preroll.cue_switch(Arc::clone(timeline), PathStart::TOP, start - now);
        }
        slot.ready_at_top = false;
        self.controller
            .start(player, Start::RESTART.fade_in(fade_in).at(start))?;
        if let Some((other, fade)) = replaced
            && other != player
        {
            self.controller.stop_at(other, start, fade)?;
        }
        Ok(TimedStart {
            frame: start,
            late: start - wanted,
        })
    }

    /// When output frame `frame` is shown, for outputs on a clock.
    pub fn frame_time(&self, frame: Frames) -> Option<Instant> {
        let rate = self.config.format.frame_rate();
        let nanos = u64::try_from(rate.frame_to_nanos(frame)).ok()?;
        self.epoch?.checked_add(Duration::from_nanos(nanos))
    }

    /// The output frame shown nearest to `time`, for outputs on a clock.
    pub fn frame_at(&self, time: Instant) -> Option<Frames> {
        let rate = self.config.format.frame_rate();
        let since = time.saturating_duration_since(self.epoch?).as_nanos();
        let half = rate.frame_to_nanos(1) / 2;
        Some(rate.nanos_to_frame(since + half))
    }

    /// Stops `player` on output frame `at`, fading over `fade` frames.
    pub fn stop_at(&mut self, player: PlayerId, at: Frames, fade: u32) -> Result<(), OutputError> {
        self.update();
        self.controller.stop_at(player, at, fade)?;
        Ok(())
    }

    /// Whether `player` is free to load something else: nothing loaded,
    /// or stopped with no start waiting.
    pub fn is_free(&mut self, player: PlayerId) -> bool {
        self.update();
        let stopped = self.controller.state(player) == PlayState::Stopped;
        self.slots
            .get(player.0 as usize)
            .is_some_and(|s| s.preroll.is_none() || (stopped && s.ready_at_top))
    }

    /// The player's state (as of the last output frame).
    pub fn state(&self, player: PlayerId) -> PlayState {
        self.controller.state(player)
    }

    /// The last output frame rendered.
    pub fn frame(&self) -> Frames {
        self.controller.frame()
    }

    /// Engine events since the last call (start, stop, …), oldest first.
    pub fn take_events(&mut self) -> Vec<Event> {
        self.update();
        std::mem::take(&mut self.events)
    }

    /// Freezes `player` on the frame it shows.
    pub fn hold(&mut self, player: PlayerId) -> Result<(), OutputError> {
        self.update();
        self.controller.hold(player)?;
        Ok(())
    }

    /// Continues a held player. Its pre-roll kept the next frames.
    pub fn resume(&mut self, player: PlayerId) -> Result<Frames, OutputError> {
        self.update();
        let at = self.controller.frame() + LEAD_FRAMES;
        self.controller.start(player, Start::RESUME.at(at))?;
        Ok(at)
    }

    /// Cuts `player` off the output.
    pub fn stop(&mut self, player: PlayerId) -> Result<(), OutputError> {
        self.update();
        self.controller.stop(player)?;
        self.cue_top(player);
        Ok(())
    }

    /// Fades `player` out over `frames`, then stops it.
    pub fn fade_out(&mut self, player: PlayerId, frames: u32) -> Result<(), OutputError> {
        self.update();
        self.controller.fade_out(player, frames)?;
        Ok(())
    }

    /// Gets the pre-roll ready for the next GO from the top.
    fn cue_top(&mut self, player: PlayerId) {
        if let Some(slot) = self.slots.get_mut(player.0 as usize)
            && let (Some(preroll), Some(timeline)) = (&slot.preroll, &slot.timeline)
        {
            preroll.cue_fresh(Arc::clone(timeline), PathStart::TOP);
            slot.ready_at_top = true;
        }
    }

    /// Handles what the output thread reports and frees what it handed
    /// back. Called by every other method; call it regularly too.
    pub fn update(&mut self) {
        while let Some(event) = self.controller.poll_event() {
            if self.events.len() < MAX_EVENTS {
                self.events.push(event);
            }
            if let EventKind::Stopped { player } = event.kind
                && self
                    .slots
                    .get(player.0 as usize)
                    .is_some_and(|s| !s.ready_at_top)
            {
                self.cue_top(player);
            }
        }
        self.controller.collect_garbage();
        self.program.collect_garbage();
    }

    pub fn status(&mut self) -> OutputStatus {
        self.update();
        let frame = self.controller.frame();
        let rate = self.config.format.frame_rate();
        let mut decoded = 0;
        let mut decode_errors = 0;
        let mut last_error = None;
        let players = self
            .slots
            .iter()
            .enumerate()
            .map(|(i, slot)| {
                let id = PlayerId(i as u32);
                if let Some(p) = &slot.preroll {
                    decoded += p.stats().decoded.load(Ordering::Relaxed);
                    decode_errors += p.stats().errors.load(Ordering::Relaxed);
                    if let Some(e) = p.stats().last_error() {
                        last_error = Some(e);
                    }
                }
                PlayerStatus {
                    player: id.0,
                    clip: slot.name.clone(),
                    state: match self.controller.state(id) {
                        PlayState::Stopped => "stopped",
                        PlayState::Playing => "playing",
                        PlayState::Held => "held",
                    }
                    .into(),
                    position: self.controller.position(id),
                    length: slot.timeline.as_ref().map_or(0, |t| t.length()),
                    vamping: self.controller.is_vamping(id),
                }
            })
            .collect();
        OutputStatus {
            format: self.config.format.name(),
            keyed: self.config.keyed,
            frame,
            timecode: TimecodeBase::for_rate(rate).timecode(frame).to_string(),
            rendered: self.stats.rendered.load(Ordering::Relaxed),
            skipped: self.stats.skipped.load(Ordering::Relaxed),
            repeated: self.stats.repeated.load(Ordering::Relaxed),
            empty: self.stats.empty.load(Ordering::Relaxed),
            decoded,
            decode_errors,
            last_error,
            peaks: self.stats.take_peaks(),
            players,
        }
    }

    /// The newest picture from a window output.
    pub fn latest_frame(&mut self) -> Option<&RenderedFrame> {
        self.preview.as_mut()?.latest()
    }

    /// Copies the newest picture, scaled to `width` × `height` BGRA
    /// (`width * 4` bytes a row) and shown keyed over black, into `dst`.
    /// False if there is none yet.
    pub fn preview(&mut self, dst: &mut [u8], width: u32, height: u32) -> bool {
        let Some(frame) = self.latest_frame() else {
            return false;
        };
        scale_bgra(frame, dst, width, height)
    }
}

/// Nearest-neighbour scaling, keyed over black (a preview, not the
/// program output).
fn scale_bgra(frame: &RenderedFrame, dst: &mut [u8], width: u32, height: u32) -> bool {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || dst.len() < w * h * 4 || frame.width == 0 || frame.height == 0 {
        return false;
    }
    let row_bytes = frame.row_bytes();
    let (sw, sh) = (frame.width as usize, frame.height as usize);
    for (y, out_row) in dst.chunks_exact_mut(w * 4).take(h).enumerate() {
        let sy = y * sh / h;
        let src = &frame.data[sy * row_bytes..];
        for (x, px) in out_row.chunks_exact_mut(4).enumerate() {
            let sx = x * sw / w;
            let p = &src[sx * 4..sx * 4 + 4];
            // Shown keyed over black: colour × key, opaque.
            let a = u16::from(p[3]);
            for c in 0..3 {
                px[c] = ((u16::from(p[c]) * a + 127) / 255) as u8;
            }
            px[3] = 255;
        }
    }
    true
}
