//! Decoding with AVFoundation (macOS). ProRes is decoded by VideoToolbox,
//! on the media engine on Apple silicon chips that have one.
//!
//! Video is read with an `AVAssetReader` over a time range; seeking
//! starts a new reader at the wanted frame. Frames come out directly in
//! the output's pixel format: 8-bit BGRA (keeps ProRes 4444 alpha) or
//! 10-bit 4:2:2 v210. Audio is read as 32-bit float at 48 kHz, every audio
//! track's channels side by side.

use std::ptr::NonNull;

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::AnyObject;
use objc2_av_foundation::{
    AVAssetReader, AVAssetReaderStatus, AVAssetReaderTrackOutput, AVAssetTrack, AVMediaTypeAudio,
    AVMediaTypeVideo, AVURLAsset,
};
use objc2_avf_audio::{
    AVFormatIDKey, AVLinearPCMBitDepthKey, AVLinearPCMIsBigEndianKey, AVLinearPCMIsFloatKey,
    AVLinearPCMIsNonInterleaved, AVNumberOfChannelsKey, AVSampleRateKey,
};
use objc2_core_audio_types::kAudioFormatLinearPCM;
use objc2_core_foundation::{CFNumber, CFString};
use objc2_core_media::{
    CMAudioFormatDescriptionGetStreamBasicDescription, CMFormatDescription, CMSampleBuffer, CMTime,
    CMTimeFlags, CMTimeRange, kCMFormatDescriptionExtension_Depth,
    kCMFormatDescriptionExtension_FieldCount,
};
use objc2_core_video::{
    CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
    CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_32BGRA, kCVPixelFormatType_422YpCbCr10,
};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSURL};
use stv_engine::{AUDIO_SAMPLE_RATE, Frame, FrameRate, Frames, PixelFormat};

use crate::{ClipAudio, Decoder, MediaError, MediaInfo, check_frame, codec_name};

/// A file's asset and video track.
struct Opened {
    asset: Retained<AVURLAsset>,
    video: Retained<AVAssetTrack>,
    audio: Vec<Retained<AVAssetTrack>>,
    info: MediaInfo,
}

