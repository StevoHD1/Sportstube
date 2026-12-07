//! Preallocated video frames passed between a filling thread (a decoder)
//! and a reading thread (an output) without allocating.
//!
//! A 2160p BGRA frame is about 33 MB, so frames are allocated once, up
//! front, and then only moved: as `Box<Frame>` through two lock-free
//! queues, one carrying filled frames to the reader and one carrying used
//! frames back. Moving a box never allocates, and because every frame
//! always fits in either queue, the reader never has to free one.

use rtrb::{Consumer, Producer, RingBuffer};

use crate::{Frames, PixelFormat, SourceId};

/// Size and layout of the frames in a pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameDesc {
    pub width: u32,
    pub height: u32,
    pub pixel: PixelFormat,
}

impl FrameDesc {
    pub fn row_bytes(&self) -> usize {
        self.pixel.row_bytes(self.width)
    }

    pub fn bytes(&self) -> usize {
        self.pixel.frame_bytes(self.width, self.height)
    }
}

/// One frame's pixels, plus which source frame they hold.
#[derive(Debug)]
pub struct Frame {
    desc: FrameDesc,
    data: Box<[u8]>,
    pub source: SourceId,
    pub source_frame: Frames,
    /// Set by the filler; e.g. which cue of a pre-roll decoded it.
    pub tag: u64,
}

impl Frame {
    fn new(desc: FrameDesc) -> Self {
        Self {
            desc,
            data: vec![0; desc.bytes()].into_boxed_slice(),
            source: SourceId(0),
            source_frame: 0,
            tag: 0,
        }
    }

    pub fn desc(&self) -> FrameDesc {
        self.desc
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn data_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }

    /// One row of pixels.
    pub fn row(&self, y: u32) -> &[u8] {
        let n = self.desc.row_bytes();
        let start = y as usize * n;
        &self.data[start..start + n]
    }
}

/// Creates frame pools.
pub struct FramePool;

impl FramePool {
    /// Allocates `count` frames (on the calling thread, which should not
    /// be a real-time one) and returns the two ends.
    pub fn create(count: usize, desc: FrameDesc) -> (FrameFiller, FrameReader) {
        let count = count.max(1);
        let (mut free_tx, free_rx) = RingBuffer::new(count);
        let (ready_tx, ready_rx) = RingBuffer::new(count);
        for _ in 0..count {
            // Cannot fail: the queue holds exactly `count`.
            let _ = free_tx.push(Box::new(Frame::new(desc)));
        }
        (
            FrameFiller {
                desc,
                free: free_rx,
                ready: ready_tx,
                spare: Vec::with_capacity(count),
            },
            FrameReader {
                ready: ready_rx,
                free: free_tx,
                count,
            },
        )
    }
}

/// The filling end (a decoder thread).
pub struct FrameFiller {
    desc: FrameDesc,
    free: Consumer<Box<Frame>>,
    ready: Producer<Box<Frame>>,
    /// Frames taken but not published. Boxed, because frames only ever
    /// move between the queues as boxes.
    #[allow(clippy::vec_box)]
    spare: Vec<Box<Frame>>,
}

impl FrameFiller {
    pub fn desc(&self) -> FrameDesc {
        self.desc
    }

    /// A frame to fill, if the reader has given any back.
    pub fn take(&mut self) -> Option<Box<Frame>> {
        self.spare.pop().or_else(|| self.free.pop().ok())
    }

    /// Returns a frame taken with [`FrameFiller::take`] without publishing
    /// it (e.g. decoding failed); the next `take` hands it out again.
    pub fn recycle_unused(&mut self, frame: Box<Frame>) {
        self.spare.push(frame);
    }

    /// Hands a filled frame to the reader.
    pub fn publish(&mut self, frame: Box<Frame>) {
        // Every frame came from this pool, and the pool's frames always fit
        // in each queue, so this cannot fail.
        if let Err(rtrb::PushError::Full(frame)) = self.ready.push(frame) {
            debug_assert!(false, "frame pool queue overflow");
            drop(frame);
        }
    }

    /// Frames filled and not yet taken by the reader.
    pub fn queued(&self) -> usize {
        self.ready.buffer().capacity() - self.ready.slots()
    }
}

/// The reading end (an output thread). Real-time safe.
pub struct FrameReader {
    ready: Consumer<Box<Frame>>,
    free: Producer<Box<Frame>>,
    count: usize,
}

impl FrameReader {
    /// The next filled frame, if any.
    pub fn pop(&mut self) -> Option<Box<Frame>> {
        self.ready.pop().ok()
    }

    /// The next filled frame without taking it.
    pub fn peek(&self) -> Option<&Frame> {
        self.ready.peek().ok().map(|b| &**b)
    }

    /// Gives a frame back to be filled again. Never frees.
    pub fn recycle(&mut self, frame: Box<Frame>) {
        if let Err(rtrb::PushError::Full(frame)) = self.free.push(frame) {
            // Cannot happen (see `FrameFiller::publish`); never free here.
            std::mem::forget(frame);
        }
    }

    /// Frames in the pool.
    pub fn capacity(&self) -> usize {
        self.count
    }

    /// Filled frames waiting.
    pub fn available(&self) -> usize {
        self.ready.slots()
    }

    /// Index of the first waiting frame that `matches`, without taking
    /// any. Real-time safe.
    pub fn find(&mut self, matches: impl Fn(&Frame) -> bool) -> Option<usize> {
        let waiting = self.ready.slots();
        let chunk = self.ready.read_chunk(waiting).ok()?;
        let (a, b) = chunk.as_slices();
        // Dropping the chunk without committing leaves the frames queued.
        a.iter().chain(b).position(|f| matches(f))
    }

    /// Recycles the next `n` waiting frames unused.
    pub fn skip(&mut self, n: usize) {
        for _ in 0..n {
            match self.ready.pop() {
                Ok(f) => self.recycle(f),
                Err(_) => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESC: FrameDesc = FrameDesc {
        width: 64,
        height: 4,
        pixel: PixelFormat::Bgra8,
    };

    #[test]
    fn frames_cycle_between_ends() {
        let (mut fill, mut read) = FramePool::create(3, DESC);
        let mut frames: Vec<_> = std::iter::from_fn(|| fill.take()).collect();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[0].data().len(), 64 * 4 * 4);
        assert!(read.pop().is_none());

        for (i, mut f) in frames.drain(..).enumerate() {
            f.source_frame = i as u64;
            f.data_mut()[0] = i as u8;
            fill.publish(f);
        }
        assert_eq!(fill.queued(), 3);
        assert_eq!(read.available(), 3);
        assert_eq!(read.peek().unwrap().source_frame, 0);
        let f = read.pop().unwrap();
        assert_eq!((f.source_frame, f.data()[0]), (0, 0));
        assert_eq!(f.row(1).len(), 256);
        read.recycle(f);
        assert!(fill.take().is_some());
        assert!(fill.take().is_none());
    }

    #[test]
    fn find_and_skip_leave_the_rest_queued() {
        let (mut fill, mut read) = FramePool::create(4, DESC);
        for i in 0..4 {
            let mut f = fill.take().unwrap();
            f.source_frame = i;
            fill.publish(f);
        }
        assert_eq!(read.find(|f| f.source_frame == 2), Some(2));
        assert_eq!(read.find(|f| f.source_frame == 9), None);
        assert_eq!(read.available(), 4);
        read.skip(2);
        assert_eq!(read.pop().unwrap().source_frame, 2);
        assert!(fill.take().is_some()); // the skipped ones came back
    }
}
