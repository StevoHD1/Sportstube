//! Media probing and decoding for SportsTube. Runs on control and decoder
//! threads, never on an output thread.
//!
//! * [`Decoder`]: reads a clip's video frames (into pool frames, in the
//!   output's pixel format) and its audio (48 kHz).
//! * [`open`]: AVFoundation / VideoToolbox on macOS (hardware ProRes
//!   decoding on Apple silicon); [`TestPattern`] everywhere, for tests.
//! * [`preroll`]: decodes ahead of playback along a player's predicted
//!   path, so the output thread only picks up ready frames.
//! * [`bench`]: how many streams a Mac decodes in real time.

use std::fmt;

use serde::{Deserialize, Serialize};
use stv_engine::{Frame, FrameRate, Frames, PixelFormat, Scan, VideoFormat};

mod audio;
#[cfg(target_os = "macos")]
mod av;
pub mod bench;
pub mod preroll;
mod test_pattern;

pub use audio::ClipAudio;
pub use test_pattern::TestPattern;

/// What a media file holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaInfo {
    pub path: String,
    /// Video codec FourCC, e.g. "apch".
    pub codec: String,
    /// Human-readable codec name, e.g. "ProRes 422 HQ".
    pub codec_name: String,
    pub width: u32,
    pub height: u32,
    #[serde(
        serialize_with = "rate_as_object",
        deserialize_with = "rate_from_object"
    )]
    pub frame_rate: FrameRate,
    /// Video frames in the clip.
    pub frames: Frames,
    pub interlaced: bool,
    /// Carries an alpha channel (ProRes 4444 with alpha).
    pub alpha: bool,
    /// Audio channels across all audio tracks (0 = none).
    pub audio_channels: u16,
    /// The audio's own rate (it is converted to 48 kHz when read).
    pub audio_sample_rate: u32,
}

fn rate_as_object<S: serde::Serializer>(rate: &FrameRate, s: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeStruct;
    let mut st = s.serialize_struct("FrameRate", 3)?;
    st.serialize_field("num", &rate.num)?;
    st.serialize_field("den", &rate.den)?;
    st.serialize_field("name", &rate.to_string())?;
    st.end()
}

fn rate_from_object<'de, D: serde::Deserializer<'de>>(d: D) -> Result<FrameRate, D::Error> {
    #[derive(Deserialize)]
    struct Rate {
        num: u32,
        den: u32,
    }
    let r = Rate::deserialize(d)?;
    if r.num == 0 || r.den == 0 {
        return Err(serde::de::Error::custom("zero frame rate"));
    }
    Ok(FrameRate::new(r.num, r.den))
}

impl MediaInfo {
    pub fn seconds(&self) -> f64 {
        self.frame_rate.frames_to_seconds(self.frames)
    }

    /// Why this clip can't play on an output in `format` as it is (no
    /// scaling or rate conversion yet). Empty if it can.
    pub fn problems_for(&self, format: VideoFormat) -> Vec<String> {
        let mut problems = Vec::new();
        if (self.width, self.height) != (format.width(), format.height()) {
            problems.push(format!(
                "is {}×{}, the output is {}×{}",
                self.width,
                self.height,
                format.width(),
                format.height()
            ));
        }
        if self.frame_rate != format.frame_rate() {
            problems.push(format!(
                "runs at {} fps, the output at {} fps",
                self.frame_rate,
                format.frame_rate()
            ));
        }
        let interlaced = matches!(format.scan(), Scan::Interlaced { .. });
        if self.interlaced != interlaced {
            problems.push(if self.interlaced {
                "is interlaced, the output is progressive".to_string()
            } else {
                "is progressive, the output is interlaced".to_string()
            });
        }
        problems
    }
}

