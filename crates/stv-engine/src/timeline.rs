//! What a player plays: clips of video sources placed on a timeline of
//! frames, with markers that act at exact frames.
//!
//! Timelines are validated and immutable once built. To edit one, build a
//! new one and load it; the output thread never sees a half-edited
//! timeline.

use std::collections::HashSet;
use std::fmt;

use crate::{Frames, PlayerId};

/// Identifies a media source (a decoded file) to the decoder and output
/// stages. The engine only passes it through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourceId(pub u32);

/// A range of a source placed on the timeline. Source frames map 1:1 to
/// output frames (preflight makes sure the rates match).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clip {
    pub source: SourceId,
    /// Where the clip starts on the timeline.
    pub start: Frames,
    /// The source frame shown at `start` (the in point).
    pub source_in: Frames,
    pub length: Frames,
}

impl Clip {
    /// `length` frames of `source` from its first frame, at timeline 0.
    pub fn new(source: SourceId, length: Frames) -> Self {
        Self {
            source,
            start: 0,
            source_in: 0,
            length,
        }
    }

    pub fn at(mut self, start: Frames) -> Self {
        self.start = start;
        self
    }

    /// Starts `source_in` frames into the source.
    pub fn from_source_frame(mut self, source_in: Frames) -> Self {
        self.source_in = source_in;
        self
    }

    /// Timeline position just after the clip's last frame.
    pub fn end(&self) -> Frames {
        self.start + self.length
    }
}

/// Stable identifier the UI uses to refer to a marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MarkerId(pub u64);

/// How many times a [`MarkerAction::Loop`] jumps back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopCount {
    /// Loop until the player is stopped or reloaded.
    Infinite,
    /// Jump back this many times, so the section plays `n + 1` times, then
    /// continue. The counter re-arms when the playhead passes through.
    Times(u32),
    /// A vamp: loop until the operator releases the player, then continue
    /// past this marker the next time it is reached.
    UntilReleased,
}

/// What happens when the playhead reaches a marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerAction {
    /// Move the playhead to `to` and keep playing.
    Jump { to: Frames },
    /// Jump back to `to` (see [`LoopCount`]).
    Loop { to: Frames, count: LoopCount },
    /// Freeze on the marker's frame (it stays on screen). Playing again
    /// continues after it.
    Hold,
    /// Stop: the player leaves the screen and rewinds.
    Stop,
    /// Fade the player out over `frames` frames, then stop.
    FadeOut { frames: u32 },
    /// Start another player of the same output from the top, on exactly
    /// this frame, fading in over `fade_in` frames. A player that is
    /// already playing restarts, or leaves its vamp if it is holding one.
    Start { player: PlayerId, fade_in: u32 },
    /// Stop another player of the same output on exactly this frame,
    /// fading out over `fade` frames (0 = cut).
    StopPlayer { player: PlayerId, fade: u32 },
    /// Nothing in the engine; the control side reacts to the
    /// [`crate::EventKind::MarkerReached`] event.
    Notify,
}

impl MarkerAction {
    /// The other player this action acts on, if any.
    pub fn targets_player(&self) -> Option<PlayerId> {
        match *self {
            Self::Start { player, .. } | Self::StopPlayer { player, .. } => Some(player),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marker {
    pub id: MarkerId,
    pub position: Frames,
    pub action: MarkerAction,
}

impl Marker {
    pub fn new(id: u64, position: Frames, action: MarkerAction) -> Self {
        Self {
            id: MarkerId(id),
            position,
            action,
        }
    }
}

/// What a player does when it plays past the end of its timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EndAction {
    /// Leave the screen.
    #[default]
    Stop,
    /// Freeze on the last frame until stopped.
    HoldLastFrame,
    /// Go back to the start and keep playing.
    Loop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimelineError {
    EmptyClip(usize),
    /// Clips overlap (a player shows one clip at a time).
    Overlap(usize, usize),
    ClipPastEnd(usize),
    DuplicateMarkerId(MarkerId),
    MarkerPastEnd(MarkerId),
    JumpPastEnd(MarkerId),
    /// A marker acts on the player it belongs to.
    TargetsSelf(MarkerId),
    ZeroLength,
}

impl fmt::Display for TimelineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyClip(i) => write!(f, "clip {i} has no frames"),
            Self::Overlap(a, b) => write!(f, "clips {a} and {b} overlap"),
            Self::ClipPastEnd(i) => write!(f, "clip {i} runs past the end of the timeline"),
            Self::DuplicateMarkerId(id) => write!(f, "marker id {} is used twice", id.0),
            Self::MarkerPastEnd(id) => write!(f, "marker {} is past the end", id.0),
            Self::JumpPastEnd(id) => write!(f, "marker {} jumps past the end", id.0),
            Self::TargetsSelf(id) => write!(f, "marker {} acts on its own player", id.0),
            Self::ZeroLength => write!(f, "timeline has no frames"),
        }
    }
}

