//! Test harness: drives an engine frame by frame, as an output would.
#![allow(dead_code)]

use stv_engine::{
    Clip, Composition, Controller, Engine, EngineConfig, Event, EventKind, Frames, Layer, Marker,
    PlayerId, Renderer, SourceId, Timeline, VideoFormat,
};

pub const P0: PlayerId = PlayerId(0);
pub const P1: PlayerId = PlayerId(1);
pub const P2: PlayerId = PlayerId(2);

pub struct Harness {
    pub ctl: Controller,
    pub out: Renderer,
    pub comp: Composition,
    /// The next output frame to prepare.
    pub frame: Frames,
    pub events: Vec<Event>,
}

impl Harness {
    pub fn new() -> Self {
        Self::with_format(VideoFormat::Hd1080p5994)
    }

    pub fn with_format(format: VideoFormat) -> Self {
        let mut config = EngineConfig::new(format);
        config.players = 4;
        let (ctl, out) = Engine::create(config).unwrap();
        let comp = Composition::new(&config);
        Self {
            ctl,
            out,
            comp,
            frame: 0,
            events: Vec::new(),
        }
    }

    /// Prepares one output frame and returns its layers.
    pub fn step(&mut self) -> Vec<Layer> {
        self.out.tick(self.frame, &mut self.comp);
        self.frame += 1;
        while let Some(e) = self.ctl.poll_event() {
            self.events.push(e);
        }
        self.comp.layers().to_vec()
    }

    /// What `player` shows on each of the next `n` frames: its source
    /// frame, or `None` when it isn't on screen.
    pub fn run(&mut self, player: PlayerId, n: usize) -> Vec<Option<Frames>> {
        (0..n)
            .map(|_| {
                self.step()
                    .iter()
                    .find(|l| l.player == player)
                    .map(|l| l.source_frame)
            })
            .collect()
    }

    /// Opacity of `player` on each of the next `n` frames (0 when off).
    pub fn opacities(&mut self, player: PlayerId, n: usize) -> Vec<f32> {
        (0..n)
            .map(|_| {
                self.step()
                    .iter()
                    .find(|l| l.player == player)
                    .map_or(0.0, |l| l.opacity)
            })
            .collect()
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Events of one kind, with the frame they happened on.
    pub fn events_where(&self, f: impl Fn(&EventKind) -> bool) -> Vec<(Frames, EventKind)> {
        self.events
            .iter()
            .filter(|e| f(&e.kind))
            .map(|e| (e.frame, e.kind))
            .collect()
    }
}

/// A timeline that is one clip of `length` frames of source 1, so the
/// source frame shown equals the timeline position.
pub fn plain(length: Frames) -> stv_engine::TimelineBuilder {
    Timeline::builder().clip(Clip::new(SourceId(1), length))
}

pub fn with_markers(length: Frames, markers: &[Marker]) -> Timeline {
    markers
        .iter()
        .fold(plain(length), |b, m| b.marker(*m))
        .build()
        .unwrap()
}

/// `Some(a), Some(a + 1), ... Some(b - 1)`.
pub fn frames(range: std::ops::Range<Frames>) -> Vec<Option<Frames>> {
    range.map(Some).collect()
}
