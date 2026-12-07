//! SMPTE timecode, including drop-frame for 29.97 and 59.94.

use std::fmt;

use crate::{FrameRate, Frames};

/// A timecode label. Drop-frame timecode skips frame numbers (not frames)
/// at the start of each minute except every tenth, so the label keeps up
/// with the clock at 1000/1001 rates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Timecode {
    pub hours: u32,
    pub minutes: u32,
    pub seconds: u32,
    pub frames: u32,
    pub drop_frame: bool,
}

/// How a frame count is labelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimecodeBase {
    /// Whole frames per second counted (30 for 29.97).
    pub fps: u32,
    pub drop_frame: bool,
}

impl TimecodeBase {
    /// The usual base for a rate: drop-frame for 29.97 and 59.94.
    pub fn for_rate(rate: FrameRate) -> Self {
        let fps = rate.nominal();
        Self {
            fps,
            drop_frame: rate.is_fractional() && fps % 30 == 0,
        }
    }

    /// Frame numbers skipped each minute (2 at 30, 4 at 60).
    fn dropped(self) -> u64 {
        if self.drop_frame {
            u64::from(self.fps / 15)
        } else {
            0
        }
    }

    fn frames_per_minute(self) -> u64 {
        60 * u64::from(self.fps) - self.dropped()
    }

    fn frames_per_ten_minutes(self) -> u64 {
        600 * u64::from(self.fps) - 9 * self.dropped()
    }

    /// Frames in 24 hours, where timecode wraps.
    pub fn frames_per_day(self) -> u64 {
        144 * self.frames_per_ten_minutes()
    }

    /// The label for `frame` (counting from 00:00:00:00, wrapping at 24 h).
    pub fn timecode(self, frame: Frames) -> Timecode {
        let mut frame = frame % self.frames_per_day();
        let drop = self.dropped();
        if drop > 0 {
            let tens = frame / self.frames_per_ten_minutes();
            let rest = frame % self.frames_per_ten_minutes();
            frame += 9 * drop * tens;
            if rest >= drop {
                frame += drop * ((rest - drop) / self.frames_per_minute());
            }
        }
        let fps = u64::from(self.fps);
        let seconds = frame / fps;
        Timecode {
            hours: (seconds / 3600) as u32,
            minutes: (seconds / 60 % 60) as u32,
            seconds: (seconds % 60) as u32,
            frames: (frame % fps) as u32,
            drop_frame: self.drop_frame,
        }
    }

    /// The frame a label stands for, or `None` if it isn't valid in this
    /// base (out of range, or a frame number drop-frame skips).
    pub fn frame(self, tc: Timecode) -> Option<Frames> {
        if tc.hours >= 24 || tc.minutes >= 60 || tc.seconds >= 60 || tc.frames >= self.fps {
            return None;
        }
        let drop = self.dropped();
        if drop > 0 && tc.seconds == 0 && tc.minutes % 10 != 0 && u64::from(tc.frames) < drop {
            return None;
        }
        let total_minutes = u64::from(60 * tc.hours + tc.minutes);
        let nominal =
            (u64::from(tc.hours) * 3600 + u64::from(tc.minutes) * 60 + u64::from(tc.seconds))
                * u64::from(self.fps)
                + u64::from(tc.frames);
        Some(nominal - drop * (total_minutes - total_minutes / 10))
    }
}

impl Timecode {
    /// Parses "HH:MM:SS:FF" or drop-frame "HH:MM:SS;FF" (also "." or ","
    /// before the frames).
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let sep = s.len().checked_sub(3)?;
        let (hms, ff) = s.split_at(sep);
        let mut ff = ff.chars();
        let drop_frame = match ff.next()? {
            ':' => false,
            ';' | '.' | ',' => true,
            _ => return None,
        };
        let frames = ff.as_str().parse().ok()?;
        let mut parts = hms.split(':').map(|p| p.parse::<u32>().ok());
        let (hours, minutes, seconds) = (parts.next()??, parts.next()??, parts.next()??);
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            hours,
            minutes,
            seconds,
            frames,
            drop_frame,
        })
    }
}

