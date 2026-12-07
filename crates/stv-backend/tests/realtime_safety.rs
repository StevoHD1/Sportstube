//! `Program::render` (the output thread's work each frame) never
//! allocates or frees, through loading, playing, restarting, holding,
//! fading, stopping, replacing and unloading media. A counting global
//! allocator flags any heap activity while it runs.
//!
//! This file is its own test binary, so the allocator affects no other
//! tests.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::*;
use stv_backend::video::Target;
use stv_engine::{EndAction, PixelFormat, PlayerId};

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

/// Renders `n` frames, counting heap activity inside `render` only.
fn guarded_frames(rig: &mut Rig, n: usize) {
    for _ in 0..n {
        std::thread::sleep(Duration::from_millis(2));
        let mut target = Target {
            data: &mut rig.video,
            row_bytes: PixelFormat::Bgra8.row_bytes(FORMAT.width()),
            width: FORMAT.width(),
            height: FORMAT.height(),
            pixel: PixelFormat::Bgra8,
        };
        let frame = rig.frame;
        IN_OUTPUT_THREAD.with(|g| g.set(true));
        rig.samples = rig.program.render(frame, &mut target, &mut rig.audio);
        IN_OUTPUT_THREAD.with(|g| g.set(false));
        rig.frame += 1;
        rig.output.update();
    }
}

#[test]
fn render_never_allocates_or_frees() {
    const P1: PlayerId = PlayerId(1);
    let mut rig = Rig::new();
    rig.load(P0, 30, EndAction::Loop);
    rig.load(P1, 20, EndAction::HoldLastFrame);
    guarded_frames(&mut rig, 3);

    // Play, restart while playing, play a second layer over it.
    rig.output.play(P0, 2).unwrap();
    guarded_frames(&mut rig, 12);
    rig.output.play(P0, 0).unwrap();
    guarded_frames(&mut rig, 10);
    rig.output.play(P1, 3).unwrap();
    guarded_frames(&mut rig, 30); // P1 reaches its end and holds.

    // Hold, resume, fade out, stop.
    rig.output.hold(P0).unwrap();
    guarded_frames(&mut rig, 3);
    rig.output.resume(P0).unwrap();
    guarded_frames(&mut rig, 6);
    rig.output.fade_out(P1, 4).unwrap();
    guarded_frames(&mut rig, 8);
    rig.output.stop(P0).unwrap();
    guarded_frames(&mut rig, 3);

    // Replace a player's media while it plays (the old media goes back
    // to be freed on the control side), then unload.
    rig.output.play(P0, 0).unwrap();
    guarded_frames(&mut rig, 6);
    rig.load(P0, 10, EndAction::Stop);
    guarded_frames(&mut rig, 4);
    rig.output.play(P0, 0).unwrap();
    guarded_frames(&mut rig, 6);
    rig.output.unload(P0).unwrap();
    rig.output.unload(P1).unwrap();
    guarded_frames(&mut rig, 3);

    assert_eq!(VIOLATIONS.load(Ordering::SeqCst), 0);
    assert_eq!(rig.output.status().rendered, rig.frame);
}
