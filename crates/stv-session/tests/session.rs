//! A session end to end, offline: test-pattern clips ("test:FRAMES:TAG"),
//! frames rendered one by one.

use std::sync::Arc;
use std::time::Duration;

use stv_backend::Program;
use stv_backend::video::Target;
use stv_cluster::{Node, NodeClock, NodeConfig, Server};
use stv_engine::{Frames, PixelFormat, VideoFormat};
use stv_session::{
    AtEnd, LayerDoc, NodeDoc, OutputDoc, PadDoc, RundownItem, Session, SessionError, Show,
    THIS_MAC, TestMedia,
};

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
    assert_eq!(
        rig.session.status().outputs[0]
            .status
            .as_ref()
            .unwrap()
            .repeated,
        0
    );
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
            also: Vec::new(),
            note: "Intro".into(),
        },
        RundownItem {
            slot: 0,
            also: Vec::new(),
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
    assert_eq!(
        rig.session.status().outputs[0]
            .status
            .as_ref()
            .unwrap()
            .repeated,
        0
    );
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
        also: Vec::new(),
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
        also: Vec::new(),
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
    assert_eq!(problems[0].node.as_deref(), Some(THIS_MAC));
    let refused = rig.session.fire(7).unwrap_err();
    assert!(
        refused.to_string().contains("isn't on this node"),
        "{refused}"
    );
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
    let refused = session.fire(0).unwrap_err();
    assert!(matches!(refused, SessionError::Node(_)), "{refused}");
    assert!(refused.to_string().starts_with("Program: "), "{refused}");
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

/// Renders frames of an output's program by hand.
struct Screen {
    program: Program,
    frame: Frames,
    video: Vec<u8>,
    audio: Vec<i32>,
}

impl Screen {
    fn new(program: Program) -> Self {
        let audio = vec![0; program.max_audio_samples() * program.channels()];
        Self {
            program,
            frame: 0,
            video: vec![0; PixelFormat::Bgra8.frame_bytes(FORMAT.width(), FORMAT.height())],
            audio,
        }
    }

    fn step(&mut self) -> Option<u32> {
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
        let tag = u32::from_le_bytes(self.video[8..12].try_into().unwrap());
        (tag != 0).then_some(tag)
    }
}

#[test]
fn pads_play_on_their_own_output() {
    let mut show = show();
    show.outputs.push(OutputDoc {
        name: "Ribbon".into(),
        node: THIS_MAC.into(),
        channel: 1,
    });
    let mut ribbon_pad = pad(3, 200, 4, LayerDoc::Background);
    ribbon_pad.output = "Ribbon".into();
    show.set_pad(ribbon_pad);
    let mut rig = Rig::new(show);
    let mut ribbon = Screen::new(rig.session.local_node().take_program(1).unwrap());
    let at = rig.session.fire(3).unwrap();
    for _ in 0..at {
        ribbon.step();
        rig.step();
    }
    assert_eq!(ribbon.step(), Some(4));
    // The program output has nothing on it.
    assert_eq!(rig.step(), None);
    let status = rig.session.status();
    assert_eq!(status.outputs.len(), 2);
    assert_eq!(status.outputs[1].name, "Ribbon");
    let ribbon_state = status.pads.iter().find(|p| p.slot == 3).unwrap();
    assert_eq!((ribbon_state.output, ribbon_state.state), (1, "playing"));
    assert_eq!(rig.session.log_entries()[0].output, "Ribbon");

    // Renaming the output keeps the pad on it; removing it moves the pad
    // to the first output.
    let mut outputs = rig.session.show().outputs.clone();
    outputs[1].name = "Fascia".into();
    rig.session.set_outputs(outputs, Vec::new(), 6).unwrap();
    assert_eq!(rig.session.show().pad(3).unwrap().output, "Fascia");
    let first = rig.session.show().outputs[..1].to_vec();
    rig.session.set_outputs(first, Vec::new(), 6).unwrap();
    assert_eq!(rig.session.show().pad(3).unwrap().output, "");
    rig.session.undo().unwrap();
    assert_eq!(rig.session.show().outputs.len(), 2);
}

#[test]
fn a_show_on_a_remote_node() {
    let node = Node::start(
        NodeConfig {
            name: "Rack 1".into(),
            media_dirs: Vec::new(),
            clock: NodeClock::Window,
        },
        Arc::new(TestMedia { format: FORMAT }),
    );
    let server = Server::start(Arc::clone(&node), "127.0.0.1:0").unwrap();
    let mut show = show();
    show.outputs = vec![OutputDoc {
        name: "Board".into(),
        node: "Rack 1".into(),
        channel: 0,
    }];
    show.nodes = vec![NodeDoc {
        name: "Rack 1".into(),
        address: server.addr().to_string(),
    }];
    let mut session = Session::new(
        show,
        Arc::new(TestMedia { format: FORMAT }),
        NodeClock::Offline,
        false,
    )
    .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while session.status().outputs[0].status.is_none() {
        assert!(
            std::time::Instant::now() < until,
            "the node never came online"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let status = session.status();
    assert_eq!(status.outputs[0].link.state, "online");
    assert!(status.nodes.iter().any(|n| n.name == "Rack 1" && n.added));

    session.fire(0).unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let status = session.status();
        if status
            .pads
            .iter()
            .any(|p| p.slot == 0 && p.state == "playing")
        {
            break;
        }
        assert!(std::time::Instant::now() < until, "pad 0 never played");
        std::thread::sleep(Duration::from_millis(20));
    }
    let until = std::time::Instant::now() + Duration::from_secs(5);
    while session.log_entries().is_empty() {
        assert!(std::time::Instant::now() < until, "nothing logged");
        std::thread::sleep(Duration::from_millis(20));
        session.poll();
    }
    assert_eq!(session.log_entries()[0].node, "Rack 1");
    assert!(session.preflight().is_empty(), "{:?}", session.preflight());
    session.stop_all(None, 0.0).unwrap();

    // The operator quits and comes back: a new session finds the pad still
    // loaded on the node.
    let show = session.show().clone();
    drop(session);
    let mut session = Session::new(
        show,
        Arc::new(TestMedia { format: FORMAT }),
        NodeClock::Offline,
        false,
    )
    .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while !session
        .status()
        .pads
        .iter()
        .any(|p| p.slot == 0 && p.state == "loaded")
    {
        assert!(
            std::time::Instant::now() < until,
            "pad 0 wasn't found loaded"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(server);
}

#[test]
fn pads_fired_together_start_on_the_same_frame() {
    let mut show = show();
    show.outputs.push(OutputDoc {
        name: "Ribbon".into(),
        node: THIS_MAC.into(),
        channel: 1,
    });
    let mut ribbon_pad = pad(3, 200, 4, LayerDoc::Background);
    ribbon_pad.output = "Ribbon".into();
    show.set_pad(ribbon_pad);
    // Pad 0 (background) and 2 (overlay) on Program, 3 on Ribbon: one line.
    show.rundown = vec![RundownItem {
        slot: 0,
        also: vec![2, 3],
        note: String::new(),
    }];
    let mut rig = Rig::new(show);
    let mut ribbon = Screen::new(rig.session.local_node().take_program(1).unwrap());
    rig.session.set_standby(Some(0)).unwrap();
    // Standby loaded every pad of the line.
    assert_eq!(
        rig.session
            .status()
            .pads
            .iter()
            .filter(|p| p.state == "loaded")
            .count(),
        3
    );
    let at = rig.session.go().unwrap();
    for _ in 0..at {
        assert_eq!(ribbon.step(), None);
        assert_eq!(rig.step(), None);
    }
    // Both outputs show their clips from the same output frame (the
    // overlay is on top on Program).
    assert_eq!(ribbon.step(), Some(4));
    assert_eq!(rig.step(), Some((3, 0)));
    let status = rig.session.status();
    for slot in [0, 2, 3] {
        assert!(
            status
                .pads
                .iter()
                .any(|p| p.slot == slot && p.state == "playing"),
            "pad {slot}"
        );
    }

    // Two pads on one layer of one output can't go together.
    let refused = rig.session.fire_many(&[0, 1]).unwrap_err();
    assert!(matches!(refused, SessionError::Together(_)), "{refused}");
    let mut bad = rig.session.show().rundown.clone();
    bad[0].also = vec![1];
    assert!(rig.session.set_rundown(bad).is_err());
    // Clearing a pad takes it out of the lines it's fired with.
    rig.session.clear_pad(3).unwrap();
    assert_eq!(rig.session.show().rundown[0].also, [2]);
}

#[test]
fn outputs_on_two_nodes_start_together() {
    let nodes: Vec<Arc<Node>> = ["A", "B"]
        .iter()
        .map(|name| {
            Node::start(
                NodeConfig {
                    name: (*name).into(),
                    media_dirs: Vec::new(),
                    clock: NodeClock::Window,
                },
                Arc::new(TestMedia { format: FORMAT }),
            )
        })
        .collect();
    let servers: Vec<Server> = nodes
        .iter()
        .map(|n| Server::start(Arc::clone(n), "127.0.0.1:0").unwrap())
        .collect();
    let mut show = show();
    show.outputs = vec![
        OutputDoc {
            name: "Left".into(),
            node: "A".into(),
            channel: 0,
        },
        OutputDoc {
            name: "Right".into(),
            node: "B".into(),
            channel: 0,
        },
    ];
    show.nodes = ["A", "B"]
        .iter()
        .zip(&servers)
        .map(|(name, s)| NodeDoc {
            name: (*name).into(),
            address: s.addr().to_string(),
        })
        .collect();
    let mut right = pad(1, 200, 2, LayerDoc::Background);
    right.output = "Right".into();
    show.set_pad(right);
    let mut session = Session::new(
        show,
        Arc::new(TestMedia { format: FORMAT }),
        NodeClock::Offline,
        false,
    )
    .unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while session.status().outputs.iter().any(|o| o.status.is_none()) {
        assert!(
            std::time::Instant::now() < until,
            "the nodes never came online"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // Let the status polls carry each output's frame timing.
    std::thread::sleep(Duration::from_millis(300));
    let frames = session.fire_many(&[0, 1]).unwrap();
    // When each start is shown, back on this process's clock.
    let shown: Vec<i128> = nodes
        .iter()
        .zip(&frames)
        .map(|(node, &f)| {
            let at = node.frame_time(0, f).unwrap();
            i128::from(at) - i128::from(node.now())
        })
        .collect();
    // The two window outputs aren't genlocked, so their frames are in
    // different phases: the starts are within a frame (20 ms at 50p).
    // With genlocked cards they'd be on the same instant.
    let gap = (shown[0] - shown[1]).abs();
    assert!(gap <= 21_000_000, "{gap} ns apart");
    drop(session);
    drop(servers);
}
