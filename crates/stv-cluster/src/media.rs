//! Where clips come from: files through `stv-media`, or test patterns in
//! tests.

use stv_engine::{PixelFormat, VideoFormat};
use stv_media::{Decoder, MediaError, MediaInfo, TestPattern};

/// Opens and probes media. Shared with pre-roll threads.
pub trait Media: Send + Sync {
    fn probe(&self, path: &str) -> Result<MediaInfo, MediaError>;
    fn open(&self, path: &str, pixel: PixelFormat) -> Result<Box<dyn Decoder>, MediaError>;
    /// Whether `path` is there to open.
    fn exists(&self, path: &str) -> bool {
        std::path::Path::new(path).is_file()
    }
    /// The file's size and modification time, to notice a file replaced
    /// under the same name (test media: none).
    fn stamp(&self, path: &str) -> Option<(u64, std::time::SystemTime)> {
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.len(), meta.modified().ok()?))
    }
}

/// Real files (AVFoundation on macOS).
pub struct FileMedia;

impl Media for FileMedia {
    fn probe(&self, path: &str) -> Result<MediaInfo, MediaError> {
        stv_media::probe(path)
    }

    fn open(&self, path: &str, pixel: PixelFormat) -> Result<Box<dyn Decoder>, MediaError> {
        stv_media::open(path, pixel)
    }
}

/// Test patterns: a path `test:FRAMES:TAG` is a clip of FRAMES frames in
/// `format`, whose pictures carry TAG (see [`TestPattern::read_tag`]).
/// Anything else doesn't exist.
pub struct TestMedia {
    pub format: VideoFormat,
}

impl TestMedia {
    fn parse(path: &str) -> Result<(u64, u32), MediaError> {
        // Relative test paths may have been put in a show's folder.
        let name = path.find("test:").map_or("", |i| &path[i + 5..]);
        let mut parts = name.split(':');
        let frames = parts.next().and_then(|f| f.parse().ok());
        let tag = parts.next().and_then(|t| t.parse().ok()).unwrap_or(0);
        match frames {
            Some(frames) if frames > 0 => Ok((frames, tag)),
            _ => Err(MediaError::Open(format!("{path}: no such file"))),
        }
    }

    fn pattern(&self, path: &str, pixel: PixelFormat) -> Result<TestPattern, MediaError> {
        let (frames, tag) = Self::parse(path)?;
        Ok(TestPattern::new(
            self.format.width(),
            self.format.height(),
            self.format.frame_rate(),
            frames,
            pixel,
            tag,
        ))
    }
}

impl Media for TestMedia {
    fn probe(&self, path: &str) -> Result<MediaInfo, MediaError> {
        let mut info = self.pattern(path, PixelFormat::Bgra8)?.info().clone();
        info.path = path.into();
        info.interlaced = self.format.is_interlaced();
        Ok(info)
    }

    fn open(&self, path: &str, pixel: PixelFormat) -> Result<Box<dyn Decoder>, MediaError> {
        Ok(Box::new(self.pattern(path, pixel)?))
    }

    fn exists(&self, path: &str) -> bool {
        Self::parse(path).is_ok()
    }

    fn stamp(&self, _path: &str) -> Option<(u64, std::time::SystemTime)> {
        None
    }
}
