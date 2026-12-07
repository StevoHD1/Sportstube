//! The program an output plays: one engine, each player's pre-roll and
//! audio, turned into a picture and embedded audio once per frame.
//!
//! [`Program::render`] runs on the output thread and is real-time safe:
//! new media for a player arrives through a queue and the media it
//! replaces goes back through another, to be freed on the control side.
//!
//! Picture: the top layer is drawn at its opacity (milestone 1.3; layers
//! are composited on the GPU in phase 3). Lower layers still take their
//! frames from their pre-rolls, so they stay in step. Audio: every layer's
//! clip audio is mixed at its opacity, so audio fades with the picture.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use rtrb::{Consumer, Producer, RingBuffer};
use stv_engine::{Composition, FrameRate, Frames, PlayerId, Renderer, SourceId};
use stv_media::ClipAudio;
use stv_media::preroll::{Lookup, PrerollReader};

use crate::video::Target;

/// A player's media on the output thread.
pub struct PlayerMedia {
    pub reader: PrerollReader,
    /// Audio for each source the player's timeline uses.
    pub audio: Vec<(SourceId, Arc<ClipAudio>)>,
}

/// Output counters; all only ever increase, except the peaks.
#[derive(Debug, Default)]
pub struct OutputStats {
    /// Frames rendered.
    pub rendered: AtomicU64,
    /// Frames the output's clock skipped because rendering fell behind.
    pub skipped: AtomicU64,
    /// Frames where a layer had no picture at all (shown as idle).
    pub empty: AtomicU64,
    /// Frames where the top layer repeated its last picture (a pre-roll miss).
    pub repeated: AtomicU64,
    /// Media that couldn't be handed back to be freed (leaked instead).
    pub leaked: AtomicU64,
    /// Peak level of channels 1 and 2 since last read, as `f32` bits.
    peaks: [AtomicU32; 2],
}

impl OutputStats {
    /// Peak levels (0.0 to 1.0) of channels 1 and 2 since the last call.
    pub fn take_peaks(&self) -> [f32; 2] {
        [0, 1].map(|i| f32::from_bits(self.peaks[i].swap(0, Ordering::Relaxed)))
    }
}

type Install = (PlayerId, Option<Box<PlayerMedia>>);

/// Where the last frame's audio left off, so the next frame continues
/// without a gap or overlap.
#[derive(Debug, Clone, Copy)]
struct AudioCursor {
    source: SourceId,
    source_frame: Frames,
    next_sample: u64,
    valid: bool,
}

const NO_CURSOR: AudioCursor = AudioCursor {
    source: SourceId(0),
    source_frame: 0,
    next_sample: 0,
    valid: false,
};

/// Output-thread end.
pub struct Program {
    renderer: Renderer,
    comp: Composition,
    rate: FrameRate,
    channels: usize,
    media: Vec<Option<Box<PlayerMedia>>>,
    on_screen: Vec<bool>,
    cursors: Vec<AudioCursor>,
    mix: Vec<f32>,
    installs: Consumer<Install>,
    garbage: Producer<Box<PlayerMedia>>,
    stats: Arc<OutputStats>,
}

/// Control-side end: installs media for players, frees what comes back.
pub struct ProgramControl {
    installs: Producer<Install>,
    garbage: Consumer<Box<PlayerMedia>>,
    stats: Arc<OutputStats>,
}

impl ProgramControl {
    /// Gives `player` new media (or none). The output picks it up before
    /// its next frame. Fails only if many installs are already waiting.
    pub fn install(&mut self, player: PlayerId, media: Option<PlayerMedia>) -> bool {
        self.collect_garbage();
        self.installs.push((player, media.map(Box::new))).is_ok()
    }

    /// Frees media the output has replaced.
    pub fn collect_garbage(&mut self) {
        while let Ok(old) = self.garbage.pop() {
            drop(old);
        }
    }

    pub fn stats(&self) -> &Arc<OutputStats> {
        &self.stats
    }
}

impl Program {
    /// Wraps an engine's renderer for an output with `channels` embedded
    /// audio channels.
    pub fn new(renderer: Renderer, channels: u16) -> (Program, ProgramControl) {
        let config = renderer.config();
        let players = config.players as usize;
        let channels = usize::from(channels.max(1));
        let rate = config.format.frame_rate();
        // Every player's media can be replaced once while the rest wait.
        let (installs_tx, installs_rx) = RingBuffer::new(players * 2);
        let (garbage_tx, garbage_rx) = RingBuffer::new(players * 4);
        let stats = Arc::new(OutputStats::default());
        let program = Program {
            comp: Composition::new(&config),
            renderer,
            rate,
            channels,
            media: (0..players).map(|_| None).collect(),
            on_screen: vec![false; players],
            cursors: vec![NO_CURSOR; players],
            mix: vec![0.0; rate.max_audio_samples_per_frame() as usize * channels],
            installs: installs_rx,
            garbage: garbage_tx,
            stats: Arc::clone(&stats),
        };
        let control = ProgramControl {
            installs: installs_tx,
            garbage: garbage_rx,
            stats,
        };
        (program, control)
    }

    /// Embedded audio channels.
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// The most audio samples (per channel) one frame can carry.
    pub fn max_audio_samples(&self) -> usize {
        self.mix.len() / self.channels
    }