fn media_type(t: Option<&'static NSString>) -> Result<&'static NSString, MediaError> {
    t.ok_or_else(|| MediaError::Open("AVFoundation media types unavailable".into()))
}

#[allow(deprecated)] // the synchronous track and property getters
fn open_asset(path: &str) -> Result<Opened, MediaError> {
    if !std::path::Path::new(path).is_file() {
        return Err(MediaError::Open(format!("{path}: no such file")));
    }
    // SAFETY: plain Objective-C calls with valid arguments; the statics
    // are AVFoundation's constant strings.
    unsafe {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
        let videos = asset.tracksWithMediaType(media_type(AVMediaTypeVideo)?);
        let video = videos
            .firstObject()
            .ok_or_else(|| MediaError::Open(format!("{path}: no video track")))?;
        let audio: Vec<_> = asset
            .tracksWithMediaType(media_type(AVMediaTypeAudio)?)
            .iter()
            .collect();

        let size = video.naturalSize();
        let rate = frame_rate(&video)?;
        let range = video.timeRange();
        let frames = time_to_frames(range.duration, rate);
        let descriptions = video.formatDescriptions();
        let desc = first_description(&descriptions);
        let (codec, alpha, interlaced) = match desc {
            Some(d) => {
                let codec = fourcc(d.media_sub_type());
                let depth = number_extension(d, kCMFormatDescriptionExtension_Depth);
                let fields = number_extension(d, kCMFormatDescriptionExtension_FieldCount);
                let alpha = matches!(codec.as_str(), "ap4h" | "ap4x") && depth == Some(32);
                (codec, alpha, fields == Some(2))
            }
            None => ("????".to_string(), false, false),
        };
        let mut channels = 0u32;
        let mut sample_rate = 0u32;
        for track in &audio {
            let descriptions = track.formatDescriptions();
            if let Some(d) = first_description(&descriptions) {
                let asbd = CMAudioFormatDescriptionGetStreamBasicDescription(d);
                if let Some(asbd) = asbd.as_ref() {
                    channels += asbd.mChannelsPerFrame;
                    sample_rate = sample_rate.max(asbd.mSampleRate.round() as u32);
                }
            }
        }
        let info = MediaInfo {
            path: path.to_string(),
            codec_name: codec_name(&codec),
            codec,
            width: size.width.round() as u32,
            height: size.height.round() as u32,
            frame_rate: rate,
            frames,
            interlaced,
            alpha,
            audio_channels: u16::try_from(channels).unwrap_or(u16::MAX),
            audio_sample_rate: sample_rate,
        };
        Ok(Opened {
            asset,
            video,
            audio,
            info,
        })
    }
}

/// The track's exact frame rate, from its minimum frame duration (e.g.
/// 1001/60000 s), falling back to the nominal rate.
#[allow(deprecated)]
fn frame_rate(track: &AVAssetTrack) -> Result<FrameRate, MediaError> {
    // SAFETY: plain property reads.
    let (min, nominal) = unsafe { (track.minFrameDuration(), track.nominalFrameRate()) };
    if min.flags.contains(CMTimeFlags::Valid) && min.value > 0 && min.timescale > 0 {
        let (num, den) = reduce(min.timescale as u64, min.value as u64);
        if let (Ok(num), Ok(den)) = (u32::try_from(num), u32::try_from(den)) {
            return Ok(snap(FrameRate::new(num, den)));
        }
    }
    if nominal > 0.0 {
        return Ok(snap_float(f64::from(nominal)));
    }
    Err(MediaError::Open("unknown frame rate".into()))
}

fn reduce(a: u64, b: u64) -> (u64, u64) {
    fn gcd(a: u64, b: u64) -> u64 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    let g = gcd(a, b).max(1);
    (a / g, b / g)
}

/// Rounds a measured rate to the standard rate it is (files sometimes
/// store 59.94 as 2997/50 or similar).
fn snap(rate: FrameRate) -> FrameRate {
    snap_float(rate.as_f64())
}

fn snap_float(fps: f64) -> FrameRate {
    const STANDARD: [(u32, u32); 10] = [
        (24_000, 1001),
        (24, 1),
        (25, 1),
        (30_000, 1001),
        (30, 1),
        (50, 1),
        (60_000, 1001),
        (60, 1),
        (48, 1),
        (120, 1),
    ];
    for (num, den) in STANDARD {
        let r = FrameRate::new(num, den);
        if (r.as_f64() - fps).abs() < 0.005 {
            return r;
        }
    }
    FrameRate::new((fps * 1000.0).round() as u32, 1000)
}

fn time_to_frames(t: CMTime, rate: FrameRate) -> Frames {
    if !t.flags.contains(CMTimeFlags::Valid) || t.timescale <= 0 || t.value < 0 {
        return 0;
    }
    // frames = value / timescale * num / den, rounded to nearest.
    let n = i128::from(t.value) * i128::from(rate.num);
    let d = i128::from(t.timescale) * i128::from(rate.den);
    u64::try_from((n + d / 2) / d).unwrap_or(0)
}

fn frames_to_time(frames: Frames, rate: FrameRate) -> CMTime {
    CMTime {
        value: i64::try_from(frames.saturating_mul(u64::from(rate.den))).unwrap_or(i64::MAX),
        timescale: i32::try_from(rate.num).unwrap_or(i32::MAX),
        flags: CMTimeFlags::Valid,
        epoch: 0,
    }
}

fn first_description(descriptions: &NSArray) -> Option<&CMFormatDescription> {
    let first = descriptions.iter().next()?;
    let ptr = Retained::as_ptr(&first).cast::<CMFormatDescription>();
    // SAFETY: an AVAssetTrack's formatDescriptions are CMFormatDescriptions
    // (CF objects, toll-free as `id`), kept alive by the array.
    unsafe { ptr.as_ref() }
}

fn number_extension(desc: &CMFormatDescription, key: &CFString) -> Option<i32> {
    // SAFETY: valid description and constant key.
    let value = unsafe { desc.extension(key) }?;
    value.downcast_ref::<CFNumber>()?.as_i32()
}

fn fourcc(code: u32) -> String {
    code.to_be_bytes()
        .iter()
        .map(|&b| if b.is_ascii_graphic() { b as char } else { '?' })
        .collect()
}

/// `CFString` keys are toll-free bridged to `NSString`.
fn cf_key(key: &CFString) -> &NSString {
    // SAFETY: CFString and NSString are toll-free bridged.
    unsafe { &*(key as *const CFString).cast::<NSString>() }
}

fn settings(
    pairs: &[(&NSString, Retained<NSNumber>)],
) -> Retained<NSDictionary<NSString, AnyObject>> {
    let keys: Vec<&NSString> = pairs.iter().map(|(k, _)| *k).collect();
    let values: Vec<&AnyObject> = pairs.iter().map(|(_, v)| -> &AnyObject { v }).collect();
    NSDictionary::from_slices(&keys, &values)
}

fn cv_format(pixel: PixelFormat) -> u32 {
    match pixel {
        PixelFormat::Bgra8 => kCVPixelFormatType_32BGRA,
        PixelFormat::V210 => kCVPixelFormatType_422YpCbCr10,
    }
}

/// Reads a file's properties.
pub(crate) fn probe(path: &str) -> Result<MediaInfo, MediaError> {
    autoreleasepool(|_| open_asset(path).map(|o| o.info))
}

/// A video reader positioned somewhere in the clip.
struct VideoReader {
    reader: Retained<AVAssetReader>,
    output: Retained<AVAssetReaderTrackOutput>,
}

pub(crate) struct AvDecoder {
    opened: Opened,
    pixel: PixelFormat,
    reader: Option<VideoReader>,
    /// The frame the reader returns next.
    next: Frames,
}

impl AvDecoder {
    pub(crate) fn open(path: &str, pixel: PixelFormat) -> Result<Self, MediaError> {
        let opened = autoreleasepool(|_| open_asset(path))?;
        let mut d = Self {
            opened,
            pixel,
            reader: None,
            next: 0,
        };
        d.start_reader(0)?;
        Ok(d)
    }

    fn start_reader(&mut self, from: Frames) -> Result<(), MediaError> {
        let info = &self.opened.info;
        if from >= info.frames {
            return Err(MediaError::EndOfMedia);
        }
        if let Some(old) = self.reader.take() {
            // SAFETY: cancelling a reader we own.
            unsafe { old.reader.cancelReading() };
        }
        let rate = info.frame_rate;
        let reader = autoreleasepool(|_| -> Result<VideoReader, MediaError> {
            // SAFETY: plain Objective-C calls with valid arguments.
            unsafe {
                let reader = AVAssetReader::assetReaderWithAsset_error(&self.opened.asset)
                    .map_err(|e| MediaError::Open(e.localizedDescription().to_string()))?;
                let format = NSNumber::new_u32(cv_format(self.pixel));
                let out_settings = settings(&[(cf_key(kCVPixelBufferPixelFormatTypeKey), format)]);
                let output =
                    AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(
                        &self.opened.video,
                        Some(&out_settings),
                    );
                output.setAlwaysCopiesSampleData(false);
                reader.addOutput(&output);
                let start = self.opened.video.timeRange().start;
                let mut from_time = frames_to_time(from, rate);
                // Track time ranges may not start at 0.
                if start.flags.contains(CMTimeFlags::Valid) && start.value != 0 {
                    from_time = add(start, from_time);
                }
                reader.setTimeRange(CMTimeRange {
                    start: from_time,
                    duration: frames_to_time(info.frames - from, rate),
                });
                if !reader.startReading() {
                    let why = reader
                        .error()
                        .map(|e| e.localizedDescription().to_string())
                        .unwrap_or_else(|| "reader didn't start".into());
                    return Err(MediaError::Decode(why));
                }
                Ok(VideoReader { reader, output })
            }
        })?;
        self.reader = Some(reader);
        self.next = from;
        Ok(())
    }
}

/// The frame number of a sample, from its presentation time and the
/// track's start time.
fn frame_of(sample: &CMSampleBuffer, start: CMTime, rate: FrameRate) -> Frames {
    // SAFETY: valid sample buffer.
    let pts = unsafe { sample.presentation_time_stamp() };
    time_to_frames(pts, rate).saturating_sub(time_to_frames(start, rate))
}

fn add(a: CMTime, b: CMTime) -> CMTime {
    // Both in the same timescale is the common case; otherwise convert b.
    if a.timescale == b.timescale {
        return CMTime {
            value: a.value + b.value,
            ..a
        };
    }
    let b_value = i128::from(b.value) * i128::from(a.timescale) / i128::from(b.timescale.max(1));
    CMTime {
        value: a.value + i64::try_from(b_value).unwrap_or(0),
        ..a
    }
}

impl Decoder for AvDecoder {
    fn info(&self) -> &MediaInfo {
        &self.opened.info
    }

    fn seek(&mut self, frame: Frames) -> Result<(), MediaError> {
        if frame == self.next && self.reader.is_some() {
            return Ok(());
        }
        self.start_reader(frame)
    }

    fn decode(&mut self, out: &mut Frame) -> Result<Frames, MediaError> {
        check_frame(&self.opened.info, self.pixel, out)?;
        let Some(r) = self.reader.as_ref() else {
            return Err(MediaError::EndOfMedia);
        };
        let (reader, output) = (r.reader.clone(), r.output.clone());
        // SAFETY: plain property read.
        let start = unsafe { self.opened.video.timeRange().start };
        let (rate, pixel) = (self.opened.info.frame_rate, self.pixel);
        let n = autoreleasepool(|_| {
            // SAFETY: reading from an output we own.
            let Some(sample) = (unsafe { output.copyNextSampleBuffer() }) else {
                // SAFETY: plain property reads.
                let (status, error) = unsafe { (reader.status(), reader.error()) };
                return Err(match status {
                    AVAssetReaderStatus::Failed => MediaError::Decode(
                        error
                            .map(|e| e.localizedDescription().to_string())
                            .unwrap_or_else(|| "reader failed".into()),
                    ),
                    _ => MediaError::EndOfMedia,
                });
            };
            // SAFETY: valid sample buffer.
            let Some(image) = (unsafe { sample.image_buffer() }) else {
                return Err(MediaError::Decode("sample has no image".into()));
            };
            copy_pixels(&image, pixel, out)?;
            Ok(frame_of(&sample, start, rate))
        })?;
        self.next = n + 1;
        Ok(n)
    }

    fn read_audio(&mut self) -> Result<ClipAudio, MediaError> {
        let mut tracks: Vec<(u16, Vec<f32>)> = Vec::new();
        for track in &self.opened.audio {
            tracks.push(autoreleasepool(|_| {
                read_track_audio(&self.opened.asset, track)
            })?);
        }
        Ok(interleave(tracks))
    }
}

/// Copies a decoded image into a pool frame, row by row (the image's rows
/// may be padded).
fn copy_pixels(
    image: &objc2_core_video::CVPixelBuffer,
    pixel: PixelFormat,
    out: &mut Frame,
) -> Result<(), MediaError> {
    if CVPixelBufferGetPixelFormatType(image) != cv_format(pixel) {
        return Err(MediaError::Decode(
            "decoder returned another pixel format".into(),
        ));
    }
    let desc = out.desc();
    let (w, h) = (CVPixelBufferGetWidth(image), CVPixelBufferGetHeight(image));
    if (w, h) != (desc.width as usize, desc.height as usize) {
        return Err(MediaError::WrongFrame(format!(
            "decoded {w}×{h}, frame is {}×{}",
            desc.width, desc.height
        )));
    }
    // SAFETY: locking a valid pixel buffer for reading.
    if unsafe { CVPixelBufferLockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly) } != 0 {
        return Err(MediaError::Decode("couldn't lock the image".into()));
    }
    let base = CVPixelBufferGetBaseAddress(image).cast::<u8>();
    let stride = CVPixelBufferGetBytesPerRow(image);
    let row_bytes = desc.row_bytes();
    let copy = row_bytes.min(stride);
    let data = out.data_mut();
    if !base.is_null() {
        for y in 0..h {
            // SAFETY: the buffer is locked and holds `h` rows of `stride`
            // bytes; `copy` is at most `stride`.
            let src = unsafe { std::slice::from_raw_parts(base.add(y * stride), copy) };
            data[y * row_bytes..y * row_bytes + copy].copy_from_slice(src);
        }
    }
    // SAFETY: unlocking what was locked above.
    unsafe { CVPixelBufferUnlockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly) };
    if base.is_null() {
        return Err(MediaError::Decode("image has no pixels".into()));
    }
    Ok(())
}

