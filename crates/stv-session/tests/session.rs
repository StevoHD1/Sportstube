//! A session end to end, offline: test-pattern clips ("test:FRAMES:TAG"),
//! frames rendered one by one.

use std::sync::Arc;
use std::time::Duration;

use stv_backend::Program;
use stv_backend::video::Target;
use stv_engine::{Frames, PixelFormat, VideoFormat};
use stv_session::{AtEnd, LayerDoc, PadDoc, RundownItem, Session, SessionError, Show, TestMedia};

const FORMAT: VideoFormat = VideoFormat::Hd720p50;

struct Rig {
    session: Session,
    program: Program,
    frame: Frames,
    video: Vec<u8>,
    audio: Vec<i32>,
}

fn pad(slot: u32, frames: u64, tag: u32, layer: LayerDoc) -> PadDoc {
    let mut p = PadDoc::new(slot, &format!("test:{frames}:{tag}"));
    p.title = format!("Pad {slot}");
    p.layer = layer;
    p
}

fn show() -> Show {
    let mut show = Show::new(FORMAT);
    show.name = "Test".into();
    show.set_pad(pad(0, 200, 1, LayerDoc::Background));
    show.set_pad(pad(1, 200, 2, LayerDoc::Background));
    show.set_pad(pad(2, 200, 3, LayerDoc::Overlay));
    show
}

impl Rig {
    fn new(show: Show) -> Self {
        let (session, program) =
            Session::new_offline(show, Arc::new(TestMedia { format: FORMAT })).unwrap();
        let audio = vec![0; program.max_audio_samples() * program.channels()];
        Self {
            session,
            program,
            frame: 0,
            video: vec![0; PixelFormat::Bgra8.frame_bytes(FORMAT.width(), FORMAT.height())],
            audio,
        }
    }

    /// Renders a frame; returns (tag, source frame) of the picture.
    fn step(&mut self) -> Option<(u32, Frames)> {
        std::thread::sleep(Duration::from_millis(3));
        let mut target = Target {
            data: &mut self.video,
            row_bytes: PixelFormat::Bgra8.row_bytes(FORMAT.width()),
            width: FORMAT.width(),
            height: FORMAT.height(),
            pixel: PixelFormat::Bgra8,
        };
        self.program
            .render(self.frame, &mut target, &mut self.audio);
        self.frame += 1;
        self.session.poll();
        let tag = u32::from_le_bytes(self.video[8..12].try_into().unwrap());
        let n = u64::from_le_bytes(self.video[0..8].try_into().unwrap());
        (tag != 0).then_some((tag, n))
    }

    fn run(&mut self, n: usize) -> Vec<Option<(u32, Frames)>> {
        (0..n).map(|_| self.step()).collect()
    }

    /// Runs up to (not including) output frame `at`.
    fn run_to(&mut self, at: Frames) -> Vec<Option<(u32, Frames)>> {
        let n = at.saturating_sub(self.frame) as usize;
        self.run(n)
    }

    fn pad_state(&mut self, slot: u32) -> &'static str {
        self.session
            .status()
            .pads
            .iter()
            .find(|p| p.slot == slot)
            .map_or("idle", |p| p.state)
    }
}

#[test]
fn firing_replaces_the_layer_on_the_start_frame() {
    let mut rig = Rig::new(show());
    rig.run(2);
    let at = rig.session.fire(0).unwrap();
    rig.run_to(at);
    assert_eq!(rig.run(5), (0..5).map(|f| Some((1, f))).collect::<Vec<_>>());
    let at = rig.session.fire(1).unwrap();
    let before = rig.run_to(at);
    assert!(before.iter().all(|s| s.is_some_and(|(tag, _)| tag == 1)));
    assert_eq!(rig.run(3), [Some((2, 0)), Some((2, 1)), Some((2, 2))]);
    assert_eq!(rig.pad_state(0), "loaded");
    assert_eq!(rig.pad_state(1), "playing");
    // Firing pad 0 again uses the clip still loaded, and replaces pad 1.
    let at = rig.session.fire(0).unwrap();
    rig.run_to(at);
    assert_eq!(rig.step(), Some((1, 0)));
    assert_eq!(rig.session.status().output.repeated, 0);
}