impl std::error::Error for TimelineError {}

/// A validated, immutable timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timeline {
    /// Sorted by start; non-overlapping.
    clips: Vec<Clip>,
    /// Sorted by position; ties keep the order they were added.
    markers: Vec<Marker>,
    length: Frames,
    end: EndAction,
}

impl Timeline {
    pub fn builder() -> TimelineBuilder {
        TimelineBuilder::default()
    }

    pub fn clips(&self) -> &[Clip] {
        &self.clips
    }

    pub fn markers(&self) -> &[Marker] {
        &self.markers
    }

    pub fn length(&self) -> Frames {
        self.length
    }

    pub fn end_action(&self) -> EndAction {
        self.end
    }

    /// The clip covering `position`, if any (gaps show nothing).
    pub fn clip_at(&self, position: Frames) -> Option<&Clip> {
        let i = self.clips.partition_point(|c| c.end() <= position);
        self.clips.get(i).filter(|c| c.start <= position)
    }

    /// Indices of the markers at exactly `position`, in order.
    pub(crate) fn markers_at(&self, position: Frames) -> std::ops::Range<usize> {
        let from = self.markers.partition_point(|m| m.position < position);
        let to = self.markers.partition_point(|m| m.position <= position);
        from..to
    }
}

/// Builds and validates a [`Timeline`].
#[derive(Debug, Clone, Default)]
pub struct TimelineBuilder {
    clips: Vec<Clip>,
    markers: Vec<Marker>,
    length: Option<Frames>,
    end: EndAction,
    owner: Option<PlayerId>,
}

impl TimelineBuilder {
    pub fn clip(mut self, clip: Clip) -> Self {
        self.clips.push(clip);
        self
    }

    pub fn marker(mut self, marker: Marker) -> Self {
        self.markers.push(marker);
        self
    }

    /// Sets the length; by default it ends with the last clip.
    pub fn length(mut self, length: Frames) -> Self {
        self.length = Some(length);
        self
    }

    pub fn end_action(mut self, end: EndAction) -> Self {
        self.end = end;
        self
    }

    /// The player this timeline is for, so markers acting on it can be
    /// rejected.
    pub fn for_player(mut self, player: PlayerId) -> Self {
        self.owner = Some(player);
        self
    }

