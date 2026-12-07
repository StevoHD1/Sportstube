//! Pre-roll with the engine: every frame the engine asks for arrives, and
//! carries the right picture.

use std::sync::Arc;
use std::time::{Duration, Instant};

use stv_engine::{
    Clip, Composition, Controller, Engine, EngineConfig, FrameDesc, FrameRate, LoopCount, Marker,
    MarkerAction, PathStart, PixelFormat, PlayerId, Renderer, SourceId, Start, Timeline,
    VideoFormat,
};
use stv_media::preroll::{Lookup, Preroll, PrerollConfig, PrerollReader};
use stv_media::{Decoder, TestPattern};

const P: PlayerId = PlayerId(0);
const DESC: FrameDesc = FrameDesc {
    width: 64,
    height: 4,
    pixel: PixelFormat::Bgra8,
};

struct Rig {
    ctl: Controller,
    out: Renderer,
    comp: Composition,
    frame: u64,
    preroll: Preroll,
    reader: PrerollReader,
}

impl Rig {
    fn new(depth: usize) -> Self {
        let mut config = EngineConfig::new(VideoFormat::Hd1080p50);
        config.players = 2;
        let (ctl, out) = Engine::create(config).unwrap();
        let open = Box::new(|source: SourceId| -> Result<Box<dyn Decoder>, _> {
            Ok(Box::new(TestPattern::new(
                DESC.width,
                DESC.height,
                FrameRate::new(50, 1),
                1000,
                DESC.pixel,
                source.0,
            )))
        });
        let (preroll, reader) = Preroll::spawn(PrerollConfig { desc: DESC, depth }, open);
        Self {
            ctl,
            out,
            comp: Composition::new(&config),
            frame: 0,
            preroll,
            reader,
        }
    }

    /// Ticks one frame. Waits (in the test only) for the frame to be
    /// decoded, then checks the picture. Returns (source frame, lookup).
    fn step(&mut self) -> Option<(u64, Lookup)> {
        self.out.tick(self.frame, &mut self.comp);
        self.frame += 1;
        let layer = *self.comp.layers().first()?;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.reader.has(layer.source, layer.source_frame) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_micros(200));
        }
        let (frame, lookup) = self.reader.frame(layer.source, layer.source_frame);
        let frame = frame.expect("a frame to show");
        assert_eq!(
            TestPattern::read_tag(frame),
            (layer.source_frame, layer.source.0),
            "picture doesn't match what the engine asked for"
        );
        Some((layer.source_frame, lookup))
    }
}

fn looping_timeline() -> Timeline {
    Timeline::builder()
        .clip(Clip::new(SourceId(1), 10).from_source_frame(100))
        .clip(Clip::new(SourceId(2), 10).at(10))
        .marker(Marker::new(
            1,
            15,
            MarkerAction::Loop {
                to: 5,
                count: LoopCount::Times(1),
            },
        ))
        .build()
        .unwrap()
}

#[test]
fn follows_the_path_through_clips_and_loops() {
    let mut rig = Rig::new(4);
    let tl = Arc::new(looping_timeline());
    rig.ctl.load(P, (*tl).clone()).unwrap();
    rig.preroll.cue(Arc::clone(&tl), PathStart::TOP);
    rig.ctl.start(P, Start::RESTART).unwrap();
    let shown: Vec<u64> = (0..30).filter_map(|_| rig.step()).map(|(f, _)| f).collect();
    // 0..10 → source 1 frames 100..110; 10..15 → source 2 frames 0..5;
    // loop back to 5 once; then on to the end.
    let mut expected: Vec<u64> = (100..110).collect();
    expected.extend(0..5);
    expected.extend((105..110).chain(0..5));
    expected.extend(5..10);
    assert_eq!(shown, expected);
    assert_eq!(
        rig.preroll
            .stats()
            .errors
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}

#[test]
fn held_frame_is_shown_again_without_decoding() {
    let mut rig = Rig::new(4);
    let tl = Arc::new(looping_timeline());
    rig.ctl.load(P, (*tl).clone()).unwrap();
    rig.preroll.cue(Arc::clone(&tl), PathStart::TOP);
    rig.ctl.start(P, Start::RESTART).unwrap();
    for _ in 0..3 {
        rig.step();
    }
    rig.ctl.hold(P).unwrap();
    let held: Vec<_> = (0..3).filter_map(|_| rig.step()).collect();
    assert_eq!(
        held,
        [
            (102, Lookup::Same),
            (102, Lookup::Same),
            (102, Lookup::Same)
        ]
    );
}

#[test]
fn timed_restart_switches_on_its_frame() {
    let mut rig = Rig::new(6);
    let tl = Arc::new(looping_timeline());
    rig.ctl.load(P, (*tl).clone()).unwrap();
    rig.preroll.cue(Arc::clone(&tl), PathStart::TOP);
    rig.ctl.start(P, Start::RESTART).unwrap();
    for _ in 0..8 {
        rig.step();
    }
    // Let the decoder fill its queue, as it would during real-time play.
    let deadline = Instant::now() + Duration::from_secs(5);
    while rig.reader.ready() < 6 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_micros(200));
    }
    // GO again, 4 frames ahead; cue the pre-roll at the same time.
    let at = rig.frame + 4;
    rig.ctl.start(P, Start::RESTART.at(at)).unwrap();
    rig.preroll.cue(Arc::clone(&tl), PathStart::TOP);
    let shown: Vec<u64> = (0..8).filter_map(|_| rig.step()).map(|(f, _)| f).collect();
    // The old pass carries on for 4 frames from queued frames, then the
    // restart shows frame 0 of the clip (source frame 100).
    assert_eq!(shown, [108, 109, 0, 1, 100, 101, 102, 103]);
}

