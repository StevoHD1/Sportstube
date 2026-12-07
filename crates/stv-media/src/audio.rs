//! A clip's audio, decoded whole at 48 kHz and lined up with its frames.

use stv_engine::{AUDIO_SAMPLE_RATE, FrameRate, Frames};

/// Interleaved 48 kHz audio for one clip. Sample `s` of the audio belongs
/// with the frame showing at `s / 48000` seconds, so frame `f` carries
/// samples `rate.audio_samples_before(f)` to `rate.audio_samples_before(f + 1)`,
/// exactly the cadence the output embeds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClipAudio {
    pub channels: u16,
    /// `channels` samples per sample frame, interleaved.
    pub samples: Vec<f32>,
}

impl ClipAudio {
    pub fn new(channels: u16, samples: Vec<f32>) -> Self {
        Self { channels, samples }
    }

    /// Sample frames (one sample per channel each).
    pub fn len(&self) -> usize {
        if self.channels == 0 {
            0
        } else {
            self.samples.len() / self.channels as usize
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn seconds(&self) -> f64 {
        self.len() as f64 / f64::from(AUDIO_SAMPLE_RATE)
    }

    /// The interleaved samples that go with video frame `frame` of the
    /// clip at `rate`. Shorter (or empty) past the end of the audio.
    pub fn for_frame(&self, frame: Frames, rate: FrameRate) -> &[f32] {
        let ch = self.channels as usize;
        let len = self.len();
        let clamp = |s: u64| (s as usize).min(len) * ch;
        let from = clamp(rate.audio_samples_before(frame));
        let to = clamp(rate.audio_samples_before(frame + 1));
        &self.samples[from..to]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_get_the_cadence() {
        let rate = FrameRate::new(60_000, 1001);
        // 1 second of stereo, sample value = sample index.
        let samples = (0..48_000).flat_map(|i| [i as f32, i as f32]).collect();
        let a = ClipAudio::new(2, samples);
        assert_eq!(a.len(), 48_000);
        assert_eq!(a.for_frame(0, rate).len(), 1600);
        assert_eq!(a.for_frame(1, rate).len(), 1602);
        assert_eq!(a.for_frame(1, rate)[0], 800.0);
        // The last frames run out of audio cleanly.
        assert!(a.for_frame(59, rate).len() < 1602);
        assert!(a.for_frame(1000, rate).is_empty());
    }
}
