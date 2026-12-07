//! Video formats: sizes, exact frame rates, scan modes, pixel layouts and
//! the embedded-audio cadence.

use std::fmt;

use crate::Frames;

/// Embedded SDI audio always runs at 48 kHz.
pub const AUDIO_SAMPLE_RATE: u32 = 48_000;

const NANOS_PER_SECOND: u128 = 1_000_000_000;

/// An exact frame rate, `num / den` frames per second (59.94 is
/// 60000/1001). Never a float, so long runs don't drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FrameRate {
    pub num: u32,
    pub den: u32,
}

impl FrameRate {
    pub const fn new(num: u32, den: u32) -> Self {
        Self { num, den }
    }

    /// The whole-number rate timecode counts in (30 for 29.97).
    pub fn nominal(self) -> u32 {
        self.num.div_ceil(self.den)
    }

    /// A 1000/1001 rate (23.98, 29.97, 59.94).
    pub fn is_fractional(self) -> bool {
        self.den == 1001
    }

    pub fn as_f64(self) -> f64 {
        f64::from(self.num) / f64::from(self.den)
    }

    /// Start time of `frame`, in nanoseconds from frame 0: the first whole
    /// nanosecond at or after the frame begins, so
    /// `nanos_to_frame(frame_to_nanos(f)) == f`.
    pub fn frame_to_nanos(self, frame: Frames) -> u128 {
        (u128::from(frame) * u128::from(self.den) * NANOS_PER_SECOND).div_ceil(u128::from(self.num))
    }

    /// The frame showing at `nanos` from frame 0.
    pub fn nanos_to_frame(self, nanos: u128) -> Frames {
        let f = nanos * u128::from(self.num) / (u128::from(self.den) * NANOS_PER_SECOND);
        Frames::try_from(f).unwrap_or(Frames::MAX)
    }

    /// Seconds to whole frames, rounding to nearest (for UI input).
    pub fn seconds_to_frames(self, seconds: f64) -> Frames {
        (seconds.max(0.0) * self.as_f64()).round() as Frames
    }

    pub fn frames_to_seconds(self, frames: Frames) -> f64 {
        frames as f64 / self.as_f64()
    }

    /// Embedded audio samples played before `frame` starts.
    pub fn audio_samples_before(self, frame: Frames) -> u64 {
        let s = u128::from(frame) * u128::from(AUDIO_SAMPLE_RATE) * u128::from(self.den)
            / u128::from(self.num);
        u64::try_from(s).unwrap_or(u64::MAX)
    }

    /// Embedded audio samples that go with `frame`. Constant for whole
    /// rates (800 at 60); a repeating cadence for 1000/1001 rates (at
    /// 59.94: 800, 801, 801, 801, 801, summing to 4004 every 5 frames).
    pub fn audio_samples_in(self, frame: Frames) -> u32 {
        let n = self.audio_samples_before(frame + 1) - self.audio_samples_before(frame);
        u32::try_from(n).unwrap_or(u32::MAX)
    }

    /// The most samples any one frame carries, for sizing buffers.
    pub fn max_audio_samples_per_frame(self) -> u32 {
        (AUDIO_SAMPLE_RATE * self.den).div_ceil(self.num)
    }
}

impl fmt::Display for FrameRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.den == 1 {
            write!(f, "{}", self.num)
        } else {
            // 23.98, 29.97, 59.94: broadcast convention is two decimals,
            // truncated (23.976 is written 23.98 by rounding, so round).
            let hundredths =
                (u64::from(self.num) * 100 + u64::from(self.den) / 2) / u64::from(self.den);
            write!(f, "{}.{:02}", hundredths / 100, hundredths % 100)
        }
    }
}

/// Progressive or interlaced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scan {
    Progressive,
    /// Two fields per frame. HD interlaced is upper (top) field first.
    Interlaced {
        upper_field_first: bool,
    },
}

/// The SDI video formats SportsTube outputs. The engine counts in frames;
/// for interlaced formats one frame is two fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoFormat {
    Hd720p50,
    Hd720p5994,
    Hd720p60,
    Hd1080i50,
    Hd1080i5994,
    Hd1080i60,
    Hd1080p2398,
    Hd1080p24,
    Hd1080p25,
    Hd1080p2997,
    Hd1080p30,
    Hd1080p50,
    Hd1080p5994,
    Hd1080p60,
    Uhd2160p2398,
    Uhd2160p24,
    Uhd2160p25,
    Uhd2160p2997,
    Uhd2160p30,
    Uhd2160p50,
    Uhd2160p5994,
    Uhd2160p60,
}