#[test]
fn overlay_plays_over_the_background() {
    let mut rig = Rig::new(show());
    let at = rig.session.fire(0).unwrap();
    rig.run_to(at);
    rig.run(5);
    let at = rig.session.fire(2).unwrap();
    rig.run_to(at);
    assert_eq!(rig.step(), Some((3, 0)));
    rig.session.stop(2).unwrap();
    // The background is still playing underneath.
    let below = rig.step().unwrap();
    assert_eq!(below.0, 1);
    assert!(below.1 > 5);
    assert_eq!(rig.pad_state(0), "playing");
}

#[test]
fn rundown_go_fires_the_standby_and_loads_the_next() {
    let mut show = show();
    show.rundown = vec![
        RundownItem {
            slot: 1,
            note: "Intro".into(),
        },
        RundownItem {
            slot: 0,
            note: String::new(),
        },
    ];
    let mut rig = Rig::new(show);
    rig.session.set_standby(Some(0)).unwrap();
    assert_eq!(rig.pad_state(1), "loaded");
    let at = rig.session.go().unwrap();
    assert_eq!(rig.session.standby(), Some(1));
    assert_eq!(rig.pad_state(0), "loaded", "the next line is loaded ahead");
    rig.run_to(at);
    assert_eq!(rig.step(), Some((2, 0)));
    let at = rig.session.go().unwrap();
    rig.run_to(at);
    assert_eq!(rig.step(), Some((1, 0)));
    assert_eq!(rig.session.standby(), None);
    assert_eq!(rig.session.go(), Err(SessionError::NothingStandingBy));
    assert_eq!(rig.session.status().output.repeated, 0);
}

#[test]
fn hold_end_and_loop_end() {
    let mut show = show();
    let mut short = pad(5, 4, 6, LayerDoc::Background);
    short.at_end = AtEnd::Hold;
    show.set_pad(short);
    let mut looped = pad(6, 3, 7, LayerDoc::Overlay);
    looped.at_end = AtEnd::Loop;
    show.set_pad(looped);
    let mut rig = Rig::new(show);
    let at = rig.session.fire(5).unwrap();
    rig.run_to(at);
    let shown: Vec<_> = rig.run(6).into_iter().map(|s| s.map(|(_, f)| f)).collect();
    assert_eq!(
        shown,
        [Some(0), Some(1), Some(2), Some(3), Some(3), Some(3)]
    );
    assert_eq!(rig.pad_state(5), "held");
    let at = rig.session.fire(6).unwrap();
    rig.run_to(at);
    let shown: Vec<_> = rig.run(7).into_iter().map(|s| s.map(|(_, f)| f)).collect();
    assert_eq!(
        shown,
        [
            Some(0),
            Some(1),
            Some(2),
            Some(0),
            Some(1),
            Some(2),
            Some(0)
        ]
    );
}

#[test]
fn play_log_records_exact_frames() {
    let mut rig = Rig::new(show());
    let at = rig.session.fire(0).unwrap();
    rig.run_to(at);
    rig.run(10);
    rig.session.stop(0).unwrap();
    rig.run(2);
    let log = rig.session.log_entries().to_vec();
    assert_eq!(log.len(), 1);
    let e = &log[0];
    assert_eq!(e.start_frame, at);
    assert!(!e.open);
    // Stopped after 10 frames on screen (the stop lands on the next one).
    assert!((10..=11).contains(&e.frames), "{}", e.frames);
    assert_eq!(e.title, "Pad 0");
    assert_eq!((e.bank, e.pad), (1, 1));
    assert_eq!(e.layer, "background");
}