/// One audio track as interleaved 48 kHz float.
#[allow(deprecated)]
fn read_track_audio(
    asset: &AVURLAsset,
    track: &AVAssetTrack,
) -> Result<(u16, Vec<f32>), MediaError> {
    // SAFETY: plain Objective-C calls with valid arguments.
    unsafe {
        let descriptions = track.formatDescriptions();
        let channels = first_description(&descriptions)
            .and_then(|d| CMAudioFormatDescriptionGetStreamBasicDescription(d).as_ref())
            .map_or(2, |a| a.mChannelsPerFrame.max(1));
        let key = |k: Option<&'static NSString>| {
            k.ok_or_else(|| MediaError::Open("AVFoundation audio keys unavailable".into()))
        };
        let out_settings = settings(&[
            (
                key(AVFormatIDKey)?,
                NSNumber::new_u32(kAudioFormatLinearPCM),
            ),
            (
                key(AVSampleRateKey)?,
                NSNumber::new_f64(f64::from(AUDIO_SAMPLE_RATE)),
            ),
            (key(AVNumberOfChannelsKey)?, NSNumber::new_u32(channels)),
            (key(AVLinearPCMBitDepthKey)?, NSNumber::new_u32(32)),
            (key(AVLinearPCMIsFloatKey)?, NSNumber::new_bool(true)),
            (key(AVLinearPCMIsBigEndianKey)?, NSNumber::new_bool(false)),
            (key(AVLinearPCMIsNonInterleaved)?, NSNumber::new_bool(false)),
        ]);
        let reader = AVAssetReader::assetReaderWithAsset_error(asset)
            .map_err(|e| MediaError::Open(e.localizedDescription().to_string()))?;
        let output = AVAssetReaderTrackOutput::assetReaderTrackOutputWithTrack_outputSettings(
            track,
            Some(&out_settings),
        );
        reader.addOutput(&output);
        if !reader.startReading() {
            return Err(MediaError::Decode("audio reader didn't start".into()));
        }
        let mut samples: Vec<f32> = Vec::new();
        while let Some(sample) = autoreleasepool(|_| output.copyNextSampleBuffer()) {
            let Some(block) = sample.data_buffer() else {
                continue;
            };
            let bytes = block.data_length();
            let count = bytes / 4;
            let at = samples.len();
            samples.resize(at + count, 0.0);
            let Some(dest) = NonNull::new(samples[at..].as_mut_ptr().cast()) else {
                continue;
            };
            if block.copy_data_bytes(0, count * 4, dest) != 0 {
                samples.truncate(at);
            }
        }
        if reader.status() == AVAssetReaderStatus::Failed {
            return Err(MediaError::Decode("reading audio failed".into()));
        }
        Ok((u16::try_from(channels).unwrap_or(u16::MAX), samples))
    }
}

