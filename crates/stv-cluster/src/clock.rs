//! The shared clock: how the operator knows what time it is on a node.
//!
//! Each ping notes the operator's clock when it was sent and answered and
//! the node's clock in between. The node's clock was read somewhere in
//! that round trip, so the estimate from one ping is off by at most half
//! the round trip. Of the recent pings, the one with the shortest round
//! trip is the most accurate (on a wired LAN, well under a millisecond),
//! and recent ones follow the clocks' slow drift.
//!
//! The operator turns "start in a few frames" into a time on the node's
//! clock, on a frame boundary of that node's output; the node turns it
//! into its nearest output frame. With genlocked outputs, every node's
//! frames are shown at the same instants, so as long as each estimate is
//! within half a frame (about 8 ms at 59.94), every node picks the same
//! frame.

use std::collections::VecDeque;

use stv_engine::{FrameRate, Frames};

use crate::protocol::Timing;

/// Pings kept for the estimate.
const KEPT: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ping {
    rtt: i64,
    offset: i64,
}

/// Estimates a node's clock from recent pings.
#[derive(Debug, Clone, Default)]
pub struct ClockEstimate {
    pings: VecDeque<Ping>,
}

impl ClockEstimate {
    /// Adds a ping: sent and received on this side's clock, `node` the
    /// node's answer.
    pub fn add(&mut self, sent: i64, node: i64, received: i64) {
        if received < sent {
            return;
        }
        let rtt = received - sent;
        let midpoint = sent + rtt / 2;
        self.pings.push_back(Ping {
            rtt,
            offset: node - midpoint,
        });
        if self.pings.len() > KEPT {
            self.pings.pop_front();
        }
    }

    fn best(&self) -> Option<Ping> {
        self.pings.iter().copied().min_by_key(|p| p.rtt)
    }

    /// Node clock minus this side's clock.
    pub fn offset(&self) -> Option<i64> {
        self.best().map(|p| p.offset)
    }

    /// The best round trip.
    pub fn rtt(&self) -> Option<i64> {
        self.best().map(|p| p.rtt)
    }

    /// How far the estimate can be off.
    pub fn error(&self) -> Option<i64> {
        self.best().map(|p| p.rtt / 2 + 1)
    }
}

/// When `frame` is shown, on the node's clock, from a known frame's time.
pub fn frame_time(timing: Timing, rate: FrameRate, frame: Frames) -> i64 {
    let at = |f: Frames| rate.frame_to_nanos(f) as i128;
    let ns = i128::from(timing.at) + at(frame) - at(timing.frame);
    i64::try_from(ns).unwrap_or(i64::MAX)
}

/// The first frame shown at or after node time `t`, and its time.
pub fn first_frame_after(timing: Timing, rate: FrameRate, t: i64) -> (Frames, i64) {
    let since = i128::from(t) - i128::from(timing.at);
    let mut frame = if since <= 0 {
        timing.frame
    } else {
        let base = rate.frame_to_nanos(timing.frame);
        rate.nanos_to_frame(base + since as u128)
    };
    while frame_time(timing, rate, frame) < t {
        frame += 1;
    }
    (frame, frame_time(timing, rate, frame))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shortest_round_trip_wins() {
        let mut c = ClockEstimate::default();
        assert_eq!(c.offset(), None);
        // Node clock = ours + 1000. A slow ping whose answer was delayed…
        c.add(0, 1000 + 10, 400);
        // …and a quick one.
        c.add(1000, 2000 + 5, 1010);
        assert_eq!(c.rtt(), Some(10));
        assert_eq!(c.offset(), Some(1000));
        assert!(c.error().unwrap() <= 6);
        // Backwards answers are ignored.
        c.add(10, 0, 5);
        assert_eq!(c.rtt(), Some(10));
    }

    #[test]
    fn frames_and_times() {
        let rate = FrameRate::new(60_000, 1001);
        let timing = Timing {
            frame: 100,
            at: 5_000_000_000,
        };
        assert_eq!(frame_time(timing, rate, 100), 5_000_000_000);
        // 60 frames at 59.94 are 1.001 s.
        assert_eq!(frame_time(timing, rate, 160), 6_001_000_000);
        let (f, t) = first_frame_after(timing, rate, 6_000_000_000);
        assert_eq!(f, 160);
        assert_eq!(t, 6_001_000_000);
        let (f, _) = first_frame_after(timing, rate, 6_001_000_000);
        assert_eq!(f, 160);
        let (f, _) = first_frame_after(timing, rate, 6_001_000_001);
        assert_eq!(f, 161);
        let (f, _) = first_frame_after(timing, rate, 0);
        assert_eq!(f, 100);
    }
}