impl VideoFormat {
    pub const ALL: [VideoFormat; 22] = [
        Self::Hd720p50,
        Self::Hd720p5994,
        Self::Hd720p60,
        Self::Hd1080i50,
        Self::Hd1080i5994,
        Self::Hd1080i60,
        Self::Hd1080p2398,
        Self::Hd1080p24,
        Self::Hd1080p25,
        Self::Hd1080p2997,
        Self::Hd1080p30,
        Self::Hd1080p50,
        Self::Hd1080p5994,
        Self::Hd1080p60,
        Self::Uhd2160p2398,
        Self::Uhd2160p24,
        Self::Uhd2160p25,
        Self::Uhd2160p2997,
        Self::Uhd2160p30,
        Self::Uhd2160p50,
        Self::Uhd2160p5994,
        Self::Uhd2160p60,
    ];

    pub fn width(self) -> u32 {
        match self.height() {
            720 => 1280,
            1080 => 1920,
            _ => 3840,
        }
    }

    pub fn height(self) -> u32 {
        use VideoFormat::*;
        match self {
            Hd720p50 | Hd720p5994 | Hd720p60 => 720,
            Hd1080i50 | Hd1080i5994 | Hd1080i60 | Hd1080p2398 | Hd1080p24 | Hd1080p25
            | Hd1080p2997 | Hd1080p30 | Hd1080p50 | Hd1080p5994 | Hd1080p60 => 1080,
            _ => 2160,
        }
    }

    pub fn scan(self) -> Scan {
        use VideoFormat::*;
        match self {
            Hd1080i50 | Hd1080i5994 | Hd1080i60 => Scan::Interlaced {
                upper_field_first: true,
            },
            _ => Scan::Progressive,
        }
    }

    pub fn is_interlaced(self) -> bool {
        matches!(self.scan(), Scan::Interlaced { .. })
    }

    /// Frames per second (for 1080i, frames, not fields: 1080i59.94 runs
    /// at 29.97 frames per second).
    pub fn frame_rate(self) -> FrameRate {
        use VideoFormat::*;
        match self {
            Hd1080p2398 | Uhd2160p2398 => FrameRate::new(24_000, 1001),
            Hd1080p24 | Uhd2160p24 => FrameRate::new(24, 1),
            Hd1080i50 | Hd1080p25 | Uhd2160p25 => FrameRate::new(25, 1),
            Hd1080i5994 | Hd1080p2997 | Uhd2160p2997 => FrameRate::new(30_000, 1001),
            Hd1080i60 | Hd1080p30 | Uhd2160p30 => FrameRate::new(30, 1),
            Hd720p50 | Hd1080p50 | Uhd2160p50 => FrameRate::new(50, 1),
            Hd720p5994 | Hd1080p5994 | Uhd2160p5994 => FrameRate::new(60_000, 1001),
            Hd720p60 | Hd1080p60 | Uhd2160p60 => FrameRate::new(60, 1),
        }
    }

    /// The rate in the format's name: fields per second for interlaced
    /// (1080i59.94), frames per second otherwise.
    pub fn name_rate(self) -> FrameRate {
        let r = self.frame_rate();
        if self.is_interlaced() {
            FrameRate::new(r.num * 2, r.den)
        } else {
            r
        }
    }

    /// Short name, as in the UI and show files: "1080p59.94", "1080i50".
    pub fn name(self) -> String {
        let scan = if self.is_interlaced() { 'i' } else { 'p' };
        format!("{}{}{}", self.height(), scan, self.name_rate())
    }

    /// Parses [`VideoFormat::name`].
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.name() == name)
    }

    /// Whether this format needs a 12G-SDI link (single-link 2160p50 and
    /// up); otherwise 6G (2160p up to 30) or 3G/1.5G (HD).
    pub fn sdi_link(self) -> SdiLink {
        match self.height() {
            2160 if self.frame_rate().nominal() > 30 => SdiLink::Sdi12G,
            2160 => SdiLink::Sdi6G,
            1080 if !self.is_interlaced() && self.frame_rate().nominal() > 30 => SdiLink::Sdi3G,
            _ => SdiLink::HdSdi,
        }
    }
}

impl fmt::Display for VideoFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name())
    }
}

/// The SDI link speed a format needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SdiLink {
    HdSdi,
    Sdi3G,
    Sdi6G,
    Sdi12G,
}

/// How a frame's pixels are laid out in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    /// 8-bit B, G, R, A. Used for keyed (fill + key) outputs.
    Bgra8,
    /// 10-bit Y'CbCr 4:2:2 packed as v210 (48 pixels in 128 bytes). Used
    /// for fill-only outputs.
    V210,
}

impl PixelFormat {
    /// Bytes per row for a frame `width` pixels wide.
    pub fn row_bytes(self, width: u32) -> usize {
        match self {
            Self::Bgra8 => width as usize * 4,
            Self::V210 => (width as usize).div_ceil(48) * 128,
        }
    }

    pub fn frame_bytes(self, width: u32, height: u32) -> usize {
        self.row_bytes(width) * height as usize
    }

    pub fn has_alpha(self) -> bool {
        matches!(self, Self::Bgra8)
    }
}

