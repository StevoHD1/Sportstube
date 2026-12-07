//! Pre-roll: decoding a player's frames ahead of time.
//!
//! A pre-roll thread follows the player's predicted path
//! ([`stv_engine::Path`]) and decodes each frame it will show into a
//! [`FramePool`]. On the output thread, [`PrerollReader::frame`] picks up
//! the frame the engine asks for. It never waits: if the frame isn't ready
//! it repeats the last one and counts a miss.
//!
//! When the path changes (the operator fires, holds, seeks or releases),
//! the session calls [`Preroll::cue`] with the player's new start. Frames
//! already queued for the old path stay usable until the output moves
//! past them, which is what makes a timed start (`Start::at`, a few frames
//! ahead) seamless: the old clip keeps playing from queued frames while the
//! new one is decoded, and the output switches on the start frame.
//! Frames are only decoded so far ahead, so a start further off uses
//! [`Preroll::cue_switch`], which keeps decoding the old path until the
//! start frame. [`Preroll::cue_fresh`] instead drops everything decoded so far: use it
//! when the player isn't on screen (after a stop), so the next start
//! finds its frames at once.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use stv_engine::{
    Frame, FrameDesc, FrameFiller, FramePool, FrameReader, Frames, PathStart, SourceId, Timeline,
};

use crate::{Decoder, MediaError};

/// Opens the decoder for a source. Called on the pre-roll thread.
pub type OpenSource = Box<dyn FnMut(SourceId) -> Result<Box<dyn Decoder>, MediaError> + Send>;

#[derive(Debug, Clone, Copy)]
pub struct PrerollConfig {
    pub desc: FrameDesc,
    /// Frames decoded ahead (the pool holds one more, for the frame on
    /// screen). 2160p BGRA frames are 33 MB each, so this is memory.
    pub depth: usize,
}

/// Counters for diagnostics; all only ever increase.
#[derive(Debug, Default)]
pub struct PrerollStats {
    /// Frames decoded.
    pub decoded: AtomicU64,
    /// Frames the output wanted that weren't ready (it repeated the last).
    pub misses: AtomicU64,
    /// Decode errors (the frame was skipped).
    pub errors: AtomicU64,
    /// Cues received.
    pub cues: AtomicU64,
    /// Frames decoded since the worker took up the latest cue.
    pub since_cue: AtomicU64,
    /// The worker finished its path and waits for a cue.
    idle: std::sync::atomic::AtomicBool,
    /// Frames tagged below this are stale (see [`Preroll::cue_fresh`]).
    min_tag: AtomicU64,
    last_error: Mutex<Option<String>>,
}

impl PrerollStats {
    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().ok().and_then(|e| e.clone())
    }

    fn error(&self, e: impl ToString) {
        self.errors.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut last) = self.last_error.lock() {
            *last = Some(e.to_string());
        }
    }
}

enum Message {
    /// Timeline, start, tag, and how many more frames of the current
    /// path the output shows first.
    Cue(Arc<Timeline>, PathStart, u64, Frames),
    Clear,
    Shutdown,
}

/// Control-side handle. Dropping it stops the thread.
pub struct Preroll {
    tx: Sender<Message>,
    /// Cues sent (the worker counts those it took up in `stats.cues`).
    sent: AtomicU64,
    thread: Option<JoinHandle<()>>,
    stats: Arc<PrerollStats>,
}

impl Preroll {
    /// Starts a pre-roll thread and allocates its frames (on the calling
    /// thread). Returns the control handle and the output-thread reader.
    pub fn spawn(config: PrerollConfig, open: OpenSource) -> (Preroll, PrerollReader) {
        let depth = config.depth.max(1);
        let (filler, reader) = FramePool::create(depth + 1, config.desc);
        let (tx, rx) = mpsc::channel();
        let stats = Arc::new(PrerollStats::default());
        let worker_stats = Arc::clone(&stats);
        let thread = std::thread::Builder::new()
            .name("stv-preroll".into())
            .spawn(move || {
                // Decoders are created and used on this thread only.
                Worker {
                    rx,
                    filler,
                    open,
                    decoders: HashMap::new(),
                    stats: worker_stats,
                }
                .run();
            })
            .ok();
        (
            Preroll {
                tx,
                sent: AtomicU64::new(0),
                thread,
                stats: Arc::clone(&stats),
            },
            PrerollReader {
                frames: reader,
                current: None,
                stats,
            },
        )
    }

