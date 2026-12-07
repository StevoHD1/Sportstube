//! A synthetic clip for tests and demos: every frame says which frame it
//! is, and the audio is a 1 kHz tone at -20 dBFS.

use stv_engine::{AUDIO_SAMPLE_RATE, Frame, FrameRate, Frames, PixelFormat};

use crate::{ClipAudio, Decoder, MediaError, MediaInfo, check_frame, codec_name};

/// A test-pattern "file". Frame `n` starts with `n` (u64, little endian)
/// followed by `source_tag` (u32), so tests can check that the right frame
/// arrived. With `fill`, every byte is written, to cost about what copying
/// a decoded frame costs.
pub struct TestPattern {
    info: MediaInfo,
    pixel: PixelFormat,
    next: Frames,
    source_tag: u32,
    fill: bool,
}

impl TestPattern {
    pub fn new(
        width: u32,
        height: u32,
        rate: FrameRate,
        frames: Frames,
        pixel: PixelFormat,
        source_tag: u32,
    ) -> Self {
        Self {
            info: MediaInfo {
                path: format!("test-pattern-{source_tag}"),
                codec: "test".into(),
                codec_name: codec_name("test"),
                width,
                height,
                frame_rate: rate,
                frames,
                interlaced: false,
                alpha: pixel.has_alpha(),
                audio_channels: 2,
                audio_sample_rate: AUDIO_SAMPLE_RATE,
            },
            pixel,
            next: 0,
            source_tag,
            fill: false,
        }
    }

    /// Writes every byte of each frame.
    pub fn filling(mut self) -> Self {
        self.fill = true;
        self
    }

    /// Reads back what [`TestPattern`] wrote: (frame, source tag).
    pub fn read_tag(frame: &Frame) -> (Frames, u32) {
        let d = frame.data();
        let n = u64::from_le_bytes(d[0..8].try_into().unwrap_or_default());
        let tag = u32::from_le_bytes(d[8..12].try_into().unwrap_or_default());
        (n, tag)
    }
}

impl Decoder for TestPattern {
    fn info(&self) -> &MediaInfo {
        &self.info
    }

    fn seek(&mut self, frame: Frames) -> Result<(), MediaError> {
        if frame >= self.info.frames {
            return Err(MediaError::EndOfMedia);
        }
        self.next = frame;
        Ok(())
    }

    fn decode(&mut self, out: &mut Frame) -> Result<Frames, MediaError> {
        check_frame(&self.info, self.pixel, out)?;
        if self.next >= self.info.frames {
            return Err(MediaError::EndOfMedia);
        }
        let n = self.next;
        let data = out.data_mut();
        if self.fill {
            data.fill((n % 251) as u8);
        }
        data[0..8].copy_from_slice(&n.to_le_bytes());
        data[8..12].copy_from_slice(&self.source_tag.to_le_bytes());
        self.next += 1;
        Ok(n)
    }

    fn read_audio(&mut self) -> Result<ClipAudio, MediaError> {
        let len = self.info.frame_rate.audio_samples_before(self.info.frames) as usize;
        let amp = 0.1_f32; // -20 dBFS
        let step = 2.0 * std::f32::consts::PI * 1000.0 / AUDIO_SAMPLE_RATE as f32;
        let samples = (0..len)
            .flat_map(|i| {
                let s = amp * ((i % 48) as f32 * step).sin();
                [s, s]
            })
            .collect();
        Ok(ClipAudio::new(2, samples))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stv_engine::{FrameDesc, FramePool};

    #[test]
    fn frames_carry_their_number() {
        let rate = FrameRate::new(50, 1);
        let mut d = TestPattern::new(64, 2, rate, 10, PixelFormat::Bgra8, 7);
        let desc = FrameDesc {
            width: 64,
            height: 2,
            pixel: PixelFormat::Bgra8,
        };
        let (mut fill, _read) = FramePool::create(1, desc);
        let mut f = fill.take().unwrap();
        assert_eq!(d.decode(&mut f).unwrap(), 0);
        d.seek(8).unwrap();
        assert_eq!(d.decode(&mut f).unwrap(), 8);
        assert_eq!(TestPattern::read_tag(&f), (8, 7));
        assert_eq!(d.decode(&mut f).unwrap(), 9);
        assert_eq!(d.decode(&mut f), Err(MediaError::EndOfMedia));
        let audio = d.read_audio().unwrap();
        assert_eq!(audio.len(), 9600); // 10 frames at 50 fps
        assert_eq!(audio.for_frame(0, rate).len(), 960 * 2);
    }

    #[test]
    fn wrong_frame_size_is_an_error() {
        let rate = FrameRate::new(50, 1);
        let mut d = TestPattern::new(64, 2, rate, 10, PixelFormat::Bgra8, 7);
        let desc = FrameDesc {
            width: 32,
            height: 2,
            pixel: PixelFormat::Bgra8,
        };
        let (mut fill, _read) = FramePool::create(1, desc);
        let mut f = fill.take().unwrap();
        assert!(matches!(d.decode(&mut f), Err(MediaError::WrongFrame(_))));
    }
}