#[test]
fn missing_frames_repeat_the_last_and_are_counted() {
    let mut rig = Rig::new(2);
    let tl = Arc::new(looping_timeline());
    rig.ctl.load(P, (*tl).clone()).unwrap();
    rig.preroll.cue(Arc::clone(&tl), PathStart::TOP);
    rig.ctl.start(P, Start::RESTART).unwrap();
    rig.step();
    // The engine seeks, but nobody re-cues the pre-roll: the frames it
    // wants never come, so the reader repeats and counts misses, and
    // frees its queue so decoding never stalls.
    rig.ctl.seek(P, 17).unwrap();
    rig.out.tick(rig.frame, &mut rig.comp);
    let layer = rig.comp.layers()[0];
    std::thread::sleep(Duration::from_millis(50));
    let (frame, lookup) = rig.reader.frame(layer.source, layer.source_frame);
    assert_eq!(lookup, Lookup::Repeat);
    assert_eq!(TestPattern::read_tag(frame.unwrap()).0, 100);
    assert!(
        rig.reader
            .stats()
            .misses
            .load(std::sync::atomic::Ordering::Relaxed)
            >= 1
    );
    // A fresh cue from the engine's position recovers (the queued frames
    // are for the old position, so they're dropped).
    rig.preroll.cue_fresh(Arc::clone(&tl), PathStart::at(18));
    rig.frame += 1;
    let next: Vec<_> = (0..2).filter_map(|_| rig.step()).map(|(f, _)| f).collect();
    assert_eq!(next, [8, 9]);
}

#[test]
fn fresh_cue_drops_frames_from_the_old_path() {
    let mut rig = Rig::new(4);
    let tl = Arc::new(looping_timeline());
    rig.ctl.load(P, (*tl).clone()).unwrap();
    rig.preroll.cue(Arc::clone(&tl), PathStart::TOP);
    rig.ctl.start(P, Start::RESTART).unwrap();
    for _ in 0..5 {
        rig.step();
    }
    // Let the queue fill with frames 105.. of this pass, then stop.
    let deadline = Instant::now() + Duration::from_secs(5);
    while rig.reader.ready() < 4 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_micros(200));
    }
    rig.ctl.stop(P).unwrap();
    rig.out.tick(rig.frame, &mut rig.comp);
    rig.frame += 1;
    rig.reader.release();
    rig.preroll.cue_fresh(Arc::clone(&tl), PathStart::TOP);
    rig.ctl.start(P, Start::RESTART).unwrap();
    // The first frame is found at once (no misses): the stale frames were
    // dropped, so there was room to decode the new ones.
    let shown: Vec<_> = (0..3).filter_map(|_| rig.step()).collect();
    assert_eq!(
        shown,
        [
            (100, Lookup::Fresh),
            (101, Lookup::Fresh),
            (102, Lookup::Fresh)
        ]
    );
    assert_eq!(
        rig.reader
            .stats()
            .misses
            .load(std::sync::atomic::Ordering::Relaxed),
        0
    );
}