/// Puts tracks' channels side by side: two stereo tracks become 4
/// channels. Stops at the shortest track.
fn interleave(tracks: Vec<(u16, Vec<f32>)>) -> ClipAudio {
    match tracks.len() {
        0 => return ClipAudio::default(),
        1 => {
            let (ch, s) = tracks.into_iter().next().unwrap_or_default();
            return ClipAudio::new(ch, s);
        }
        _ => {}
    }
    let channels: usize = tracks.iter().map(|(c, _)| *c as usize).sum();
    let len = tracks
        .iter()
        .map(|(c, s)| s.len() / (*c).max(1) as usize)
        .min()
        .unwrap_or(0);
    let mut out = Vec::with_capacity(len * channels);
    for i in 0..len {
        for (c, s) in &tracks {
            let c = *c as usize;
            out.extend_from_slice(&s[i * c..i * c + c]);
        }
    }
    ClipAudio::new(u16::try_from(channels).unwrap_or(u16::MAX), out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_snap_to_standard() {
        assert_eq!(snap_float(59.94006), FrameRate::new(60_000, 1001));
        assert_eq!(snap_float(25.0), FrameRate::new(25, 1));
        assert_eq!(
            snap(FrameRate::new(2997, 100)),
            FrameRate::new(30_000, 1001)
        );
        assert_eq!(reduce(60_000, 1001), (60_000, 1001));
        assert_eq!(reduce(600, 10), (60, 1));
    }

    #[test]
    fn times_and_frames() {
        let r = FrameRate::new(60_000, 1001);
        let t = frames_to_time(600, r);
        assert_eq!(time_to_frames(t, r), 600);
        assert_eq!(fourcc(0x6170_6368), "apch");
    }

    #[test]
    fn interleaves_tracks() {
        let a = interleave(vec![
            (1, vec![1.0, 2.0, 3.0]),
            (2, vec![10.0, 11.0, 20.0, 21.0]),
        ]);
        assert_eq!(a.channels, 3);
        assert_eq!(a.samples, [1.0, 10.0, 11.0, 2.0, 20.0, 21.0]);
    }
}
