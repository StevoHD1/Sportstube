//! The predicted path must match what the engine shows, for any timeline,
//! when the player is left alone.

mod common;

use common::*;
use stv_engine::{
    Clip, EndAction, LoopCount, Marker, MarkerAction, PathStart, PlayState, SourceId, Start,
    Timeline,
};

/// Small deterministic generator (no external crates).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn random_timeline(rng: &mut Rng) -> Timeline {
    let mut b = Timeline::builder();
    // 1–3 clips with gaps.
    let mut at = rng.below(3);
    for i in 0..1 + rng.below(3) {
        let len = 2 + rng.below(12);
        b = b.clip(
            Clip::new(SourceId(i as u32 + 1), len)
                .at(at)
                .from_source_frame(rng.below(50)),
        );
        at += len + rng.below(4);
    }
    let length = at;
    b = b.length(length);
    for id in 0..rng.below(5) {
        let pos = rng.below(length + 1);
        let to = rng.below(length);
        let action = match rng.below(9) {
            0 => MarkerAction::Jump { to },
            1 => MarkerAction::Loop {
                to,
                count: LoopCount::Times(rng.below(3) as u32),
            },
            2 => MarkerAction::Loop {
                to,
                count: LoopCount::Infinite,
            },
            3 => MarkerAction::Loop {
                to,
                count: LoopCount::UntilReleased,
            },
            4 => MarkerAction::Hold,
            5 => MarkerAction::Stop,
            6 => MarkerAction::FadeOut {
                frames: rng.below(5) as u32,
            },
            _ => MarkerAction::Notify,
        };
        b = b.marker(Marker::new(id, pos, action));
    }
    b = b.end_action(match rng.below(3) {
        0 => EndAction::Stop,
        1 => EndAction::HoldLastFrame,
        _ => EndAction::Loop,
    });
    b.build().unwrap()
}

/// What the engine shows from a restart, until it stops or freezes.
fn engine_path(tl: &Timeline, frames: usize) -> Vec<Option<(SourceId, u64)>> {
    let mut h = Harness::new();
    h.ctl.load(P0, tl.clone()).unwrap();
    h.ctl.start(P0, Start::RESTART).unwrap();
    let mut shown = Vec::new();
    for _ in 0..frames {
        let layers = h.step();
        let state = h.ctl.state(P0);
        if state == PlayState::Stopped {
            break;
        }
        shown.push(
            layers
                .iter()
                .find(|l| l.player == P0)
                .map(|l| (l.source, l.source_frame)),
        );
        if state == PlayState::Held {
            break;
        }
    }
    shown
}

#[test]
fn prediction_matches_the_engine() {
    let mut rng = Rng(0x5eed);
    for case in 0..2000 {
        let tl = random_timeline(&mut rng);
        let engine = engine_path(&tl, 200);
        let predicted: Vec<_> = tl
            .path(PathStart::TOP)
            .take(200)
            .map(|f| f.source)
            .collect();
        assert_eq!(engine, predicted, "case {case}: {tl:#?}");
    }
}

#[test]
fn resume_after_hold_continues_through_the_next_markers() {
    let tl = Timeline::builder()
        .clip(Clip::new(SourceId(1), 10))
        .marker(Marker::new(1, 3, MarkerAction::Hold))
        .marker(Marker::new(2, 4, MarkerAction::Jump { to: 8 }))
        .build()
        .unwrap();
    let from_hold = PathStart {
        position: 4,
        landed: false,
        released: false,
    };
    let positions: Vec<u64> = tl.path(from_hold).map(|f| f.position).collect();
    assert_eq!(positions, [8, 9]);
    let top: Vec<u64> = tl.path(PathStart::TOP).map(|f| f.position).collect();
    assert_eq!(top, [0, 1, 2, 3]);
}

#[test]
fn released_vamp_exits() {
    let tl = Timeline::builder()
        .clip(Clip::new(SourceId(1), 6))
        .marker(Marker::new(
            1,
            4,
            MarkerAction::Loop {
                to: 2,
                count: LoopCount::UntilReleased,
            },
        ))
        .build()
        .unwrap();
    let vamping: Vec<u64> = tl
        .path(PathStart::TOP)
        .take(8)
        .map(|f| f.position)
        .collect();
    assert_eq!(vamping, [0, 1, 2, 3, 2, 3, 2, 3]);
    let released = PathStart {
        position: 3,
        landed: true,
        released: true,
    };
    let out: Vec<u64> = tl.path(released).map(|f| f.position).collect();
    assert_eq!(out, [3, 4, 5]);
}
