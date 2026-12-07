//! Drawing into an output frame: the idle picture, and a decoded frame at
//! an opacity. Real-time safe (no allocation); runs on the output thread.

use stv_engine::{Frame, PixelFormat};

/// Where a frame is drawn: an output's buffer.
pub struct Target<'a> {
    pub data: &'a mut [u8],
    pub row_bytes: usize,
    pub width: u32,
    pub height: u32,
    pub pixel: PixelFormat,
}

/// v210 black (Y 64, Cb/Cr 512). Four little-endian words hold six pixels
/// as Cb0 Y0 Cr0 | Y1 Cb1 Y2 | Cr1 Y3 Cb2 | Y4 Cr2 Y5, ten bits each.
const Y_BLACK: u32 = 64;
const C_BLACK: u32 = 512;
const V210_BLACK: [u32; 4] = [
    C_BLACK | (Y_BLACK << 10) | (C_BLACK << 20),
    Y_BLACK | (C_BLACK << 10) | (Y_BLACK << 20),
    C_BLACK | (Y_BLACK << 10) | (C_BLACK << 20),
    Y_BLACK | (C_BLACK << 10) | (Y_BLACK << 20),
];
/// Whether each ten-bit slot of the four words is chroma.
const V210_CHROMA: [[bool; 3]; 4] = [
    [true, false, true],
    [false, true, false],
    [true, false, true],
    [false, true, false],
];

impl Target<'_> {
    fn rows(&mut self) -> impl Iterator<Item = &mut [u8]> {
        let n = self.row_bytes;
        let h = self.height as usize;
        self.data.chunks_exact_mut(n).take(h)
    }

    /// The idle picture: black (and, for BGRA, a clear key).
    pub fn fill_idle(&mut self) {
        match self.pixel {
            PixelFormat::Bgra8 => {
                for row in self.rows() {
                    row.fill(0);
                }
            }
            PixelFormat::V210 => {
                for row in self.rows() {
                    for block in row.chunks_exact_mut(16) {
                        for (word, value) in block.chunks_exact_mut(4).zip(V210_BLACK) {
                            word.copy_from_slice(&value.to_le_bytes());
                        }
                    }
                }
            }
        }
    }

    /// Draws `frame` at `opacity` (1.0 = as it is). A BGRA frame's key is
    /// faded; a v210 frame fades to black. Returns false (and draws the
    /// idle picture) if the frame's size or pixel format doesn't match.
    pub fn draw(&mut self, frame: &Frame, opacity: f32) -> bool {
        let d = frame.desc();
        if (d.width, d.height, d.pixel) != (self.width, self.height, self.pixel) {
            self.fill_idle();
            return false;
        }
        let src_row = d.row_bytes();
        let len = src_row.min(self.row_bytes);
        let level = (opacity.clamp(0.0, 1.0) * 1024.0) as u32;
        let pixel = self.pixel;
        for (y, row) in self.rows().enumerate() {
            let src = &frame.data()[y * src_row..y * src_row + len];
            row[..len].copy_from_slice(src);
            if level < 1024 {
                fade_row(pixel, &mut row[..len], level);
            }
        }
        true
    }
}

/// Scales a row towards black / transparent; `level` is 0..1024.
fn fade_row(pixel: PixelFormat, row: &mut [u8], level: u32) {
    match pixel {
        PixelFormat::Bgra8 => {
            for px in row.chunks_exact_mut(4) {
                px[3] = ((u32::from(px[3]) * level + 512) >> 10) as u8;
            }
        }
        PixelFormat::V210 => {
            let level = level as i32;
            for block in row.chunks_exact_mut(16) {
                for (word, chroma) in block.chunks_exact_mut(4).zip(V210_CHROMA) {
                    let mut w = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
                    for (slot, is_chroma) in chroma.iter().enumerate() {
                        let shift = slot * 10;
                        let value = ((w >> shift) & 0x3ff) as i32;
                        let base = if *is_chroma { C_BLACK } else { Y_BLACK } as i32;
                        let faded = (base + (((value - base) * level) >> 10)).clamp(0, 1023);
                        w = (w & !(0x3ff << shift)) | ((faded as u32) << shift);
                    }
                    word.copy_from_slice(&w.to_le_bytes());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stv_engine::{FrameDesc, FramePool};

    fn words(data: &[u8]) -> Vec<u32> {
        data.chunks_exact(4)
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
            .collect()
    }

    fn target(data: &mut [u8], pixel: PixelFormat, width: u32, height: u32) -> Target<'_> {
        Target {
            row_bytes: pixel.row_bytes(width),
            data,
            width,
            height,
            pixel,
        }
    }

    #[test]
    fn v210_idle_is_black() {
        let mut buf = vec![0u8; PixelFormat::V210.frame_bytes(48, 2)];
        target(&mut buf, PixelFormat::V210, 48, 2).fill_idle();
        let w = words(&buf);
        assert_eq!(w[0] & 0x3ff, 512);
        assert_eq!((w[0] >> 10) & 0x3ff, 64);
        assert_eq!(w[1] & 0x3ff, 64);
        assert!(w.chunks(4).all(|c| c == V210_BLACK));
    }

    fn pool_frame(desc: FrameDesc, fill: impl Fn(&mut [u8])) -> Box<stv_engine::Frame> {
        let (mut filler, _reader) = FramePool::create(1, desc);
        let mut f = filler.take().unwrap();
        fill(f.data_mut());
        f
    }

    #[test]
    fn bgra_fade_scales_the_key_only() {
        let desc = FrameDesc {
            width: 4,
            height: 1,
            pixel: PixelFormat::Bgra8,
        };
        let f = pool_frame(desc, |d| d.fill(200));
        let mut buf = vec![0u8; 16];
        let mut t = target(&mut buf, PixelFormat::Bgra8, 4, 1);
        assert!(t.draw(&f, 1.0));
        assert!(buf.iter().all(|&b| b == 200));
        let mut t = target(&mut buf, PixelFormat::Bgra8, 4, 1);
        t.draw(&f, 0.5);
        assert_eq!(&buf[..4], [200, 200, 200, 100]);
    }

    #[test]
    fn v210_fade_goes_to_black() {
        let desc = FrameDesc {
            width: 48,
            height: 1,
            pixel: PixelFormat::V210,
        };
        // Every component 1000.
        let full = 1000 | (1000 << 10) | (1000 << 20);
        let f = pool_frame(desc, |d| {
            for w in d.chunks_exact_mut(4) {
                w.copy_from_slice(&(full as u32).to_le_bytes());
            }
        });
        let mut buf = vec![0u8; PixelFormat::V210.frame_bytes(48, 1)];
        target(&mut buf, PixelFormat::V210, 48, 1).draw(&f, 0.0);
        assert!(words(&buf).chunks(4).all(|c| c == V210_BLACK));
        target(&mut buf, PixelFormat::V210, 48, 1).draw(&f, 0.5);
        let w = words(&buf)[0];
        // Chroma halfway from 512 to 1000, luma halfway from 64.
        assert_eq!(w & 0x3ff, 756);
        assert_eq!((w >> 10) & 0x3ff, 532);
    }

    #[test]
    fn wrong_size_draws_idle() {
        let desc = FrameDesc {
            width: 2,
            height: 1,
            pixel: PixelFormat::Bgra8,
        };
        let f = pool_frame(desc, |d| d.fill(9));
        let mut buf = vec![7u8; 16];
        assert!(!target(&mut buf, PixelFormat::Bgra8, 4, 1).draw(&f, 1.0));
        assert!(buf.iter().all(|&b| b == 0));
    }
}
