//! Marker actions, on exact frames.

mod common;

use common::*;
use stv_engine::{EventKind, LoopCount, Marker, MarkerAction, MarkerId, PlayState, Start};

fn jump(id: u64, at: u64, to: u64) -> Marker {
    Marker::new(id, at, MarkerAction::Jump { to })
}

fn looped(id: u64, at: u64, to: u64, count: LoopCount) -> Marker {
    Marker::new(id, at, MarkerAction::Loop { to, count })
}

fn play(h: &mut Harness, tl: stv_engine::Timeline) {
    h.ctl.load(P0, tl).unwrap();
    h.ctl.start(P0, Start::RESTART).unwrap();
}

#[test]
fn jump_happens_before_the_marker_frame_is_shown() {
    let mut h = Harness::new();
    play(&mut h, with_markers(20, &[jump(1, 3, 10)]));
    assert_eq!(
        h.run(P0, 6),
        [Some(0), Some(1), Some(2), Some(10), Some(11), Some(12)]
    );
    let reached = h.events_where(|k| matches!(k, EventKind::MarkerReached { .. }));
    assert_eq!(
        reached,
        [(
            3,
            EventKind::MarkerReached {
                player: P0,
                marker: MarkerId(1),
                position: 3
            }
        )]
    );
}

#[test]
fn loop_times_plays_the_section_n_plus_one_times_and_rearms() {
    let mut h = Harness::new();
    // Section 2..4 plays 3 times, then on to the end; Loop at end replays.
    let tl = plain(6)
        .marker(looped(1, 4, 2, LoopCount::Times(2)))
        .end_action(stv_engine::EndAction::Loop)
        .build()
        .unwrap();
    play(&mut h, tl);
    let pass = [0, 1, 2, 3, 2, 3, 2, 3, 4, 5];
    let mut expected: Vec<_> = pass.iter().map(|&f| Some(f)).collect();
    expected.extend(expected.clone());
    assert_eq!(h.run(P0, 20), expected);
}

#[test]
fn infinite_loop_keeps_looping() {
    let mut h = Harness::new();
    play(
        &mut h,
        with_markers(10, &[looped(1, 3, 1, LoopCount::Infinite)]),
    );
    let shown = h.run(P0, 9);
    assert_eq!(shown, [0, 1, 2, 1, 2, 1, 2, 1, 2].map(Some).to_vec());
}

#[test]
fn vamp_loops_until_released_then_exits_at_the_loop_point() {
    let mut h = Harness::new();
    play(
        &mut h,
        with_markers(8, &[looped(1, 4, 2, LoopCount::UntilReleased)]),
    );
    assert_eq!(h.run(P0, 7), [0, 1, 2, 3, 2, 3, 2].map(Some).to_vec());
    assert!(h.ctl.is_vamping(P0));
    h.ctl.release(P0).unwrap();
    // Finishes the pass (3), passes the marker, plays out.
    assert_eq!(h.run(P0, 5), [3, 4, 5, 6, 7].map(Some).to_vec());
    assert!(!h.ctl.is_vamping(P0));
}

#[test]
fn hold_marker_freezes_on_its_frame() {
    let mut h = Harness::new();
    play(
        &mut h,
        with_markers(10, &[Marker::new(1, 3, MarkerAction::Hold)]),
    );
    assert_eq!(h.run(P0, 6), [0, 1, 2, 3, 3, 3].map(Some).to_vec());
    assert_eq!(h.ctl.state(P0), PlayState::Held);
    h.ctl.start(P0, Start::RESUME).unwrap();
    // Continues after the held frame, and the marker doesn't fire again.
    assert_eq!(h.run(P0, 3), [4, 5, 6].map(Some).to_vec());
}

#[test]
fn stop_marker_takes_the_player_off_on_its_frame() {
    let mut h = Harness::new();
    play(
        &mut h,
        with_markers(10, &[Marker::new(1, 2, MarkerAction::Stop)]),
    );
    assert_eq!(h.run(P0, 4), [Some(0), Some(1), None, None]);
    assert_eq!(h.ctl.position(P0), 0);
}

#[test]
fn fade_out_marker() {
    let mut h = Harness::new();
    play(
        &mut h,
        with_markers(
            10,
            &[Marker::new(1, 2, MarkerAction::FadeOut { frames: 1 })],
        ),
    );
    assert_eq!(h.opacities(P0, 4), [1.0, 1.0, 0.5, 0.0]);
}

