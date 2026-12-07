//! Decode benchmark: how many streams of a clip this machine decodes in
//! real time. Runs `streams` decoders on their own threads at full speed.

use std::time::Instant;

use serde::Serialize;
use stv_engine::{FrameDesc, FramePool, Frames, PixelFormat};

use crate::{Decoder, MediaError, MediaInfo};

#[derive(Debug, Clone, Serialize)]
pub struct BenchResult {
    pub info: MediaInfo,
    pub pixel: String,
    pub streams: u32,
    /// Frames decoded per stream.
    pub frames: Frames,
    pub seconds: f64,
    /// Frames per second, all streams together.
    pub total_fps: f64,
    /// Frames per second each stream managed (the slowest).
    pub slowest_stream_fps: f64,
    /// Every stream kept up with the clip's frame rate.
    pub real_time: bool,
    /// Streams this machine could play at once, from the total rate (an
    /// estimate; run again with that many streams to confirm).
    pub estimated_real_time_streams: f64,
}

/// Decodes `frames` frames (looping the clip if shorter) on each of
/// `streams` threads, each with its own decoder from `open`.
pub fn run<F>(
    open: F,
    pixel: PixelFormat,
    streams: u32,
    frames: Frames,
) -> Result<BenchResult, MediaError>
where
    F: Fn() -> Result<Box<dyn Decoder>, MediaError> + Sync,
{
    let streams = streams.max(1);
    let info = open()?.info().clone();
    let desc = FrameDesc {
        width: info.width,
        height: info.height,
        pixel,
    };
    let started = Instant::now();
    let results: Vec<Result<f64, MediaError>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..streams)
            .map(|_| {
                let open = &open;
                scope.spawn(move || -> Result<f64, MediaError> {
                    let mut decoder = open()?;
                    let (mut fill, _read) = FramePool::create(1, desc);
                    let Some(mut frame) = fill.take() else {
                        return Err(MediaError::Decode("no frame".into()));
                    };
                    let total = decoder.info().frames.max(1);
                    let t = Instant::now();
                    for i in 0..frames {
                        if i > 0 && i % total == 0 {
                            decoder.seek(0)?;
                        }
                        decoder.decode(&mut frame)?;
                    }
                    Ok(t.elapsed().as_secs_f64())
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| {
                h.join()
                    .unwrap_or_else(|_| Err(MediaError::Decode("benchmark thread panicked".into())))
            })
            .collect()
    });
    let seconds = started.elapsed().as_secs_f64();
    let mut slowest: f64 = 0.0;
    for r in results {
        slowest = slowest.max(r?);
    }
    let rate = info.frame_rate.as_f64();
    let slowest_stream_fps = frames as f64 / slowest.max(1e-9);
    let total_fps = (frames * u64::from(streams)) as f64 / seconds.max(1e-9);
    Ok(BenchResult {
        pixel: format!("{pixel:?}"),
        streams,
        frames,
        seconds,
        total_fps,
        slowest_stream_fps,
        real_time: slowest_stream_fps >= rate,
        estimated_real_time_streams: total_fps / rate,
        info,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TestPattern;
    use stv_engine::FrameRate;

    #[test]
    fn runs_on_the_test_pattern() {
        let open = || -> Result<Box<dyn Decoder>, MediaError> {
            Ok(Box::new(TestPattern::new(
                64,
                4,
                FrameRate::new(50, 1),
                10,
                PixelFormat::Bgra8,
                1,
            )))
        };
        let r = run(open, PixelFormat::Bgra8, 2, 25).unwrap();
        assert_eq!(r.streams, 2);
        assert!(r.total_fps > 0.0);
        assert!(r.real_time);
    }
}
