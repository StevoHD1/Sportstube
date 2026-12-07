//! The output thread's half of the engine.
//!
//! Real-time rules: nothing here allocates, frees, locks, blocks, does I/O
//! or logs. `tests/realtime_safety.rs` checks this.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use rtrb::{Consumer, Producer};

use crate::engine::{Command, Garbage, Shared};
use crate::{
    EndAction, EngineConfig, Event, EventKind, Frames, LoopCount, MarkerAction, PlayState,
    PlayerId, SourceId, Start, Timeline,
};

/// Most cross-player marker actions applied on one frame; more are
/// dropped and counted.
const MAX_ACTIONS_PER_FRAME: usize = 256;

/// A timeline plus the per-load state its markers need.
pub(crate) struct LoadedTimeline {
    timeline: Timeline,
    /// Jumps left per marker (for `LoopCount::Times`).
    loop_remaining: Vec<u32>,
}

impl LoadedTimeline {
    pub(crate) fn new(timeline: Timeline) -> Self {
        let loop_remaining = vec![0; timeline.markers().len()];
        let mut loaded = Self {
            timeline,
            loop_remaining,
        };
        loaded.reset_loops();
        loaded
    }

    fn reset_loops(&mut self) {
        for (left, m) in self.loop_remaining.iter_mut().zip(self.timeline.markers()) {
            *left = match m.action {
                MarkerAction::Loop {
                    count: LoopCount::Times(n),
                    ..
                } => n,
                _ => 0,
            };
        }
    }
}

/// One layer of the picture for a frame: which source frame, how opaque.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layer {
    pub player: PlayerId,
    pub source: SourceId,
    pub source_frame: Frames,
    /// 0.0 (invisible) to 1.0; below 1.0 while fading.
    pub opacity: f32,
}

/// What an output shows on one frame. Allocate one with
/// [`Composition::new`] on the control side and reuse it for every frame.
#[derive(Debug, Clone)]
pub struct Composition {
    /// The output frame this is for.
    pub frame: Frames,
    /// Embedded audio samples (48 kHz) that go with this frame.
    pub audio_samples: u32,
    layers: Vec<Layer>,
}

impl Composition {
    pub fn new(config: &EngineConfig) -> Self {
        Self {
            frame: 0,
            audio_samples: 0,
            layers: Vec::with_capacity(config.players as usize),
        }
    }

    /// Layers bottom to top. Empty = the output's idle state.
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// The top layer, if any.
    pub fn top(&self) -> Option<&Layer> {
        self.layers.last()
    }
}

/// A fade from `from` to `to` over `n` frames. Frame `k` (0-based) shows
/// `from + (to - from) * (k + 1) / (n + 1)`, so no fade frame repeats the
/// start or end level, and a fade-out and a fade-in of the same length
/// side by side always add up to the same total.
#[derive(Debug, Clone, Copy)]
struct Fade {
    from: f32,
    to: f32,
    /// Frames of the fade shown so far.
    k: u32,
    n: u32,
    /// Stop the player when the fade ends.
    stop: bool,
}

impl Fade {
    fn at(&self, k: u32) -> f32 {
        let x = k as f32 / (self.n as f32 + 1.0);
        self.from + (self.to - self.from) * x
    }

    /// Opacity of the next frame shown.
    fn next(&self) -> f32 {
        self.at(self.k + 1)
    }

    /// Opacity of the last frame shown.
    fn current(&self) -> f32 {
        self.at(self.k)
    }

    fn done(&self) -> bool {
        self.k >= self.n
    }
}

/// Events and cross-player actions collected while preparing a frame.
struct Outbox {
    frame: Frames,
    events: Producer<Event>,
    actions: Vec<Action>,
    shared: Arc<Shared>,
}

#[derive(Clone, Copy)]
struct Action {
    by: PlayerId,
    action: MarkerAction,
}