#[test]
fn play_log_is_written_per_utc_day() {
    let dir = tempfile::tempdir().unwrap();
    let mut rig = Rig::new(show());
    rig.session.set_log_dir(Some(dir.path().to_path_buf()));
    let at = rig.session.fire(0).unwrap();
    rig.run_to(at);
    rig.run(3);
    rig.session.fire(1).unwrap(); // pad 0's entry closes when it's replaced
    rig.run(10);
    let files: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(files.len(), 1);
    let text = std::fs::read_to_string(files[0].as_ref().unwrap().path()).unwrap();
    assert_eq!(text.lines().count(), 1);
    assert!(text.contains("\"slot\":0"));
}

#[test]
fn edits_undo_and_redo() {
    let mut show = show();
    show.rundown = vec![RundownItem {
        slot: 2,
        note: String::new(),
    }];
    let mut rig = Rig::new(show);
    let s = &mut rig.session;
    assert!(!s.is_dirty());
    s.clear_pad(2).unwrap();
    assert!(s.show().pad(2).is_none());
    assert!(s.show().rundown.is_empty());
    assert!(s.is_dirty());
    s.set_name("Game 2").unwrap();
    assert_eq!(s.undo_label(), Some("Rename Show"));
    assert_eq!(s.undo().unwrap().as_deref(), Some("Rename Show"));
    assert_eq!(s.show().name, "Test");
    assert_eq!(s.undo().unwrap().as_deref(), Some("Clear Pad"));
    assert!(s.show().pad(2).is_some());
    assert_eq!(s.show().rundown.len(), 1);
    assert_eq!(s.redo().unwrap().as_deref(), Some("Clear Pad"));
    assert!(s.show().pad(2).is_none());
    // Invalid edits are refused and change nothing.
    let bad = RundownItem {
        slot: 9,
        note: String::new(),
    };
    assert!(s.set_rundown(vec![bad]).is_err());
    assert_eq!(s.undo_label(), Some("Clear Pad"));
}

#[test]
fn an_edited_pad_is_loaded_again() {
    let mut rig = Rig::new(show());
    let at = rig.session.fire(0).unwrap();
    rig.run_to(at);
    rig.run(3);
    rig.session.stop(0).unwrap();
    rig.run(2);
    let mut edited = pad(0, 100, 9, LayerDoc::Background);
    edited.title = "New".into();
    rig.session.set_pad(edited).unwrap();
    let at = rig.session.fire(0).unwrap();
    rig.run_to(at);
    assert_eq!(rig.step(), Some((9, 0)));
}

#[test]
fn preflight_and_library_find_problems() {
    let mut show = show();
    show.set_pad(PadDoc::new(7, "/missing/clip.mov"));
    show.library.push("test:10:4".into());
    let mut rig = Rig::new(show);
    let problems = rig.session.preflight();
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0].slot, Some(7));
    let library = rig.session.library();
    assert_eq!(library.len(), 5);
    let missing = library
        .iter()
        .find(|e| e.file == "/missing/clip.mov")
        .unwrap();
    assert!(missing.info.is_none());
    assert_eq!(missing.pads, [7]);
    assert!(matches!(rig.session.fire(7), Err(SessionError::Media(_))));
}

#[test]
fn clips_that_dont_fit_are_refused() {
    let (mut session, _program) = Session::new_offline(
        show(),
        Arc::new(TestMedia {
            format: VideoFormat::Hd1080p50,
        }),
    )
    .unwrap();
    assert!(matches!(session.fire(0), Err(SessionError::Unfit { .. })));
}

#[test]
fn shows_save_and_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("game.stvshow");
    let mut rig = Rig::new(show());
    rig.session.set_name("Saved").unwrap();
    rig.session.save_show(Some(&path)).unwrap();
    assert!(!rig.session.is_dirty());
    rig.session.new_show(FORMAT).unwrap();
    assert!(rig.session.show().pads.is_empty());
    rig.session.open_show(&path).unwrap();
    assert_eq!(rig.session.show().name, "Saved");
    assert_eq!(rig.session.show().pads.len(), 3);
    assert_eq!(rig.session.undo_label(), None);
    let at = rig.session.fire(2).unwrap();
    rig.run_to(at);
    assert_eq!(rig.step(), Some((3, 0)));
}
