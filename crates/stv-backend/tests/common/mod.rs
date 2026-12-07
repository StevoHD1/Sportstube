//! Drives an [`Output`] offline: renders frames one by one into a buffer.

#![allow(dead_code)]

use std::sync::Arc;
use std::time::Duration;

use stv_backend::video::Target;
use stv_backend::{Output, OutputConfig, Program};
use stv_engine::{
    Clip, EndAction, FrameRate, Frames, PixelFormat, PlayerId, SourceId, Timeline, VideoFormat,
};
use stv_media::preroll::OpenSource;
use stv_media::{ClipAudio, Decoder, TestPattern};

pub const P0: PlayerId = PlayerId(0);
pub const FORMAT: VideoFormat = VideoFormat::Hd720p50;

pub struct Rig {
    pub output: Output,
    pub program: Program,
    pub frame: Frames,
    pub video: Vec<u8>,
    pub audio: Vec<i32>,
    pub samples: u32,
}

pub fn rate() -> FrameRate {
    FORMAT.frame_rate()
}

/// A test pattern clip's audio (a 1 kHz tone, stereo).
pub fn clip_audio(frames: Frames) -> ClipAudio {
    TestPattern::new(16, 1, rate(), frames, PixelFormat::Bgra8, 0)
        .read_audio()
        .unwrap()
}

impl Rig {
    pub fn new() -> Self {
        let mut config = OutputConfig::new(FORMAT);
        config.keyed = true;
        config.players = 2;
        config.preroll_depth = 4;
        let (output, program) = Output::create(config, PixelFormat::Bgra8).unwrap();
        let audio = vec![0; program.max_audio_samples() * program.channels()];
        Self {
            output,
            program,
            frame: 0,
            video: vec![0; PixelFormat::Bgra8.frame_bytes(FORMAT.width(), FORMAT.height())],
            audio,
            samples: 0,
        }
    }

    /// Loads a `frames`-long test pattern clip (source tag 7) on `player`.
    pub fn load(&mut self, player: PlayerId, frames: Frames, end: EndAction) {
        let timeline = Timeline::builder()
            .clip(Clip::new(SourceId(0), frames))
            .end_action(end)
            .build()
            .unwrap();
        let open: OpenSource = Box::new(move |_| -> Result<Box<dyn Decoder>, _> {
            Ok(Box::new(TestPattern::new(
                FORMAT.width(),
                FORMAT.height(),
                rate(),
                frames,
                PixelFormat::Bgra8,
                7,
            )))
        });
        self.output
            .load(
                player,
                timeline,
                vec![(SourceId(0), Arc::new(clip_audio(frames)))],
                open,
                Some("test".into()),
            )
            .unwrap();
    }

    /// Renders the next frame, giving the pre-roll time to decode first
    /// (as real time would). Returns the source frame shown, if any.
    pub fn step(&mut self) -> Option<Frames> {
        std::thread::sleep(Duration::from_millis(4));
        self.render()
    }

    /// Renders the next frame now.
    pub fn render(&mut self) -> Option<Frames> {
        let mut target = Target {
            data: &mut self.video,
            row_bytes: PixelFormat::Bgra8.row_bytes(FORMAT.width()),
            width: FORMAT.width(),
            height: FORMAT.height(),
            pixel: PixelFormat::Bgra8,
        };
        self.samples = self
            .program
            .render(self.frame, &mut target, &mut self.audio);
        self.frame += 1;
        self.output.update();
        self.shown()
    }

    /// The test pattern frame number in the picture (None when idle).
    pub fn shown(&self) -> Option<Frames> {
        let tag = u32::from_le_bytes(self.video[8..12].try_into().unwrap());
        (tag == 7).then(|| u64::from_le_bytes(self.video[0..8].try_into().unwrap()))
    }

    /// Channel 1 of the last frame's audio.
    pub fn left(&self) -> Vec<i32> {
        self.audio[..self.samples as usize * 2]
            .iter()
            .step_by(2)
            .copied()
            .collect()
    }

    pub fn run(&mut self, n: usize) -> Vec<Option<Frames>> {
        (0..n).map(|_| self.step()).collect()
    }
}

pub fn some(r: std::ops::Range<Frames>) -> Vec<Option<Frames>> {
    r.map(Some).collect()
}
