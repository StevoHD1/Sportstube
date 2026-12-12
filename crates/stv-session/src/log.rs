//! The play log: what played on which output, when and for how many
//! frames. For sponsor and rights reports.
//!
//! An entry opens when a player starts (on the exact output frame) and
//! closes when it leaves the screen. Closed entries are appended as JSON
//! lines to a file per UTC day in the log folder, if one is set, so
//! nothing is lost if the app quits mid-game. Adapted from Sportsball
//! Jukebox's play log (`utc_date` is copied from it).

use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use stv_engine::Frames;

/// Entries kept in memory for display.
const MEMORY_LIMIT: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    /// Unix time it started, seconds (when the app saw the start).
    pub started: f64,
    /// Output frame it started on, and its timecode.
    pub start_frame: Frames,
    pub start_timecode: String,
    /// Frames it was on screen (0 while still playing).
    pub frames: Frames,
    /// The same in seconds.
    pub seconds: f64,
    #[serde(default)]
    pub show: String,
    pub slot: u32,
    /// 1-based, for people.
    pub bank: u32,
    pub pad: u32,
    pub title: String,
    pub file: String,
    pub layer: String,
    /// The output it played on, and the node that played it.
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub node: String,
    #[serde(default)]
    pub open: bool,
}

#[derive(Debug, Default)]
pub(crate) struct PlayLog {
    entries: Vec<LogEntry>,
    /// Each player's open entry, as an index into `entries`.
    open: Vec<Option<usize>>,
    pub(crate) dir: Option<PathBuf>,
    pub(crate) last_error: Option<String>,
}

pub(crate) fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// `YYYY-MM-DD` (UTC) for a unix time. Copied from Sportsball Jukebox.
pub(crate) fn utc_date(unix: f64) -> String {
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let days = (unix / 86_400.0).floor() as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

impl PlayLog {
    pub(crate) fn new(players: usize) -> Self {
        Self {
            open: vec![None; players],
            ..Self::default()
        }
    }

    /// Opens an entry for `player` (closing any it had open).
    pub(crate) fn start(&mut self, player: usize, entry: LogEntry, rate_seconds: f64) {
        self.stop(player, entry.start_frame, rate_seconds);
        self.trim();
        self.entries.push(entry);
        if let Some(open) = self.open.get_mut(player) {
            *open = Some(self.entries.len() - 1);
        }
    }

    /// Closes `player`'s entry: it left the screen on output frame `at`.
    /// `seconds_per_frame` converts frames to seconds.
    pub(crate) fn stop(&mut self, player: usize, at: Frames, seconds_per_frame: f64) {
        let Some(index) = self.open.get_mut(player).and_then(Option::take) else {
            return;
        };
        let Some(entry) = self.entries.get_mut(index) else {
            return;
        };
        entry.open = false;
        entry.frames = at.saturating_sub(entry.start_frame);
        entry.seconds = entry.frames as f64 * seconds_per_frame;
        let line = serde_json::to_string(entry).unwrap_or_default();
        if let Some(dir) = &self.dir {
            let path = dir.join(format!("{}.jsonl", utc_date(entry.started)));
            let written = std::fs::create_dir_all(dir).and_then(|()| {
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .and_then(|mut f| writeln!(f, "{line}"))
            });
            if let Err(e) = written {
                self.last_error = Some(format!("couldn't write the play log: {e}"));
            }
        }
    }

    pub(crate) fn entries(&self) -> &[LogEntry] {
        &self.entries
    }

    /// Forgets closed entries (open ones stay, to be closed later).
    pub(crate) fn clear(&mut self) {
        let mut kept = Vec::new();
        for open in self.open.iter_mut() {
            if let Some(entry) = open.and_then(|i| self.entries.get(i)) {
                kept.push(entry.clone());
                *open = Some(kept.len() - 1);
            }
        }
        self.entries = kept;
    }

    fn trim(&mut self) {
        if self.entries.len() >= MEMORY_LIMIT {
            let drop = self.entries.len() + 1 - MEMORY_LIMIT;
            // Never drop open entries' indices below zero: open entries
            // are recent, so they survive.
            self.entries.drain(..drop);
            for open in self.open.iter_mut() {
                *open = open.and_then(|i| i.checked_sub(drop));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_utc() {
        assert_eq!(utc_date(0.0), "1970-01-01");
        assert_eq!(utc_date(1_798_675_200.0), "2026-12-31");
        assert_eq!(utc_date(951_782_400.0), "2000-02-29");
    }
}
