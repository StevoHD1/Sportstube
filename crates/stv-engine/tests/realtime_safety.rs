//! Enforces the core real-time rule: `Renderer::tick` (and the frame
//! pool's reading end) never allocate or free. A counting global allocator
//! flags any heap activity on the thread while it is inside them.
//!
//! This file is its own test binary, so the allocator affects no other
//! tests.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use stv_engine::{
    EndAction, FrameDesc, FramePool, LoopCount, Marker, MarkerAction, PixelFormat, Start,
};

struct GuardedAlloc;

static VIOLATIONS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static IN_OUTPUT_THREAD: Cell<bool> = const { Cell::new(false) };
}

fn flag() {
    if IN_OUTPUT_THREAD.try_with(Cell::get).unwrap_or(false) {
        VIOLATIONS.fetch_add(1, Ordering::SeqCst);
    }
}

// SAFETY: forwards to the system allocator unchanged; only adds counting.
unsafe impl GlobalAlloc for GuardedAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        flag();
        // SAFETY: forwarded contract.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        flag();
        // SAFETY: forwarded contract.
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        flag();
        // SAFETY: forwarded contract.
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        flag();
        // SAFETY: forwarded contract.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOC: GuardedAlloc = GuardedAlloc;

fn guarded<R>(f: impl FnOnce() -> R) -> R {
    IN_OUTPUT_THREAD.with(|g| g.set(true));
    let r = f();
    IN_OUTPUT_THREAD.with(|g| g.set(false));
    r
}

fn guarded_ticks(h: &mut Harness, n: usize) {
    for _ in 0..n {
        let frame = h.frame;
        guarded(|| h.out.tick(frame, &mut h.comp));
        h.frame += 1;
        while h.ctl.poll_event().is_some() {}
    }
}

#[test]
fn tick_never_allocates_or_frees() {
    let mut h = Harness::new();
    let busy = plain(40)
        .marker(Marker::new(
            1,
            5,
            MarkerAction::Loop {
                to: 2,
                count: LoopCount::Times(2),
            },
        ))
        .marker(Marker::new(2, 8, MarkerAction::Jump { to: 12 }))
        .marker(Marker::new(
            3,
            14,
            MarkerAction::Start {
                player: P1,
                fade_in: 2,
            },
        ))
        .marker(Marker::new(
            4,
            16,
            MarkerAction::StopPlayer {
                player: P2,
                fade: 3,
            },
        ))
        .marker(Marker::new(5, 18, MarkerAction::Notify))
        .marker(Marker::new(6, 20, MarkerAction::Hold))
        .marker(Marker::new(7, 30, MarkerAction::FadeOut { frames: 4 }))
        .for_player(P0)
        .build()
        .unwrap();
    let vamp = plain(10)
        .marker(Marker::new(
            1,
            6,
            MarkerAction::Loop {
                to: 2,
                count: LoopCount::UntilReleased,
            },
        ))
        .marker(Marker::new(2, 8, MarkerAction::Stop))
        .build()
        .unwrap();
    let looping = plain(5).end_action(EndAction::Loop).build().unwrap();
    let held = plain(5)
        .end_action(EndAction::HoldLastFrame)
        .build()
        .unwrap();

    h.ctl.load(P0, busy).unwrap();
    h.ctl.load(P1, vamp).unwrap();
    h.ctl.load(P2, looping).unwrap();
    h.ctl.load(stv_engine::PlayerId(3), held).unwrap();
    h.ctl.start(P0, Start::RESTART).unwrap();
    h.ctl.start(P2, Start::RESTART.fade_in(3)).unwrap();
    h.ctl
        .start(stv_engine::PlayerId(3), Start::RESTART.at(4))
        .unwrap();
    guarded_ticks(&mut h, 25);

    // Every command, while things are playing.
    h.ctl.start(P0, Start::RESUME).unwrap();
    h.ctl.release(P1).unwrap();
    h.ctl.hold(P2).unwrap();
    h.ctl.seek(P2, 3).unwrap();
    h.ctl.start(P2, Start::RESUME.fade_in(2)).unwrap();
    h.ctl.fade_out(P2, 2).unwrap();
    guarded_ticks(&mut h, 10);
    h.ctl.start(P1, Start::RESTART.at(0)).unwrap(); // late start
    let soon = h.frame + 2;
    h.ctl.stop_at(P1, soon, 2).unwrap(); // timed stop with a fade
    guarded_ticks(&mut h, 6);
    h.ctl.start(P0, Start::RESTART).unwrap();
    guarded_ticks(&mut h, 2);
    let soon = h.frame + 1;
    h.ctl.stop_at(P0, soon, 0).unwrap(); // timed cut
    guarded_ticks(&mut h, 3);
    h.ctl.stop(P0).unwrap();
    h.ctl.stop_all(3).unwrap();
    guarded_ticks(&mut h, 10);

    // Replacing and unloading timelines sends the old ones back as
    // garbage instead of freeing them here.
    h.ctl.load(P0, plain(5).build().unwrap()).unwrap();
    h.ctl.unload(P1).unwrap();
    guarded_ticks(&mut h, 2);
    assert!(h.ctl.collect_garbage() >= 2);

    assert_eq!(
        VIOLATIONS.load(Ordering::SeqCst),
        0,
        "output thread allocated"
    );
    assert_eq!(h.ctl.dropped_events(), 0);
    assert_eq!(h.ctl.leaked_garbage(), 0);
}

#[test]
fn frame_pool_reader_never_allocates_or_frees() {
    let desc = FrameDesc {
        width: 1920,
        height: 1080,
        pixel: PixelFormat::V210,
    };
    let (mut fill, mut read) = FramePool::create(4, desc);
    for round in 0..20u64 {
        while let Some(mut f) = fill.take() {
            f.source_frame = round;
            fill.publish(f);
        }
        guarded(|| {
            while let Some(f) = read.pop() {
                assert_eq!(f.source_frame, round);
                read.recycle(f);
            }
        });
    }
    assert_eq!(VIOLATIONS.load(Ordering::SeqCst), 0, "reader allocated");
}