/// A readable name for a video codec FourCC.
pub fn codec_name(fourcc: &str) -> String {
    match fourcc {
        "apco" => "ProRes 422 Proxy",
        "apcs" => "ProRes 422 LT",
        "apcn" => "ProRes 422",
        "apch" => "ProRes 422 HQ",
        "ap4h" => "ProRes 4444",
        "ap4x" => "ProRes 4444 XQ",
        "aprn" => "ProRes RAW",
        "avc1" | "avc3" => "H.264",
        "hvc1" | "hev1" => "HEVC",
        "test" => "Test pattern",
        other => other,
    }
    .to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaError {
    /// The file couldn't be opened or has no video.
    Open(String),
    /// This platform has no decoder for real files.
    Unsupported,
    /// Past the last frame.
    EndOfMedia,
    /// The frame doesn't match what the decoder produces.
    WrongFrame(String),
    Decode(String),
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open(why) => write!(f, "can't open: {why}"),
            Self::Unsupported => write!(f, "decoding files needs macOS"),
            Self::EndOfMedia => write!(f, "past the end of the clip"),
            Self::WrongFrame(why) => write!(f, "frame doesn't fit: {why}"),
            Self::Decode(why) => write!(f, "decoding failed: {why}"),
        }
    }
}

impl std::error::Error for MediaError {}

/// Reads one clip. Created and used on one thread (the AVFoundation one is
/// not `Send`).
pub trait Decoder {
    fn info(&self) -> &MediaInfo;

    /// Makes the next [`Decoder::decode`] return `frame`. Cheap when
    /// `frame` is already next.
    fn seek(&mut self, frame: Frames) -> Result<(), MediaError>;

    /// Decodes the next frame into `out` (whose size and pixel format must
    /// be the clip's size and the decoder's pixel format) and returns its
    /// frame number.
    fn decode(&mut self, out: &mut Frame) -> Result<Frames, MediaError>;

    /// All of the clip's audio, 48 kHz, interleaved.
    fn read_audio(&mut self) -> Result<ClipAudio, MediaError>;
}

/// Reads a file's properties without decoding.
pub fn probe(path: &str) -> Result<MediaInfo, MediaError> {
    #[cfg(target_os = "macos")]
    {
        av::probe(path)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        Err(MediaError::Unsupported)
    }
}

/// Opens a file for decoding into frames of `pixel` format.
pub fn open(path: &str, pixel: PixelFormat) -> Result<Box<dyn Decoder>, MediaError> {
    #[cfg(target_os = "macos")]
    {
        Ok(Box::new(av::AvDecoder::open(path, pixel)?))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (path, pixel);
        Err(MediaError::Unsupported)
    }
}

/// Checks a pool frame against what a decoder produces.
pub(crate) fn check_frame(
    info: &MediaInfo,
    pixel: PixelFormat,
    out: &Frame,
) -> Result<(), MediaError> {
    let d = out.desc();
    if (d.width, d.height) != (info.width, info.height) {
        return Err(MediaError::WrongFrame(format!(
            "frame is {}×{}, clip is {}×{}",
            d.width, d.height, info.width, info.height
        )));
    }
    if d.pixel != pixel {
        return Err(MediaError::WrongFrame(format!(
            "frame is {:?}, decoder makes {pixel:?}",
            d.pixel
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> MediaInfo {
        MediaInfo {
            path: "a.mov".into(),
            codec: "apch".into(),
            codec_name: codec_name("apch"),
            width: 1920,
            height: 1080,
            frame_rate: FrameRate::new(60_000, 1001),
            frames: 600,
            interlaced: false,
            alpha: false,
            audio_channels: 2,
            audio_sample_rate: 48_000,
        }
    }

    #[test]
    fn problems() {
        let i = info();
        assert!(i.problems_for(VideoFormat::Hd1080p5994).is_empty());
        assert_eq!(i.problems_for(VideoFormat::Hd1080p50).len(), 1);
        assert_eq!(i.problems_for(VideoFormat::Uhd2160p5994).len(), 1);
        // 1080i59.94 runs at 29.97 frames: rate and scan both differ.
        assert_eq!(i.problems_for(VideoFormat::Hd1080i5994).len(), 2);
        assert!((i.seconds() - 10.01).abs() < 1e-9);
    }

    #[test]
    fn serializes_rate_readably() {
        let json = serde_json::to_value(info()).unwrap();
        assert_eq!(json["frame_rate"]["name"], "59.94");
        assert_eq!(json["frame_rate"]["den"], 1001);
        assert_eq!(json["codec_name"], "ProRes 422 HQ");
    }
}