#[test]
fn markers_where_the_playhead_lands_do_not_fire() {
    let mut h = Harness::new();
    // Jumping onto a marker doesn't fire it; a jump to itself terminates.
    play(
        &mut h,
        with_markers(10, &[jump(1, 2, 5), jump(2, 5, 0), jump(3, 7, 7)]),
    );
    assert_eq!(h.run(P0, 6), [0, 1, 5, 6, 7, 8].map(Some).to_vec());
}

#[test]
fn several_markers_on_one_frame_fire_in_order_until_one_moves() {
    let mut h = Harness::new();
    let notify = |id| Marker::new(id, 2, MarkerAction::Notify);
    play(
        &mut h,
        with_markers(10, &[notify(1), jump(2, 2, 6), notify(3)]),
    );
    h.run(P0, 4);
    let ids: Vec<u64> = h
        .events_where(|k| matches!(k, EventKind::MarkerReached { .. }))
        .into_iter()
        .map(|(_, k)| match k {
            EventKind::MarkerReached { marker, .. } => marker.0,
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(ids, [1, 2]);
}

#[test]
fn start_and_stop_other_players_on_the_exact_frame_whatever_their_order() {
    // P2 (prepared last) starts P0 (prepared first) and stops P1.
    let mut h = Harness::new();
    h.ctl.load(P0, plain(10).build().unwrap()).unwrap();
    h.ctl.load(P1, plain(10).build().unwrap()).unwrap();
    let driver = plain(10)
        .marker(Marker::new(
            1,
            3,
            MarkerAction::Start {
                player: P0,
                fade_in: 0,
            },
        ))
        .marker(Marker::new(
            2,
            3,
            MarkerAction::StopPlayer {
                player: P1,
                fade: 0,
            },
        ))
        .for_player(P2)
        .build()
        .unwrap();
    h.ctl.load(P2, driver).unwrap();
    h.ctl.start(P1, Start::RESTART).unwrap();
    h.ctl.start(P2, Start::RESTART).unwrap();
    let shown: Vec<(Option<u64>, Option<u64>, Option<u64>)> = (0..5)
        .map(|_| {
            let layers = h.step();
            let of = |p| {
                layers
                    .iter()
                    .find(|l| l.player == p)
                    .map(|l| l.source_frame)
            };
            (of(P0), of(P1), of(P2))
        })
        .collect();
    assert_eq!(
        shown,
        [
            (None, Some(0), Some(0)),
            (None, Some(1), Some(1)),
            (None, Some(2), Some(2)),
            // Frame 3: P0 starts, P1 is gone, on the same frame.
            (Some(0), None, Some(3)),
            (Some(1), None, Some(4)),
        ]
    );
    assert_eq!(
        h.events_where(|k| matches!(k, EventKind::Triggered { .. })),
        [(3, EventKind::Triggered { player: P0, by: P2 })]
    );
}

#[test]
fn chains_of_starts_stay_exact() {
    // P0 starts P1 at 2; P1 starts P2 two frames into it.
    let mut h = Harness::new();
    let start = |id, at, player| Marker::new(id, at, MarkerAction::Start { player, fade_in: 0 });
    h.ctl
        .load(P0, with_markers(10, &[start(1, 2, P1)]))
        .unwrap();
    h.ctl
        .load(P1, with_markers(10, &[start(1, 2, P2)]))
        .unwrap();
    h.ctl.load(P2, plain(10).build().unwrap()).unwrap();
    h.ctl.start(P0, Start::RESTART).unwrap();
    let first: Vec<Option<u64>> = (0..6)
        .map(|_| {
            h.step()
                .iter()
                .find(|l| l.player == P2)
                .map(|l| l.source_frame)
        })
        .collect();
    assert_eq!(first, [None, None, None, None, Some(0), Some(1)]);
}

#[test]
fn start_marker_releases_a_vamping_player() {
    let mut h = Harness::new();
    h.ctl
        .load(
            P0,
            with_markers(8, &[looped(1, 3, 1, LoopCount::UntilReleased)]),
        )
        .unwrap();
    h.ctl
        .load(
            P1,
            with_markers(
                20,
                &[Marker::new(
                    1,
                    4,
                    MarkerAction::Start {
                        player: P0,
                        fade_in: 0,
                    },
                )],
            ),
        )
        .unwrap();
    h.ctl.start(P0, Start::RESTART).unwrap();
    h.ctl.start(P1, Start::RESTART).unwrap();
    // P0 vamps 1..3; P1's marker on frame 4 releases it rather than
    // restarting it, so it exits at the next pass of the loop point.
    let shown = h.run(P0, 9);
    assert_eq!(shown, [0, 1, 2, 1, 2, 3, 4, 5, 6].map(Some).to_vec());
    assert!(
        h.events_where(|k| matches!(k, EventKind::Triggered { .. }))
            .is_empty()
    );
}
