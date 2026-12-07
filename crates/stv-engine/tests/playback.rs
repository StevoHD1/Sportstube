//! Transport, end behaviour, fades and timed starts.

mod common;

use common::*;
use stv_engine::{Clip, EndAction, EventKind, PlayState, SourceId, Start, Timeline, VideoFormat};

#[test]
fn plays_every_frame_then_leaves_the_screen() {
    let mut h = Harness::new();
    h.ctl.load(P0, plain(5).build().unwrap()).unwrap();
    assert_eq!(h.run(P0, 2), [None, None]);
    h.ctl.start(P0, Start::RESTART).unwrap();
    let mut expected = frames(0..5);
    expected.extend([None, None]);
    assert_eq!(h.run(P0, 7), expected);
    // Started on frame 2; ran off the end on frame 7.
    assert_eq!(
        h.events_where(|k| matches!(
            k,
            EventKind::Started { .. } | EventKind::ReachedEnd { .. } | EventKind::Stopped { .. }
        )),
        [
            (
                2,
                EventKind::Started {
                    player: P0,
                    position: 0
                }
            ),
            (7, EventKind::ReachedEnd { player: P0 }),
            (7, EventKind::Stopped { player: P0 }),
        ]
    );
    assert_eq!(h.ctl.state(P0), PlayState::Stopped);
}