impl Outbox {
    fn emit(&mut self, kind: EventKind) {
        let event = Event {
            frame: self.frame,
            kind,
        };
        if self.events.push(event).is_err() {
            self.shared.dropped_events.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn request(&mut self, by: PlayerId, action: MarkerAction) {
        if self.actions.len() < self.actions.capacity() {
            self.actions.push(Action { by, action });
        } else {
            self.shared.dropped_actions.fetch_add(1, Ordering::Relaxed);
        }
    }
}

struct Player {
    id: PlayerId,
    timeline: Option<Box<LoadedTimeline>>,
    state: PlayState,
    /// The next timeline frame to show (while held: the frame shown).
    position: Frames,
    /// Markers at this position have been handled (or the playhead landed
    /// here, so they must not fire).
    handled_at: Option<Frames>,
    /// The frame shown on the last output frame, if the player was on
    /// screen.
    last_shown: Option<Frames>,
    /// Released from its next vamp.
    released: bool,
    level: f32,
    fade: Option<Fade>,
    /// A start waiting for its frame.
    pending: Option<Start>,
    /// A stop waiting for its frame: (frame, fade frames).
    pending_stop: Option<(Frames, u32)>,
}

impl Player {
    fn new(id: PlayerId) -> Self {
        Self {
            id,
            timeline: None,
            state: PlayState::Stopped,
            position: 0,
            handled_at: None,
            last_shown: None,
            released: false,
            level: 1.0,
            fade: None,
            pending: None,
            pending_stop: None,
        }
    }

    fn on_screen(&self) -> bool {
        self.state != PlayState::Stopped
    }

    /// Opacity of the last frame shown.
    fn opacity_now(&self) -> f32 {
        self.fade.map_or(self.level, |f| f.current())
    }

    fn length(&self) -> Frames {
        self.timeline.as_ref().map_or(0, |t| t.timeline.length())
    }

    fn start(&mut self, how: Start, out: &mut Outbox) -> bool {
        let Some(tl) = self.timeline.as_mut() else {
            return false;
        };
        if how.from_top {
            self.position = 0;
            tl.reset_loops();
            self.released = false;
            self.handled_at = Some(0);
        } else if self.state == PlayState::Held {
            // Resume on the frame after the frozen one; markers there fire
            // as in normal play.
            let shown = self.last_shown.unwrap_or(self.position);
            self.position = shown + 1;
            self.handled_at = Some(shown);
        } else {
            // Starting from where the playhead was put: markers there
            // don't fire.
            self.handled_at = Some(self.position);
        }
        if how.fade_in > 0 {
            let from = if self.on_screen() {
                self.opacity_now()
            } else {
                0.0
            };
            self.fade = Some(Fade {
                from,
                to: 1.0,
                k: 0,
                n: how.fade_in,
                stop: false,
            });
        } else {
            self.fade = None;
        }
        self.level = 1.0;
        self.state = PlayState::Playing;
        out.emit(EventKind::Started {
            player: self.id,
            position: self.position,
        });
        true
    }

    /// A `Start` marker on another player fired this one. Returns whether
    /// it (re)started rather than leaving its vamp.
    fn trigger(&mut self, fade_in: u32, out: &mut Outbox) -> bool {
        if self.timeline.is_none() {
            return false;
        }
        if self.vamping() {
            self.released = true;
            return false;
        }
        self.start(Start::RESTART.fade_in(fade_in), out)
    }

    fn hold(&mut self, out: &mut Outbox) {
        if self.state != PlayState::Playing {
            return;
        }
        if let Some(shown) = self.last_shown {
            self.position = shown;
        }
        self.handled_at = Some(self.position);
        self.state = PlayState::Held;
        out.emit(EventKind::Held {
            player: self.id,
            position: self.position,
        });
    }

    fn stop(&mut self, out: &mut Outbox) {
        self.pending = None;
        let was_on_screen = self.on_screen();
        self.halt_and_rewind();
        if was_on_screen {
            out.emit(EventKind::Stopped { player: self.id });
        }
    }

    fn halt_and_rewind(&mut self) {
        self.state = PlayState::Stopped;
        self.position = 0;
        self.handled_at = None;
        self.last_shown = None;
        self.released = false;
        self.fade = None;
        self.level = 1.0;
        if let Some(tl) = self.timeline.as_mut() {
            tl.reset_loops();
        }
    }

    fn fade_out(&mut self, frames: u32, out: &mut Outbox) {
        self.pending = None;
        if !self.on_screen() {
            return;
        }
        if frames == 0 {
            self.stop(out);
            return;
        }
        self.fade = Some(Fade {
            from: self.opacity_now(),
            to: 0.0,
            k: 0,
            n: frames,
            stop: true,
        });
    }

    fn seek(&mut self, to: Frames, out: &mut Outbox) {
        if self.timeline.is_none() {
            return;
        }
        let to = to.min(self.length().saturating_sub(1));
        self.position = to;
        self.handled_at = Some(to);
        if self.state == PlayState::Held {
            self.last_shown = Some(to);
        }
        out.emit(EventKind::Seeked {
            player: self.id,
            position: to,
        });
    }

    /// Playing, not yet released, with a vamp at or after the playhead.
    fn vamping(&self) -> bool {
        if self.state != PlayState::Playing || self.released {
            return false;
        }
        let Some(tl) = self.timeline.as_deref() else {
            return false;
        };
        let markers = tl.timeline.markers();
        let from = markers.partition_point(|m| m.position < self.position);
        markers[from..].iter().any(|m| {
            matches!(
                m.action,
                MarkerAction::Loop {
                    count: LoopCount::UntilReleased,
                    ..
                }
            )
        })
    }

    /// Settles fades, fires markers at the playhead and handles the end of
    /// the timeline, before any player shows this frame.
    fn prepare(&mut self, out: &mut Outbox) {
        if let Some(f) = self.fade
            && f.done()
        {
            self.fade = None;
            self.level = f.to;
            if f.stop {
                self.stop(out);
                return;
            }
        }
        if self.state != PlayState::Playing {
            return;
        }
        let Some(mut tl) = self.timeline.take() else {
            return;
        };
        if self.handled_at != Some(self.position) {
            self.fire_markers(&mut tl, out);
        }
        if self.state == PlayState::Playing && self.position >= tl.timeline.length() {
            out.emit(EventKind::ReachedEnd { player: self.id });
            match tl.timeline.end_action() {
                EndAction::Stop => {
                    self.timeline = Some(tl);
                    self.stop(out);
                    return;
                }
                EndAction::HoldLastFrame => {
                    self.position = tl.timeline.length() - 1;
                    self.handled_at = Some(self.position);
                    self.last_shown = Some(self.position);
                    self.state = PlayState::Held;
                    out.emit(EventKind::Held {
                        player: self.id,
                        position: self.position,
                    });
                }
                EndAction::Loop => {
                    self.position = 0;
                    self.handled_at = Some(0);
                    tl.reset_loops();
                }
            }
        }
        self.timeline = Some(tl);
    }

    /// Handles every marker at the playhead, in order, until one moves the
    /// playhead or halts playback.
    fn fire_markers(&mut self, tl: &mut LoadedTimeline, out: &mut Outbox) {
        let pos = self.position;
        self.handled_at = Some(pos);
        for i in tl.timeline.markers_at(pos) {
            let marker = tl.timeline.markers()[i];
            out.emit(EventKind::MarkerReached {
                player: self.id,
                marker: marker.id,
                position: pos,
            });
            match marker.action {
                MarkerAction::Jump { to } => {
                    self.land(to);
                    return;
                }
                MarkerAction::Loop { to, count } => {
                    let jump = match count {
                        LoopCount::Infinite => true,
                        LoopCount::UntilReleased => {
                            // After a release, exit here; the next vamp
                            // holds again.
                            let jump = !self.released;
                            self.released = false;
                            jump
                        }
                        LoopCount::Times(n) => {
                            let left = &mut tl.loop_remaining[i];
                            if *left > 0 {
                                *left -= 1;
                                true
                            } else {
                                *left = n; // passing through: re-arm
                                false
                            }
                        }
                    };
                    if jump {
                        self.land(to);
                        return;
                    }
                }
                MarkerAction::Hold => {
                    self.state = PlayState::Held;
                    self.last_shown = Some(pos);
                    out.emit(EventKind::Held {
                        player: self.id,
                        position: pos,
                    });
                    return;
                }
                MarkerAction::Stop => {
                    // `self.timeline` is taken while markers fire.
                    tl.reset_loops();
                    self.stop(out);
                    return;
                }
                MarkerAction::FadeOut { frames } => self.fade_out(frames, out),
                MarkerAction::Start { .. } | MarkerAction::StopPlayer { .. } => {
                    out.request(self.id, marker.action);
                }
                MarkerAction::Notify => {}
            }
        }
    }

    fn land(&mut self, to: Frames) {
        self.position = to;
        self.handled_at = Some(to);
    }

    /// Adds this player's layer for the frame, then moves on a frame.
    fn show(&mut self, layers: &mut Vec<Layer>) {
        if !self.on_screen() {
            self.last_shown = None;
            return;
        }
        let opacity = match self.fade.as_mut() {
            Some(f) => {
                let o = f.next();
                f.k += 1;
                o
            }
            None => self.level,
        };
        let pos = self.position;
        self.last_shown = Some(pos);
        if let Some(clip) = self.timeline.as_ref().and_then(|t| t.timeline.clip_at(pos))
            && layers.len() < layers.capacity()
        {
            layers.push(Layer {
                player: self.id,
                source: clip.source,
                source_frame: clip.source_in + (pos - clip.start),
                opacity,
            });
        }
        if self.state == PlayState::Playing {
            self.position += 1;
        }
    }
}

/// Output-thread handle to an engine. Call [`Renderer::tick`] once per
/// output frame.
pub struct Renderer {
    config: EngineConfig,
    commands: Consumer<Command>,
    garbage: Producer<Garbage>,
    players: Box<[Player]>,
    out: Outbox,
}

impl Renderer {
    pub(crate) fn new(
        config: EngineConfig,
        commands: Consumer<Command>,
        events: Producer<Event>,
        garbage: Producer<Garbage>,
        shared: Arc<Shared>,
    ) -> Self {
        Self {
            config,
            commands,
            garbage,
            players: (0..config.players)
                .map(|i| Player::new(PlayerId(i)))
                .collect(),
            out: Outbox {
                frame: 0,
                events,
                actions: Vec::with_capacity(MAX_ACTIONS_PER_FRAME),
                shared,
            },
        }
    }

    pub fn config(&self) -> EngineConfig {
        self.config
    }

    /// Works out output frame `frame` into `out`: applies commands that
    /// have arrived, starts timed starts that are due, fires markers
    /// (cross-player actions apply before any player shows the frame), and
    /// lists the layers bottom to top. Frames should be consecutive; a gap
    /// (a dropped frame) is fine, the players simply move on one frame.
    pub fn tick(&mut self, frame: Frames, out: &mut Composition) {
        self.out.frame = frame;
        self.drain_commands();

        for p in self.players.iter_mut() {
            if let Some((at, fade)) = p.pending_stop
                && at <= frame
            {
                p.pending_stop = None;
                p.fade_out(fade, &mut self.out);
            }
            if let Some(start) = p.pending
                && start.at.is_none_or(|at| at <= frame)
            {
                p.pending = None;
                if let Some(at) = start.at
                    && at < frame
                {
                    self.out.emit(EventKind::LateStart {
                        player: p.id,
                        late: frame - at,
                    });
                }
                p.start(start, &mut self.out);
            }
        }

        for p in self.players.iter_mut() {
            p.prepare(&mut self.out);
        }
        // Cross-player actions, in the order they fired. Players they start
        // land on their first frame, so their own markers there don't fire.
        for i in 0..self.out.actions.len() {
            let Action { by, action } = self.out.actions[i];
            let target = action.targets_player().map(|t| t.0 as usize);
            let Some(p) = target.and_then(|t| self.players.get_mut(t)) else {
                continue;
            };
            match action {
                MarkerAction::Start { player, fade_in } => {
                    if p.trigger(fade_in, &mut self.out) {
                        self.out.emit(EventKind::Triggered { player, by });
                    }
                }
                MarkerAction::StopPlayer { fade, .. } => p.fade_out(fade, &mut self.out),
                _ => {}
            }
        }
        self.out.actions.clear();

        out.frame = frame;
        out.audio_samples = self.config.format.frame_rate().audio_samples_in(frame);
        out.layers.clear();
        for p in self.players.iter_mut() {
            p.show(&mut out.layers);
        }
        self.publish(frame);
    }

    fn publish(&self, frame: Frames) {
        let shared = &self.out.shared;
        shared.frame.store(frame, Ordering::Relaxed);
        for (p, s) in self.players.iter().zip(shared.players.iter()) {
            s.state.store(p.state.to_u8(), Ordering::Relaxed);
            s.position
                .store(p.last_shown.unwrap_or(p.position), Ordering::Relaxed);
            s.vamping.store(p.vamping(), Ordering::Relaxed);
        }
    }

    fn drain_commands(&mut self) {
        while let Ok(command) = self.commands.pop() {
            self.apply(command);
        }
    }

    fn apply(&mut self, command: Command) {
        let out = &mut self.out;
        match command {
            Command::Load(id, timeline) => {
                let Some(p) = get(&mut self.players, id) else {
                    return dispose(&mut self.garbage, out, Garbage::Timeline(timeline));
                };
                p.stop(out);
                let old = p.timeline.replace(timeline);
                out.emit(EventKind::TimelineLoaded { player: id });
                if let Some(old) = old {
                    dispose(&mut self.garbage, out, Garbage::Timeline(old));
                }
            }
            Command::Unload(id) => {
                if let Some(p) = get(&mut self.players, id) {
                    p.stop(out);
                    if let Some(old) = p.timeline.take() {
                        dispose(&mut self.garbage, out, Garbage::Timeline(old));
                    }
                }
            }
            Command::Start(id, how) => {
                // Started (or reported late) with the due starts in `tick`.
                if let Some(p) = get(&mut self.players, id) {
                    p.pending = Some(how);
                    p.pending_stop = None;
                }
            }
            Command::StopAt(id, at, fade) => {
                if let Some(p) = get(&mut self.players, id) {
                    p.pending_stop = Some((at, fade));
                }
            }
            Command::Hold(id) => {
                if let Some(p) = get(&mut self.players, id) {
                    p.hold(out);
                }
            }
            Command::Stop(id) => {
                if let Some(p) = get(&mut self.players, id) {
                    p.pending_stop = None;
                    p.stop(out);
                }
            }
            Command::Seek(id, to) => {
                if let Some(p) = get(&mut self.players, id) {
                    p.seek(to, out);
                }
            }
            Command::Release(id) => {
                if let Some(p) = get(&mut self.players, id) {
                    p.released = true;
                }
            }
            Command::FadeOut(id, frames) => {
                if let Some(p) = get(&mut self.players, id) {
                    p.fade_out(frames, out);
                }
            }
            Command::StopAll { fade } => {
                for p in self.players.iter_mut() {
                    p.fade_out(fade, out);
                }
            }
        }
    }
}

/// Hands an object back to the control thread to free. If the queue is
/// somehow full, leaks it (counted) rather than freeing here.
fn dispose(queue: &mut Producer<Garbage>, out: &mut Outbox, garbage: Garbage) {
    if let Err(rtrb::PushError::Full(g)) = queue.push(garbage) {
        std::mem::forget(g);
        out.shared.leaked_garbage.fetch_add(1, Ordering::Relaxed);
    }
}

fn get(players: &mut [Player], id: PlayerId) -> Option<&mut Player> {
    players.get_mut(id.0 as usize)
}