    /// Decode along `timeline`'s path from `start` (replacing any earlier
    /// path).
    pub fn cue(&self, timeline: Arc<Timeline>, start: PathStart) {
        let tag = self.stats.min_tag.load(Ordering::Acquire);
        self.sent.fetch_add(1, Ordering::AcqRel);
        let _ = self.tx.send(Message::Cue(timeline, start, tag, 0));
    }

    /// Like [`Preroll::cue`], for a path that starts `frames` output
    /// frames from now: the current path is followed until then. For a
    /// timed start further ahead than the pre-roll's depth.
    pub fn cue_switch(&self, timeline: Arc<Timeline>, start: PathStart, frames: Frames) {
        let tag = self.stats.min_tag.load(Ordering::Acquire);
        self.sent.fetch_add(1, Ordering::AcqRel);
        let _ = self.tx.send(Message::Cue(timeline, start, tag, frames));
    }

    /// Like [`Preroll::cue`], but frames decoded for earlier cues are
    /// dropped instead of shown.
    pub fn cue_fresh(&self, timeline: Arc<Timeline>, start: PathStart) {
        let tag = self.stats.min_tag.fetch_add(1, Ordering::AcqRel) + 1;
        self.sent.fetch_add(1, Ordering::AcqRel);
        let _ = self.tx.send(Message::Cue(timeline, start, tag, 0));
    }

    /// Stop decoding (the player was stopped or unloaded).
    pub fn clear(&self) {
        let _ = self.tx.send(Message::Clear);
    }

    pub fn stats(&self) -> &PrerollStats {
        &self.stats
    }

