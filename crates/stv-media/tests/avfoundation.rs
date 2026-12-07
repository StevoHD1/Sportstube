//! Decoding real ProRes files with AVFoundation (macOS only).
//!
//! Needs test clips: set STV_TEST_MEDIA to a folder made by
//! `scripts/make-test-media.sh` (CI does). Skipped otherwise.
#![cfg(target_os = "macos")]

use std::path::PathBuf;

use stv_engine::{FrameDesc, FramePool, FrameRate, PixelFormat};
use stv_media::{Decoder, MediaError, open, probe};

fn media(name: &str) -> Option<String> {
    let dir = std::env::var_os("STV_TEST_MEDIA")?;
    let path = PathBuf::from(dir).join(name);
    assert!(path.is_file(), "missing test clip {}", path.display());
    Some(path.to_string_lossy().into_owned())
}

fn one_frame(d: &dyn Decoder, pixel: PixelFormat) -> Box<stv_engine::Frame> {
    let info = d.info();
    let desc = FrameDesc {
        width: info.width,
        height: info.height,
        pixel,
    };
    FramePool::create(1, desc).0.take().unwrap()
}

#[test]
fn probes_prores_422_hq() {
    let Some(path) = media("hq-1080p5994.mov") else {
        return;
    };
    let info = probe(&path).unwrap();
    println!("{info:#?}");
    assert_eq!(info.codec, "apch");
    assert_eq!((info.width, info.height), (1920, 1080));
    assert_eq!(info.frame_rate, FrameRate::new(60_000, 1001));
    assert_eq!(info.frames, 120);
    assert!(!info.alpha);
    assert!(!info.interlaced);
    assert_eq!(info.audio_channels, 2);
    assert_eq!(info.audio_sample_rate, 48_000);
}

#[test]
fn decodes_frames_in_order_and_seeks() {
    let Some(path) = media("hq-1080p5994.mov") else {
        return;
    };
    for pixel in [PixelFormat::V210, PixelFormat::Bgra8] {
        let mut d = open(&path, pixel).unwrap();
        let mut f = one_frame(d.as_ref(), pixel);
        for expected in 0..5 {
            assert_eq!(d.decode(&mut f).unwrap(), expected, "{pixel:?}");
        }
        assert!(f.data().iter().any(|&b| b != 0), "picture is empty");
        d.seek(100).unwrap();
        assert_eq!(d.decode(&mut f).unwrap(), 100);
        assert_eq!(d.decode(&mut f).unwrap(), 101);
        d.seek(3).unwrap();
        assert_eq!(d.decode(&mut f).unwrap(), 3);
        d.seek(119).unwrap();
        assert_eq!(d.decode(&mut f).unwrap(), 119);
        assert_eq!(d.decode(&mut f), Err(MediaError::EndOfMedia));
    }
}

#[test]
fn reads_audio_at_48k() {
    let Some(path) = media("hq-1080p5994.mov") else {
        return;
    };
    let mut d = open(&path, PixelFormat::V210).unwrap();
    let audio = d.read_audio().unwrap();
    assert_eq!(audio.channels, 2);
    // 2 seconds of audio.
    assert!(
        (audio.seconds() - 2.0).abs() < 0.05,
        "{} s",
        audio.seconds()
    );
    let peak = audio.samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(peak > 0.01, "audio is silent");
}

#[test]
fn prores_4444_keeps_alpha() {
    let Some(path) = media("4444-alpha-1080p5994.mov") else {
        return;
    };
    let info = probe(&path).unwrap();
    println!("{info:#?}");
    assert_eq!(info.codec, "ap4h");
    assert!(info.alpha);
    let mut d = open(&path, PixelFormat::Bgra8).unwrap();
    let mut f = one_frame(d.as_ref(), PixelFormat::Bgra8);
    d.decode(&mut f).unwrap();
    // The clip is half transparent: alpha ≈ 128 everywhere.
    let alpha: Vec<u8> = f.data().chunks(4).take(1000).map(|p| p[3]).collect();
    assert!(
        alpha.iter().all(|&a| (110..=145).contains(&a)),
        "alpha {:?}",
        &alpha[..8]
    );
}

#[test]
fn wrong_size_frames_are_refused() {
    let Some(path) = media("hq-1080p5994.mov") else {
        return;
    };
    let mut d = open(&path, PixelFormat::V210).unwrap();
    let desc = FrameDesc {
        width: 1280,
        height: 720,
        pixel: PixelFormat::V210,
    };
    let mut f = FramePool::create(1, desc).0.take().unwrap();
    assert!(matches!(d.decode(&mut f), Err(MediaError::WrongFrame(_))));
}
