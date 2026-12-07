//! Predicts the frames a player will show, so a decoder can prepare them
//! ahead of time.
//!
//! The prediction follows the same rules as the engine (`render.rs`) for
//! a player left alone: jumps, loops and vamps (a vamp keeps looping until
//! released), holds, stops, fade-outs and the end action. Operator actions
//! and other players change the path; the session then predicts again
//! from the player's new state. `tests/path.rs` checks that the prediction
//! matches what the engine actually shows.

use crate::{EndAction, Frames, LoopCount, MarkerAction, SourceId, Timeline};

/// Where a prediction starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathStart {
    /// The first timeline frame shown.
    pub position: Frames,
    /// Markers at `position` don't fire (the playhead landed there: a
    /// start, seek or jump). False when continuing through it in play,
    /// as when resuming after a hold.
    pub landed: bool,
    /// The player was released from its next vamp.
    pub released: bool,
}

impl PathStart {
    /// Firing a pad: from the top.
    pub const TOP: Self = Self {
        position: 0,
        landed: true,
        released: false,
    };

    /// From a position the playhead was put at.
    pub fn at(position: Frames) -> Self {
        Self {
            position,
            landed: true,
            released: false,
        }
    }
}

/// One frame of a predicted path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathFrame {
    /// The timeline position shown.
    pub position: Frames,
    /// What it shows: `None` in a gap between clips.
    pub source: Option<(SourceId, Frames)>,
}

/// Iterator over the frames a player will show, in order. Ends where the
/// player stops or freezes (a held frame needs nothing new). Infinite for
/// loops.
pub struct Path<'a> {
    timeline: &'a Timeline,
    position: Frames,
    handled_at: Option<Frames>,
    released: bool,
    loop_remaining: Vec<u32>,
    /// Frames left before a fade-out ends the path.
    fading: Option<u32>,
    done: bool,
}

impl<'a> Path<'a> {
    pub fn new(timeline: &'a Timeline, start: PathStart) -> Self {
        let loop_remaining = timeline.markers().iter().map(initial_loops).collect();
        Self {
            timeline,
            position: start.position.min(timeline.length()),
            handled_at: start.landed.then_some(start.position),
            released: start.released,
            loop_remaining,
            fading: None,
            done: false,
        }
    }

    fn reset_loops(&mut self) {
        for (left, m) in self.loop_remaining.iter_mut().zip(self.timeline.markers()) {
            *left = initial_loops(m);
        }
    }

    fn frame_at(&self, position: Frames) -> PathFrame {
        PathFrame {
            position,
            source: self
                .timeline
                .clip_at(position)
                .map(|c| (c.source, c.source_in + (position - c.start))),
        }
    }

    /// Fires the markers at the playhead, as `Player::fire_markers` does.
    /// Returns `Some(position)` if the path freezes on that frame (a hold),
    /// else `None`; sets `done` on a stop.
    fn fire_markers(&mut self) -> Option<Frames> {
        let pos = self.position;
        self.handled_at = Some(pos);
        for i in self.timeline.markers_at(pos) {
            match self.timeline.markers()[i].action {
                MarkerAction::Jump { to } => {
                    self.land(to);
                    return None;
                }
                MarkerAction::Loop { to, count } => {
                    let jump = match count {
                        LoopCount::Infinite => true,
                        LoopCount::UntilReleased => {
                            let jump = !self.released;
                            self.released = false;
                            jump
                        }
                        LoopCount::Times(n) => {
                            let left = &mut self.loop_remaining[i];
                            if *left > 0 {
                                *left -= 1;
                                true
                            } else {
                                *left = n;
                                false
                            }
                        }
                    };
                    if jump {
                        self.land(to);
                        return None;
                    }
                }
                MarkerAction::Hold => return Some(pos),
                MarkerAction::Stop => {
                    self.done = true;
                    return None;
                }
                MarkerAction::FadeOut { frames } => {
                    // A new fade-out replaces one in progress, as in the
                    // engine. A zero-length one stops before this frame.
                    if frames == 0 {
                        self.done = true;
                        return None;
                    }
                    self.fading = Some(frames);
                }
                MarkerAction::Start { .. }
                | MarkerAction::StopPlayer { .. }
                | MarkerAction::Notify => {}
            }
        }
        None
    }

    fn land(&mut self, to: Frames) {
        self.position = to;
        self.handled_at = Some(to);
    }
}

fn initial_loops(m: &crate::Marker) -> u32 {
    match m.action {
        MarkerAction::Loop {
            count: LoopCount::Times(n),
            ..
        } => n,
        _ => 0,
    }
}

impl Iterator for Path<'_> {
    type Item = PathFrame;

    fn next(&mut self) -> Option<PathFrame> {
        if self.done {
            return None;
        }
        if self.fading == Some(0) {
            self.done = true;
            return None;
        }
        if self.handled_at != Some(self.position)
            && let Some(held) = self.fire_markers()
        {
            self.done = true;
            return Some(self.frame_at(held));
        }
        if self.done {
            return None;
        }
        let length = self.timeline.length();
        if self.position >= length {
            match self.timeline.end_action() {
                EndAction::Stop => {
                    self.done = true;
                    return None;
                }
                EndAction::HoldLastFrame => {
                    self.done = true;
                    return Some(self.frame_at(length - 1));
                }
                EndAction::Loop => {
                    self.land(0);
                    self.reset_loops();
                }
            }
        }
        let frame = self.frame_at(self.position);
        self.position += 1;
        if let Some(left) = self.fading.as_mut() {
            *left -= 1;
        }
        Some(frame)
    }
}

impl Timeline {
    /// The frames a player left alone will show from `start`.
    pub fn path(&self, start: PathStart) -> Path<'_> {
        Path::new(self, start)
    }
}