    pub fn build(mut self) -> Result<Timeline, TimelineError> {
        for (i, c) in self.clips.iter().enumerate() {
            if c.length == 0 {
                return Err(TimelineError::EmptyClip(i));
            }
        }
        // Stable sorts: equal positions keep insertion order.
        let mut order: Vec<usize> = (0..self.clips.len()).collect();
        order.sort_by_key(|&i| self.clips[i].start);
        for pair in order.windows(2) {
            if self.clips[pair[0]].end() > self.clips[pair[1]].start {
                return Err(TimelineError::Overlap(pair[0], pair[1]));
            }
        }
        let clips_end = self.clips.iter().map(Clip::end).max().unwrap_or(0);
        let length = self.length.unwrap_or(clips_end);
        if length == 0 {
            return Err(TimelineError::ZeroLength);
        }
        if let Some(i) = self.clips.iter().position(|c| c.end() > length) {
            return Err(TimelineError::ClipPastEnd(i));
        }
        let mut ids = HashSet::new();
        for m in &self.markers {
            if !ids.insert(m.id) {
                return Err(TimelineError::DuplicateMarkerId(m.id));
            }
            if m.position > length {
                return Err(TimelineError::MarkerPastEnd(m.id));
            }
            match m.action {
                MarkerAction::Jump { to } | MarkerAction::Loop { to, .. } if to >= length => {
                    return Err(TimelineError::JumpPastEnd(m.id));
                }
                _ => {}
            }
            if self.owner.is_some() && m.action.targets_player() == self.owner {
                return Err(TimelineError::TargetsSelf(m.id));
            }
        }
        let clips = order.into_iter().map(|i| self.clips[i]).collect();
        self.markers.sort_by_key(|m| m.position);
        Ok(Timeline {
            clips,
            markers: self.markers,
            length,
            end: self.end,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: SourceId = SourceId(1);

    #[test]
    fn clip_lookup_with_gaps() {
        let t = Timeline::builder()
            .clip(Clip::new(S, 10).at(20))
            .clip(Clip::new(S, 10).from_source_frame(100))
            .build()
            .unwrap();
        assert_eq!(t.length(), 30);
        assert_eq!(t.clip_at(0).unwrap().source_in, 100);
        assert_eq!(t.clip_at(9).unwrap().source_in, 100);
        assert!(t.clip_at(10).is_none());
        assert!(t.clip_at(19).is_none());
        assert_eq!(t.clip_at(20).unwrap().start, 20);
        assert!(t.clip_at(30).is_none());
    }

    #[test]
    fn validation() {
        let err = |b: TimelineBuilder| b.build().unwrap_err();
        assert_eq!(err(Timeline::builder()), TimelineError::ZeroLength);
        assert_eq!(
            err(Timeline::builder().clip(Clip::new(S, 0))),
            TimelineError::EmptyClip(0)
        );
        assert_eq!(
            err(Timeline::builder()
                .clip(Clip::new(S, 10))
                .clip(Clip::new(S, 10).at(9))),
            TimelineError::Overlap(0, 1)
        );
        assert_eq!(
            err(Timeline::builder().clip(Clip::new(S, 10)).length(5)),
            TimelineError::ClipPastEnd(0)
        );
        let jump = |to| Marker::new(1, 5, MarkerAction::Jump { to });
        assert_eq!(
            err(Timeline::builder().clip(Clip::new(S, 10)).marker(jump(10))),
            TimelineError::JumpPastEnd(MarkerId(1))
        );
        assert_eq!(
            err(Timeline::builder()
                .clip(Clip::new(S, 10))
                .marker(jump(1))
                .marker(jump(2))),
            TimelineError::DuplicateMarkerId(MarkerId(1))
        );
        let start = Marker::new(
            1,
            5,
            MarkerAction::Start {
                player: PlayerId(3),
                fade_in: 0,
            },
        );
        assert_eq!(
            err(Timeline::builder()
                .clip(Clip::new(S, 10))
                .marker(start)
                .for_player(PlayerId(3))),
            TimelineError::TargetsSelf(MarkerId(1))
        );
    }

    #[test]
    fn markers_sorted_stably() {
        let t = Timeline::builder()
            .clip(Clip::new(S, 10))
            .marker(Marker::new(1, 5, MarkerAction::Notify))
            .marker(Marker::new(2, 2, MarkerAction::Notify))
            .marker(Marker::new(3, 5, MarkerAction::Notify))
            .build()
            .unwrap();
        let ids: Vec<u64> = t.markers().iter().map(|m| m.id.0).collect();
        assert_eq!(ids, [2, 1, 3]);
        assert_eq!(t.markers_at(5), 1..3);
        assert_eq!(t.markers_at(4), 1..1);
    }
}