/// Bits per second an output at `format` in `pixel` moves over PCIe (video
/// only), for checking a configuration against the Thunderbolt link.
pub fn video_bits_per_second(format: VideoFormat, pixel: PixelFormat) -> f64 {
    let bytes = pixel.frame_bytes(format.width(), format.height()) as f64;
    bytes * 8.0 * format.frame_rate().as_f64()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip_and_are_unique() {
        let mut names: Vec<String> = VideoFormat::ALL.iter().map(|f| f.name()).collect();
        for f in VideoFormat::ALL {
            assert_eq!(VideoFormat::from_name(&f.name()), Some(f));
        }
        names.sort();
        names.dedup();
        assert_eq!(names.len(), VideoFormat::ALL.len());
        assert_eq!(VideoFormat::Hd1080i5994.name(), "1080i59.94");
        assert_eq!(VideoFormat::Hd1080p2398.name(), "1080p23.98");
        assert_eq!(VideoFormat::Uhd2160p50.name(), "2160p50");
        assert_eq!(VideoFormat::Hd720p60.name(), "720p60");
    }

    #[test]
    fn interlaced_runs_at_frame_rate() {
        let f = VideoFormat::Hd1080i5994;
        assert_eq!(f.frame_rate(), FrameRate::new(30_000, 1001));
        assert_eq!(
            f.scan(),
            Scan::Interlaced {
                upper_field_first: true
            }
        );
        assert_eq!(VideoFormat::Hd1080i50.frame_rate().nominal(), 25);
    }

    #[test]
    fn no_drift_over_a_day() {
        // 24 h of 59.94 is exactly 24 * 3600 * 60000 / 1001 frames.
        let r = FrameRate::new(60_000, 1001);
        let day_ns: u128 = 24 * 3600 * NANOS_PER_SECOND;
        let frames = r.nanos_to_frame(day_ns);
        assert_eq!(frames, 24 * 3600 * 60_000 / 1001);
        assert!(r.frame_to_nanos(frames) <= day_ns);
        assert!(r.frame_to_nanos(frames + 1) > day_ns);
        // Round trip at every frame of the first minute and a late hour.
        for frame in (0..3600).chain(5_000_000..5_003_600) {
            assert_eq!(r.nanos_to_frame(r.frame_to_nanos(frame)), frame);
        }
    }

    #[test]
    fn audio_cadence() {
        let r = VideoFormat::Hd1080p5994.frame_rate();
        let five: Vec<u32> = (0..5).map(|f| r.audio_samples_in(f)).collect();
        assert_eq!(five, [800, 801, 801, 801, 801]);
        assert_eq!(r.audio_samples_before(5), 4004);
        assert_eq!(r.max_audio_samples_per_frame(), 801);
        // 29.97: 1601.6 per frame, 8008 every 5 frames.
        let r = FrameRate::new(30_000, 1001);
        assert_eq!(r.audio_samples_before(5), 8008);
        // Whole rates are constant.
        let r = FrameRate::new(50, 1);
        assert!((0..100).all(|f| r.audio_samples_in(f) == 960));
        // No drift over a day at 23.98.
        let r = FrameRate::new(24_000, 1001);
        let frames = r.nanos_to_frame(24 * 3600 * NANOS_PER_SECOND);
        let samples = r.audio_samples_before(frames);
        assert!((samples as i64 - 24 * 3600 * 48_000).abs() < 2002);
    }

    #[test]
    fn row_bytes() {
        assert_eq!(PixelFormat::V210.row_bytes(1920), 5120);
        assert_eq!(PixelFormat::V210.row_bytes(1280), 3456);
        assert_eq!(PixelFormat::V210.row_bytes(3840), 10240);
        assert_eq!(PixelFormat::Bgra8.frame_bytes(3840, 2160), 33_177_600);
    }

    #[test]
    fn bandwidth_matches_brief() {
        let gbps = |f, p| video_bits_per_second(f, p) / 1e9;
        let keyed_uhd = gbps(VideoFormat::Uhd2160p5994, PixelFormat::Bgra8);
        assert!((15.5..16.5).contains(&keyed_uhd), "{keyed_uhd}");
        let fill_uhd = gbps(VideoFormat::Uhd2160p5994, PixelFormat::V210);
        assert!((10.4..10.8).contains(&fill_uhd), "{fill_uhd}");
    }

    #[test]
    fn sdi_links() {
        assert_eq!(VideoFormat::Uhd2160p5994.sdi_link(), SdiLink::Sdi12G);
        assert_eq!(VideoFormat::Uhd2160p25.sdi_link(), SdiLink::Sdi6G);
        assert_eq!(VideoFormat::Hd1080p50.sdi_link(), SdiLink::Sdi3G);
        assert_eq!(VideoFormat::Hd1080i5994.sdi_link(), SdiLink::HdSdi);
    }
}