    /// Waits (up to `timeout`) until `frames` frames of the latest cue are
    /// decoded, or its path ends sooner. For the control side, before a
    /// start, so the first frames are ready. True if they are.
    pub fn wait_ready(&self, frames: u64, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let cues = self.stats.cues.load(Ordering::Acquire);
            if cues >= self.sent.load(Ordering::Acquire)
                && (self.stats.since_cue.load(Ordering::Acquire) >= frames
                    || self.stats.idle.load(Ordering::Acquire))
            {
                return true;
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Drop for Preroll {
    fn drop(&mut self) {
        let _ = self.tx.send(Message::Shutdown);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// How [`PrerollReader::frame`] found the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    /// A newly decoded frame.
    Fresh,
    /// The same frame as last time (a held frame).
    Same,
    /// Not ready: the last frame again (a miss).
    Repeat,
    /// Not ready and nothing to repeat.
    Missing,
}

/// Output-thread end. Real-time safe: never allocates, frees or blocks.
pub struct PrerollReader {
    frames: FrameReader,
    /// The frame on screen, kept so it can be shown again.
    current: Option<Box<Frame>>,
    stats: Arc<PrerollStats>,
}

fn is(frame: &Frame, source: SourceId, source_frame: Frames, min_tag: u64) -> bool {
    frame.tag >= min_tag && frame.source == source && frame.source_frame == source_frame
}

impl PrerollReader {
    /// The frame to show for `source_frame` of `source`, and how it was
    /// found.
    pub fn frame(&mut self, source: SourceId, source_frame: Frames) -> (Option<&Frame>, Lookup) {
        let min_tag = self.drop_stale();
        if self
            .current
            .as_deref()
            .is_some_and(|f| is(f, source, source_frame, min_tag))
        {
            return (self.current.as_deref(), Lookup::Same);
        }
        if let Some(i) = self.frames.find(|f| is(f, source, source_frame, min_tag)) {
            // Frames before it are for frames already passed (or a path
            // that was replaced).
            self.frames.skip(i);
            if let Some(found) = self.frames.pop() {
                if let Some(old) = self.current.replace(found) {
                    self.frames.recycle(old);
                }
                return (self.current.as_deref(), Lookup::Fresh);
            }
        }
        self.stats.misses.fetch_add(1, Ordering::Relaxed);
        // Every frame is queued and none is the one wanted: the queue is
        // stuck on a path the player left. Free it so decoding continues.
        if self.frames.available() > 0 && self.frames.available() + 1 >= self.capacity() {
            self.frames.skip(1);
        }
        match self.current.as_deref() {
            Some(f) => (Some(f), Lookup::Repeat),
            None => (None, Lookup::Missing),
        }
    }

    /// Lets the frame on screen go (the player left the screen), and
    /// frees frames a fresh cue made stale so decoding can go on. Call it
    /// every frame the player isn't on screen.
    pub fn release(&mut self) {
        if let Some(f) = self.current.take() {
            self.frames.recycle(f);
        }
        self.drop_stale();
    }

    /// Frees queued frames from before a fresh cue (they are queued ahead
    /// of the new ones). Returns the oldest tag still wanted.
    fn drop_stale(&mut self) -> u64 {
        let min_tag = self.stats.min_tag.load(Ordering::Acquire);
        while self.frames.peek().is_some_and(|f| f.tag < min_tag) {
            self.frames.skip(1);
        }
        min_tag
    }

    /// Frames decoded and waiting.
    pub fn ready(&self) -> usize {
        self.frames.available()
    }

    /// Whether `source_frame` of `source` is decoded and waiting (or on
    /// screen). Real-time safe.
    pub fn has(&mut self, source: SourceId, source_frame: Frames) -> bool {
        let min_tag = self.drop_stale();
        self.current
            .as_deref()
            .is_some_and(|f| is(f, source, source_frame, min_tag))
            || self
                .frames
                .find(|f| is(f, source, source_frame, min_tag))
                .is_some()
    }

    fn capacity(&self) -> usize {
        // depth + 1 frames in all; one may be on screen.
        self.frames.capacity()
    }

    pub fn stats(&self) -> &PrerollStats {
        &self.stats
    }
}

struct Worker {
    rx: Receiver<Message>,
    filler: FrameFiller,
    open: OpenSource,
    /// Open decoders and the frame each will decode next.
    decoders: HashMap<SourceId, (Box<dyn Decoder>, Frames)>,
    stats: Arc<PrerollStats>,
}

impl Worker {
    fn run(mut self) {
        let mut cue: Option<(Arc<Timeline>, PathStart, u64)> = None;
        loop {
            // Wait for something to do.
            let Some((timeline, start, tag)) = cue.take() else {
                match self.rx.recv() {
                    Ok(Message::Cue(t, s, tag, _)) => {
                        self.took_cue();
                        cue = Some((t, s, tag));
                    }
                    Ok(Message::Clear) => self.stats.idle.store(true, Ordering::Release),
                    Ok(Message::Shutdown) | Err(_) => return,
                }
                continue;
            };
            match self.follow(&timeline, start, tag) {
                Next::Cue(t, s, tag, _) => {
                    self.took_cue();
                    cue = Some((t, s, tag));
                }
                Next::Idle => self.stats.idle.store(true, Ordering::Release),
                Next::Shutdown => return,
            }
        }
    }

    /// Decodes along one path until it ends or a message changes it.
    fn took_cue(&self) {
        self.stats.since_cue.store(0, Ordering::Release);
        self.stats.idle.store(false, Ordering::Release);
        self.stats.cues.fetch_add(1, Ordering::AcqRel);
    }

    fn follow(&mut self, timeline: &Timeline, start: PathStart, tag: u64) -> Next {
        let mut path = timeline.path(start);
        // A cue to switch to once this many more frames are decoded.
        let mut switch: Option<(Frames, Next)> = None;
        loop {
            if let Some(next) = self.check_messages(Duration::ZERO)
                && let Some(next) = self.take_cue(next, &mut switch)
            {
                return next;
            }
            if let Some((0, _)) = switch {
                return switch.map_or(Next::Idle, |(_, next)| next);
            }
            // Wait for a free frame (the output is using them all).
            let Some(mut frame) = self.filler.take() else {
                if let Some(next) = self.check_messages(Duration::from_millis(1))
                    && let Some(next) = self.take_cue(next, &mut switch)
                {
                    return next;
                }
                continue;
            };
            // The next frame of the path that shows something.
            let step = loop {
                match path.next() {
                    Some(step) => {
                        if let Some(source) = step.source {
                            break Some(source);
                        }
                    }
                    None => break None,
                }
            };
            let Some((source, source_frame)) = step else {
                // Path done (stopped or frozen): give the frame back and
                // wait for the next cue.
                self.filler.recycle_unused(frame);
                self.stats.idle.store(true, Ordering::Release);
                if let Some((_, next)) = switch {
                    return next;
                }
                return match self.rx.recv() {
                    Ok(Message::Cue(t, s, tag, keep)) => Next::Cue(t, s, tag, keep),
                    Ok(Message::Clear) => Next::Idle,
                    Ok(Message::Shutdown) | Err(_) => Next::Shutdown,
                };
            };
            match self.decode(source, source_frame, &mut frame) {
                Ok(()) => {
                    frame.source = source;
                    frame.source_frame = source_frame;
                    frame.tag = tag;
                    self.stats.decoded.fetch_add(1, Ordering::Relaxed);
                    self.stats.since_cue.fetch_add(1, Ordering::AcqRel);
                    self.filler.publish(frame);
                }
                Err(e) => {
                    self.stats.error(e);
                    self.filler.recycle_unused(frame);
                }
            }
            if let Some((left, _)) = switch.as_mut() {
                *left = left.saturating_sub(1);
            }
        }
    }

    /// A cue that switches later is kept in `switch`; anything else ends
    /// the current path now.
    fn take_cue(&mut self, next: Next, switch: &mut Option<(Frames, Next)>) -> Option<Next> {
        match next {
            Next::Cue(t, s, tag, keep) if keep > 0 => {
                // The output shows the queued frames first; decode the
                // rest of the old path up to the switch, plus one in case
                // the output moved on meanwhile (extra frames are skipped).
                let more = keep.saturating_sub(self.filler.queued() as Frames) + 1;
                *switch = Some((more, Next::Cue(t, s, tag, 0)));
                None
            }
            other => Some(other),
        }
    }

    fn check_messages(&mut self, wait: Duration) -> Option<Next> {
        let message = if wait.is_zero() {
            self.rx.try_recv().ok()?
        } else {
            match self.rx.recv_timeout(wait) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => return None,
                Err(RecvTimeoutError::Disconnected) => return Some(Next::Shutdown),
            }
        };
        Some(match message {
            Message::Cue(t, s, tag, keep) => Next::Cue(t, s, tag, keep),
            Message::Clear => Next::Idle,
            Message::Shutdown => Next::Shutdown,
        })
    }

    fn decode(
        &mut self,
        source: SourceId,
        source_frame: Frames,
        frame: &mut Frame,
    ) -> Result<(), MediaError> {
        if !self.decoders.contains_key(&source) {
            let decoder = (self.open)(source)?;
            self.decoders.insert(source, (decoder, 0));
        }
        let Some((decoder, next)) = self.decoders.get_mut(&source) else {
            return Err(MediaError::Open("decoder missing".into()));
        };
        if *next != source_frame {
            decoder.seek(source_frame)?;
        }
        let got = decoder.decode(frame);
        // After an error, seek again next time.
        *next = match got {
            Ok(n) => n + 1,
            Err(_) => Frames::MAX,
        };
        match got {
            Ok(n) if n == source_frame => Ok(()),
            Ok(n) => Err(MediaError::Decode(format!(
                "wanted frame {source_frame}, got {n}"
            ))),
            Err(e) => Err(e),
        }
    }
}

enum Next {
    Cue(Arc<Timeline>, PathStart, u64, Frames),
    Idle,
    Shutdown,
}