impl fmt::Display for Timecode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sep = if self.drop_frame { ';' } else { ':' };
        write!(
            f,
            "{:02}:{:02}:{:02}{sep}{:02}",
            self.hours, self.minutes, self.seconds, self.frames
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DF30: TimecodeBase = TimecodeBase {
        fps: 30,
        drop_frame: true,
    };
    const DF60: TimecodeBase = TimecodeBase {
        fps: 60,
        drop_frame: true,
    };

    fn tc(base: TimecodeBase, frame: Frames) -> String {
        base.timecode(frame).to_string()
    }

    #[test]
    fn bases() {
        assert_eq!(TimecodeBase::for_rate(FrameRate::new(30_000, 1001)), DF30);
        assert_eq!(TimecodeBase::for_rate(FrameRate::new(60_000, 1001)), DF60);
        let b = TimecodeBase::for_rate(FrameRate::new(24_000, 1001));
        assert_eq!((b.fps, b.drop_frame), (24, false));
        let b = TimecodeBase::for_rate(FrameRate::new(50, 1));
        assert_eq!((b.fps, b.drop_frame), (50, false));
    }

    #[test]
    fn drop_frame_29_97_known_values() {
        assert_eq!(tc(DF30, 0), "00:00:00;00");
        assert_eq!(tc(DF30, 1799), "00:00:59;29");
        assert_eq!(tc(DF30, 1800), "00:01:00;02");
        assert_eq!(tc(DF30, 17_981), "00:09:59;29");
        assert_eq!(tc(DF30, 17_982), "00:10:00;00");
        assert_eq!(tc(DF30, 107_892), "01:00:00;00");
        assert_eq!(DF30.frames_per_day(), 2_589_408);
        assert_eq!(tc(DF30, 2_589_408), "00:00:00;00");
    }

    #[test]
    fn drop_frame_59_94_known_values() {
        assert_eq!(tc(DF60, 3599), "00:00:59;59");
        assert_eq!(tc(DF60, 3600), "00:01:00;04");
        assert_eq!(tc(DF60, 35_964), "00:10:00;00");
        assert_eq!(tc(DF60, 215_784), "01:00:00;00");
    }

    #[test]
    fn round_trips_every_frame_of_a_day_sampled() {
        for base in [
            DF30,
            DF60,
            TimecodeBase {
                fps: 25,
                drop_frame: false,
            },
            TimecodeBase {
                fps: 24,
                drop_frame: false,
            },
        ] {
            let day = base.frames_per_day();
            // Every frame of the first 11 minutes, then a stride.
            let first = 0..(11 * 60 * u64::from(base.fps));
            for frame in first.chain((0..day).step_by(997)) {
                let label = base.timecode(frame);
                assert_eq!(base.frame(label), Some(frame), "{label}");
            }
        }
    }

    #[test]
    fn rejects_skipped_labels() {
        let skipped = Timecode::parse("00:01:00;00").unwrap();
        assert_eq!(DF30.frame(skipped), None);
        let kept = Timecode::parse("00:10:00;00").unwrap();
        assert_eq!(DF30.frame(kept), Some(17_982));
        assert_eq!(DF30.frame(Timecode::parse("00:00:00;30").unwrap()), None);
    }

    #[test]
    fn parse_and_display() {
        let t = Timecode::parse("01:02:03:04").unwrap();
        assert_eq!((t.hours, t.minutes, t.seconds, t.frames), (1, 2, 3, 4));
        assert!(!t.drop_frame);
        assert_eq!(t.to_string(), "01:02:03:04");
        assert!(Timecode::parse("01:02:03;04").unwrap().drop_frame);
        assert_eq!(Timecode::parse("1:02:03"), None);
        assert_eq!(Timecode::parse("garbage"), None);
    }
}
