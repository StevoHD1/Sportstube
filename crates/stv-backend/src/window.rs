//! The window output: renders on its own clock (no card) into BGRA frames
//! the app shows in a window. For testing without a DeckLink card, and as
//! a preview.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use rtrb::{Consumer, Producer, RingBuffer};
use stv_engine::{Frames, PixelFormat, VideoFormat};

use crate::program::{OutputStats, Program};
use crate::video::Target;

/// One rendered frame: BGRA picture and its audio.
pub struct RenderedFrame {
    pub frame: Frames,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
    pub audio: Vec<i32>,
    pub audio_samples: u32,
}

impl RenderedFrame {
    fn new(format: VideoFormat, audio_len: usize) -> Self {
        Self {
            frame: 0,
            width: format.width(),
            height: format.height(),
            data: vec![0; PixelFormat::Bgra8.frame_bytes(format.width(), format.height())],
            audio: vec![0; audio_len],
            audio_samples: 0,
        }
    }

    pub fn row_bytes(&self) -> usize {
        PixelFormat::Bgra8.row_bytes(self.width)
    }
}

/// Frames for the app: the window thread passes finished frames here and
/// takes back ones the app is done with.
pub struct PreviewFrames {
    ready: Consumer<Box<RenderedFrame>>,
    free: Producer<Box<RenderedFrame>>,
    latest: Option<Box<RenderedFrame>>,
}

impl PreviewFrames {
    /// The newest rendered frame, if any yet.
    pub fn latest(&mut self) -> Option<&RenderedFrame> {
        while let Ok(newer) = self.ready.pop() {
            if let Some(old) = self.latest.replace(newer) {
                let _ = self.free.push(old);
            }
        }
        self.latest.as_deref()
    }
}

/// The running window output. Dropping it stops the clock thread.
pub struct WindowClock {
    /// When frame 0 was due: frame `n` is shown at `epoch` plus `n`
    /// frame periods.
    pub epoch: Instant,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl WindowClock {
    pub fn start(
        mut program: Program,
        format: VideoFormat,
        stats: Arc<OutputStats>,
    ) -> (WindowClock, PreviewFrames) {
        let audio_len = program.max_audio_samples() * program.channels();
        let (mut free_tx, mut free_rx) = RingBuffer::new(3);
        let (mut ready_tx, ready_rx) = RingBuffer::new(3);
        for _ in 0..2 {
            let _ = free_tx.push(Box::new(RenderedFrame::new(format, audio_len)));
        }
        let mut scratch = Box::new(RenderedFrame::new(format, audio_len));
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let rate = format.frame_rate();
        let start = Instant::now();
        let thread = std::thread::Builder::new()
            .name("stv-window-output".into())
            .spawn(move || {
                let mut n: Frames = 0;
                while !stop_thread.load(Ordering::Relaxed) {
                    let due = start + Duration::from_nanos(rate.frame_to_nanos(n) as u64);
                    let now = Instant::now();
                    if now < due {
                        std::thread::sleep(due - now);
                    } else {
                        // More than two frames behind: skip ahead, as a card
                        // would drop them.
                        let current = rate.nanos_to_frame((now - start).as_nanos());
                        if current > n + 2 {
                            stats.skipped.fetch_add(current - n, Ordering::Relaxed);
                            n = current;
                        }
                    }
                    let mut buf: Option<Box<RenderedFrame>> = free_rx.pop().ok();
                    let out: &mut RenderedFrame = match buf.as_deref_mut() {
                        Some(b) => b,
                        None => &mut scratch,
                    };
                    let row_bytes = out.row_bytes();
                    let mut target = Target {
                        data: &mut out.data,
                        row_bytes,
                        width: out.width,
                        height: out.height,
                        pixel: PixelFormat::Bgra8,
                    };
                    out.audio_samples = program.render(n, &mut target, &mut out.audio);
                    out.frame = n;
                    if let Some(b) = buf {
                        // Cannot be full: there are only three frames.
                        if let Err(rtrb::PushError::Full(b)) = ready_tx.push(b) {
                            std::mem::forget(b);
                        }
                    }
                    n += 1;
                }
            })
            .ok();
        (
            WindowClock {
                epoch: start,
                stop,
                thread,
            },
            PreviewFrames {
                ready: ready_rx,
                free: free_tx,
                latest: None,
            },
        )
    }
}

impl Drop for WindowClock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