    /// Renders output frame `frame`: the picture into `video`, the audio
    /// (interleaved, `channels()` per sample) into the start of `audio`.
    /// Returns the number of audio samples per channel.
    pub fn render(&mut self, frame: Frames, video: &mut Target, audio: &mut [i32]) -> u32 {
        self.apply_installs();
        self.renderer.tick(frame, &mut self.comp);
        self.stats.rendered.fetch_add(1, Ordering::Relaxed);

        // Players that left the screen let their last frame go.
        self.on_screen.fill(false);
        for layer in self.comp.layers() {
            if let Some(seen) = self.on_screen.get_mut(layer.player.0 as usize) {
                *seen = true;
            }
        }
        for ((media, seen), cursor) in self
            .media
            .iter_mut()
            .zip(&self.on_screen)
            .zip(self.cursors.iter_mut())
        {
            if !seen {
                cursor.valid = false;
                if let Some(m) = media {
                    m.reader.release();
                }
            }
        }

        let samples = self.comp.audio_samples as usize;
        let ch = self.channels;
        let mix_len = (samples * ch).min(self.mix.len());
        self.mix[..mix_len].fill(0.0);

        let top = self.comp.layers().len().checked_sub(1);
        let mut drawn = false;
        for (i, layer) in self.comp.layers().iter().enumerate() {
            let p = layer.player.0 as usize;
            let Some(media) = self.media.get_mut(p).and_then(|m| m.as_deref_mut()) else {
                self.stats.empty.fetch_add(1, Ordering::Relaxed);
                continue;
            };
            let (picture, lookup) = media.reader.frame(layer.source, layer.source_frame);
            if Some(i) == top {
                match picture {
                    Some(f) => drawn = video.draw(f, layer.opacity),
                    None => {
                        self.stats.empty.fetch_add(1, Ordering::Relaxed);
                    }
                }
                if lookup == Lookup::Repeat {
                    self.stats.repeated.fetch_add(1, Ordering::Relaxed);
                }
            }
            // Audio.
            let cursor = &mut self.cursors[p];
            let held = cursor.valid
                && cursor.source == layer.source
                && cursor.source_frame == layer.source_frame;
            if held {
                continue;
            }
            let start = if cursor.valid
                && cursor.source == layer.source
                && cursor.source_frame + 1 == layer.source_frame
            {
                cursor.next_sample
            } else {
                self.rate.audio_samples_before(layer.source_frame)
            };
            *cursor = AudioCursor {
                source: layer.source,
                source_frame: layer.source_frame,
                next_sample: start + samples as u64,
                valid: true,
            };
            if let Some((_, clip)) = media.audio.iter().find(|(s, _)| *s == layer.source) {
                mix_in(
                    &mut self.mix[..mix_len],
                    ch,
                    clip,
                    start as usize,
                    layer.opacity,
                );
            }
        }
        if !drawn {
            video.fill_idle();
        }

        // Peaks of channels 1 and 2, then out as 32-bit integers.
        let mut peaks = [0.0f32; 2];
        for frame in self.mix[..mix_len].chunks_exact(ch) {
            for (peak, s) in peaks.iter_mut().zip(frame) {
                *peak = peak.max(s.abs().min(1.0));
            }
        }
        for (slot, peak) in self.stats.peaks.iter().zip(peaks) {
            slot.fetch_max(peak.to_bits(), Ordering::Relaxed);
        }
        for (out, s) in audio.iter_mut().zip(&self.mix[..mix_len]) {
            *out = (s.clamp(-1.0, 1.0) * i32::MAX as f32) as i32;
        }
        samples as u32
    }

    fn apply_installs(&mut self) {
        while let Ok((player, media)) = self.installs.pop() {
            let p = player.0 as usize;
            let Some(slot) = self.media.get_mut(p) else {
                if let Some(m) = media {
                    give_back(&mut self.garbage, &self.stats, m);
                }
                continue;
            };
            self.cursors[p] = NO_CURSOR;
            if let Some(old) = std::mem::replace(slot, media) {
                give_back(&mut self.garbage, &self.stats, old);
            }
        }
    }
}

fn give_back(garbage: &mut Producer<Box<PlayerMedia>>, stats: &OutputStats, m: Box<PlayerMedia>) {
    if let Err(rtrb::PushError::Full(m)) = garbage.push(m) {
        // Never free on the output thread.
        std::mem::forget(m);
        stats.leaked.fetch_add(1, Ordering::Relaxed);
    }
}

/// Adds `clip`'s samples from `start` into `mix` (interleaved, `ch`
/// channels) at `gain`. Clip channels beyond the output's are dropped.
fn mix_in(mix: &mut [f32], ch: usize, clip: &ClipAudio, start: usize, gain: f32) {
    let clip_ch = usize::from(clip.channels);
    if clip_ch == 0 {
        return;
    }
    let used = clip_ch.min(ch);
    let from = start.saturating_mul(clip_ch).min(clip.samples.len());
    let src = &clip.samples[from..];
    for (out, inp) in mix.chunks_exact_mut(ch).zip(src.chunks_exact(clip_ch)) {
        for c in 0..used {
            out[c] += inp[c] * gain;
        }
    }
}