#[test]
fn hold_last_frame_and_loop_at_end() {
    let mut h = Harness::new();
    let tl = plain(3)
        .end_action(EndAction::HoldLastFrame)
        .build()
        .unwrap();
    h.ctl.load(P0, tl).unwrap();
    h.ctl.start(P0, Start::RESTART).unwrap();
    assert_eq!(
        h.run(P0, 6),
        [Some(0), Some(1), Some(2), Some(2), Some(2), Some(2)]
    );
    assert_eq!(h.ctl.state(P0), PlayState::Held);

    let tl = plain(3).end_action(EndAction::Loop).build().unwrap();
    h.ctl.load(P1, tl).unwrap();
    h.ctl.start(P1, Start::RESTART).unwrap();
    assert_eq!(
        h.run(P1, 7),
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
fn clips_map_to_source_frames_and_gaps_show_nothing() {
    let mut h = Harness::new();
    let tl = Timeline::builder()
        .clip(Clip::new(SourceId(7), 2).from_source_frame(100))
        .clip(Clip::new(SourceId(8), 2).at(4))
        .build()
        .unwrap();
    h.ctl.load(P0, tl).unwrap();
    h.ctl.start(P0, Start::RESTART).unwrap();
    let shown: Vec<_> = (0..6)
        .map(|_| h.step().first().map(|l| (l.source.0, l.source_frame)))
        .collect();
    assert_eq!(
        shown,
        [
            Some((7, 100)),
            Some((7, 101)),
            None,
            None,
            Some((8, 0)),
            Some((8, 1))
        ]
    );
}

#[test]
fn hold_freezes_on_the_frame_shown_and_resume_continues() {
    let mut h = Harness::new();
    h.ctl.load(P0, plain(20).build().unwrap()).unwrap();
    h.ctl.start(P0, Start::RESTART).unwrap();
    assert_eq!(h.run(P0, 3), frames(0..3));
    h.ctl.hold(P0).unwrap();
    assert_eq!(h.run(P0, 3), [Some(2), Some(2), Some(2)]);
    assert_eq!(h.ctl.state(P0), PlayState::Held);
    assert_eq!(h.ctl.position(P0), 2);
    h.ctl.start(P0, Start::RESUME).unwrap();
    assert_eq!(h.run(P0, 3), frames(3..6));
}

#[test]
fn stop_cuts_and_rewinds_seek_moves() {
    let mut h = Harness::new();
    h.ctl.load(P0, plain(20).build().unwrap()).unwrap();
    h.ctl.start(P0, Start::RESTART).unwrap();
    h.run(P0, 4);
    h.ctl.stop(P0).unwrap();
    assert_eq!(h.run(P0, 1), [None]);
    h.ctl.start(P0, Start::RESUME).unwrap();
    assert_eq!(h.run(P0, 2), frames(0..2));
    h.ctl.seek(P0, 10).unwrap();
    assert_eq!(h.run(P0, 2), frames(10..12));
    // Seeking past the end clamps to the last frame.
    h.ctl.seek(P0, 99).unwrap();
    assert_eq!(h.run(P0, 2), [Some(19), None]);
}

#[test]
fn fades_have_exact_levels() {
    let mut h = Harness::new();
    h.ctl.load(P0, plain(100).build().unwrap()).unwrap();
    h.ctl.start(P0, Start::RESTART.fade_in(3)).unwrap();
    assert_eq!(h.opacities(P0, 5), [0.25, 0.5, 0.75, 1.0, 1.0]);
    h.ctl.fade_out(P0, 3).unwrap();
    assert_eq!(h.opacities(P0, 5), [0.75, 0.5, 0.25, 0.0, 0.0]);
    assert_eq!(h.ctl.state(P0), PlayState::Stopped);
    // Stopped on the first frame without it.
    let stopped = h.events_where(|k| matches!(k, EventKind::Stopped { .. }));
    assert_eq!(stopped, [(8, EventKind::Stopped { player: P0 })]);
}

#[test]
fn fade_out_during_fade_in_starts_from_the_current_level() {
    let mut h = Harness::new();
    h.ctl.load(P0, plain(100).build().unwrap()).unwrap();
    h.ctl.start(P0, Start::RESTART.fade_in(3)).unwrap();
    assert_eq!(h.opacities(P0, 2), [0.25, 0.5]);
    h.ctl.fade_out(P0, 1).unwrap();
    assert_eq!(h.opacities(P0, 2), [0.25, 0.0]);
}

#[test]
fn stop_all_fades_everything_on_screen() {
    let mut h = Harness::new();
    for p in [P0, P1] {
        h.ctl.load(p, plain(100).build().unwrap()).unwrap();
        h.ctl.start(p, Start::RESTART).unwrap();
    }
    assert_eq!(h.step().len(), 2);
    h.ctl.hold(P1).unwrap();
    h.ctl.stop_all(1).unwrap();
    let layers = h.step();
    assert!(layers.iter().all(|l| l.opacity == 0.5), "{layers:?}");
    assert!(h.step().is_empty());
}

#[test]
fn layers_are_ordered_by_player() {
    let mut h = Harness::new();
    for p in [P2, P0, P1] {
        h.ctl.load(p, plain(10).build().unwrap()).unwrap();
        h.ctl.start(p, Start::RESTART).unwrap();
    }
    let players: Vec<_> = h.step().iter().map(|l| l.player).collect();
    assert_eq!(players, [P0, P1, P2]);
    assert_eq!(h.comp.top().unwrap().player, P2);
}

#[test]
fn timed_start_lands_on_its_frame() {
    let mut h = Harness::new();
    h.ctl.load(P0, plain(10).build().unwrap()).unwrap();
    h.ctl.start(P0, Start::RESTART.at(5)).unwrap();
    let shown = h.run(P0, 8);
    assert_eq!(
        shown,
        [None, None, None, None, None, Some(0), Some(1), Some(2)]
    );
    assert!(
        h.events_where(|k| matches!(k, EventKind::LateStart { .. }))
            .is_empty()
    );
}

#[test]
fn late_timed_start_starts_now_and_is_reported() {
    let mut h = Harness::new();
    h.ctl.load(P0, plain(10).build().unwrap()).unwrap();
    h.run(P0, 6);
    h.ctl.start(P0, Start::RESTART.at(2)).unwrap();
    assert_eq!(h.run(P0, 2), frames(0..2));
    assert_eq!(
        h.events_where(|k| matches!(k, EventKind::LateStart { .. })),
        [(
            6,
            EventKind::LateStart {
                player: P0,
                late: 4
            }
        )]
    );
}

#[test]
fn stop_cancels_a_pending_start() {
    let mut h = Harness::new();
    h.ctl.load(P0, plain(10).build().unwrap()).unwrap();
    h.ctl.start(P0, Start::RESTART.at(3)).unwrap();
    h.run(P0, 1);
    h.ctl.stop(P0).unwrap();
    assert!(h.run(P0, 5).iter().all(Option::is_none));
}

#[test]
fn timed_stop_and_start_replace_on_the_same_frame() {
    let mut h = Harness::new();
    h.ctl.load(P0, plain(50).build().unwrap()).unwrap();
    h.ctl.load(P1, plain(50).build().unwrap()).unwrap();
    // P1 (on top) plays; P0 replaces it on frame 6.
    h.ctl.start(P1, Start::RESTART).unwrap();
    h.run(P1, 2);
    h.ctl.start(P0, Start::RESTART.at(6)).unwrap();
    h.ctl.stop_at(P1, 6, 0).unwrap();
    let tops: Vec<_> = (0..6)
        .map(|_| {
            let layers = h.step();
            layers.last().map(|l| (l.player, l.source_frame))
        })
        .collect();
    assert_eq!(
        tops,
        [
            Some((P1, 2)),
            Some((P1, 3)),
            Some((P1, 4)),
            Some((P1, 5)),
            Some((P0, 0)),
            Some((P0, 1))
        ]
    );
    assert_eq!(h.ctl.state(P1), stv_engine::PlayState::Stopped);
}

#[test]
fn timed_stop_can_fade_and_a_new_start_cancels_it() {
    let mut h = Harness::new();
    h.ctl.load(P0, plain(50).build().unwrap()).unwrap();
    h.ctl.start(P0, Start::RESTART).unwrap();
    h.run(P0, 1);
    h.ctl.stop_at(P0, 3, 3).unwrap();
    // Frames 1 and 2 at full level, then a 3-frame fade, then off.
    let levels = h.opacities(P0, 7);
    assert_eq!(levels, [1.0, 1.0, 0.75, 0.5, 0.25, 0.0, 0.0]);
    // A start after the stop was sent cancels it.
    h.ctl.start(P0, Start::RESTART).unwrap();
    h.run(P0, 1);
    let soon = h.frame + 2;
    h.ctl.stop_at(P0, soon, 0).unwrap();
    h.ctl.start(P0, Start::RESUME).unwrap();
    assert!(h.run(P0, 10).iter().all(Option::is_some));
}

#[test]
fn audio_cadence_follows_the_output_frame() {
    let mut h = Harness::with_format(VideoFormat::Hd1080i5994);
    let samples: Vec<u32> = (0..5)
        .map(|_| {
            h.step();
            h.comp.audio_samples
        })
        .collect();
    // 29.97 frames: 1601.6 samples each, 8008 per 5 frames.
    assert_eq!(samples.iter().sum::<u32>(), 8008);
}

#[test]
fn reload_stops_and_replaced_timelines_are_freed_on_the_control_side() {
    let mut h = Harness::new();
    h.ctl.load(P0, plain(10).build().unwrap()).unwrap();
    h.ctl.start(P0, Start::RESTART).unwrap();
    h.run(P0, 2);
    h.ctl.load(P0, plain(10).build().unwrap()).unwrap();
    assert_eq!(h.run(P0, 1), [None]);
    assert_eq!(h.ctl.collect_garbage(), 1);
    h.ctl.unload(P0).unwrap();
    h.step();
    assert_eq!(h.ctl.collect_garbage(), 1);
    assert_eq!(h.ctl.leaked_garbage(), 0);
    assert_eq!(h.ctl.dropped_events(), 0);
}

#[test]
fn invalid_players_are_rejected() {
    let h = Harness::new();
    let mut ctl = h.ctl;
    assert!(ctl.start(stv_engine::PlayerId(4), Start::RESTART).is_err());
    let tl = with_markers(
        10,
        &[stv_engine::Marker::new(
            1,
            5,
            stv_engine::MarkerAction::Start {
                player: stv_engine::PlayerId(9),
                fade_in: 0,
            },
        )],
    );
    assert!(ctl.load(P0, tl).is_err());
}
