//! An output end to end, offline: pre-roll, engine, picture and audio.

mod common;

use std::sync::atomic::Ordering;

use common::*;
use stv_engine::EndAction;

#[test]
fn plays_a_clip_frame_accurately() {
    let mut rig = Rig::new();
    rig.load(P0, 20, EndAction::Stop);
    rig.run(2);
    let at = rig.output.play(P0, 0).unwrap();
    let before = (at - rig.frame) as usize;
    assert_eq!(rig.run(before), vec![None; before]);
    assert_eq!(rig.run(20), some(0..20));
    assert_eq!(rig.run(2), [None, None]);
    let status = rig.output.status();
    assert_eq!(status.repeated, 0);
    assert_eq!(status.empty, 0);
    assert_eq!(status.players[0].state, "stopped");
}

#[test]
fn stop_and_play_again_starts_clean() {
    let mut rig = Rig::new();
    rig.load(P0, 100, EndAction::Stop);
    rig.output.play(P0, 0).unwrap();
    rig.run(LEAD as usize + 10);
    rig.output.stop(P0).unwrap();
    assert_eq!(rig.run(2), [None, None]);
    let at = rig.output.play(P0, 0).unwrap();
    rig.run((at - rig.frame) as usize);
    assert_eq!(rig.run(5), some(0..5));
    assert_eq!(rig.output.status().repeated, 0);
}

const LEAD: u64 = stv_backend::LEAD_FRAMES;

#[test]
fn restart_while_playing_switches_on_its_frame() {
    let mut rig = Rig::new();
    rig.load(P0, 100, EndAction::Stop);
    let at = rig.output.play(P0, 0).unwrap();
    rig.run((at - rig.frame) as usize + 10);
    let at = rig.output.play(P0, 0).unwrap();
    let carry_on = (at - rig.frame) as usize;
    let shown = rig.run(carry_on + 3);
    // The first pass carries on until the restart frame, then frame 0.
    assert_eq!(shown[..carry_on], some(10..10 + carry_on as u64)[..]);
    assert_eq!(shown[carry_on..], some(0..3)[..]);
    assert_eq!(rig.output.status().repeated, 0);
}

#[test]
fn hold_and_resume() {
    let mut rig = Rig::new();
    rig.load(P0, 100, EndAction::Stop);
    let at = rig.output.play(P0, 0).unwrap();
    rig.run((at - rig.frame) as usize + 5);
    rig.output.hold(P0).unwrap();
    assert_eq!(rig.run(3), [Some(4), Some(4), Some(4)]);
    // A held frame is silent.
    assert!(rig.left().iter().all(|&s| s == 0));
    let at = rig.output.resume(P0).unwrap();
    let wait = (at - rig.frame) as usize;
    assert_eq!(rig.run(wait), vec![Some(4); wait]);
    assert_eq!(rig.run(3), some(5..8));
    assert_eq!(rig.output.status().repeated, 0);
}

#[test]
fn audio_is_continuous_and_lined_up_with_the_picture() {
    let mut rig = Rig::new();
    rig.load(P0, 60, EndAction::Stop);
    let at = rig.output.play(P0, 0).unwrap();
    rig.run((at - rig.frame) as usize);
    let mut got = Vec::new();
    for f in 0..50 {
        assert_eq!(rig.step(), Some(f));
        got.extend(rig.left());
    }
    let clip = clip_audio(60);
    let expected: Vec<i32> = clip.samples[..got.len() * 2]
        .iter()
        .step_by(2)
        .map(|s| (s * i32::MAX as f32) as i32)
        .collect();
    assert_eq!(got, expected);
}

#[test]
fn fade_out_fades_picture_and_sound_then_cues_the_top() {
    let mut rig = Rig::new();
    rig.load(P0, 200, EndAction::Stop);
    let at = rig.output.play(P0, 0).unwrap();
    rig.run((at - rig.frame) as usize + 5);
    rig.output.fade_out(P0, 4).unwrap();
    let mut keys = Vec::new();
    let mut peaks = Vec::new();
    for _ in 0..6 {
        rig.step();
        keys.push(rig.video[3]);
        peaks.push(
            rig.left()
                .iter()
                .map(|s| s.unsigned_abs())
                .max()
                .unwrap_or(0),
        );
    }
    // The key (alpha) steps down over 4 frames, then the output is idle.
    assert!(keys.windows(2).all(|w| w[1] <= w[0]), "{keys:?}");
    assert_eq!(keys[4..], [0, 0]);
    assert!(peaks.windows(2).all(|w| w[1] <= w[0]), "{peaks:?}");
    assert_eq!(peaks[5], 0);
    // The pre-roll was cued from the top again: the next GO is clean.
    let at = rig.output.play(P0, 0).unwrap();
    rig.run((at - rig.frame) as usize);
    assert_eq!(rig.run(3), some(0..3));
    assert_eq!(rig.output.status().repeated, 0);
}

#[test]
fn higher_player_is_on_top() {
    let mut rig = Rig::new();
    rig.load(P0, 100, EndAction::Stop);
    rig.load(stv_engine::PlayerId(1), 100, EndAction::Stop);
    rig.output.play(P0, 0).unwrap();
    rig.run(LEAD as usize + 20);
    let at = rig.output.play(stv_engine::PlayerId(1), 0).unwrap();
    rig.run((at - rig.frame) as usize);
    // Player 1 (on top) starts from 0 while player 0 carries on below.
    assert_eq!(rig.run(2), some(0..2));
    rig.output.stop(stv_engine::PlayerId(1)).unwrap();
    let below = rig.step().unwrap();
    assert!(below > 20, "player 0 shows again: {below}");
    let status = rig.output.status();
    assert_eq!(status.repeated, 0);
    assert_eq!(status.players[0].state, "playing");
    assert!(rig.output.status().rendered > 0);
    let _ = Ordering::Relaxed;
}

#[test]
fn status_serializes() {
    let mut rig = Rig::new();
    rig.load(P0, 10, EndAction::Loop);
    let json = serde_json::to_value(rig.output.status()).unwrap();
    assert_eq!(json["format"], "720p50");
    assert_eq!(json["players"][0]["clip"], "test");
    assert_eq!(json["players"][0]["length"], 10);
}

#[test]
fn replacing_cuts_on_the_start_frame() {
    let p1 = stv_engine::PlayerId(1);
    let mut rig = Rig::new();
    rig.load(p1, 100, EndAction::Stop);
    rig.load(P0, 100, EndAction::Stop);
    let at = rig.output.play(p1, 0).unwrap();
    rig.run((at - rig.frame) as usize + 10);
    // P0 (below) replaces P1 (on top): without the timed stop, P1 would
    // keep covering it.
    let at = rig.output.play_replacing(P0, 0, Some((p1, 0))).unwrap();
    let before = (at - rig.frame) as usize;
    let shown = rig.run(before + 3);
    assert_eq!(shown[..before], some(10..10 + before as u64)[..]);
    assert_eq!(shown[before..], some(0..3)[..]);
    assert_eq!(rig.output.state(p1), stv_engine::PlayState::Stopped);
    let events = rig.output.take_events();
    assert!(
        events
            .iter()
            .any(|e| e.frame == at && e.kind == stv_engine::EventKind::Stopped { player: p1 })
    );
}
