//! The live session: a show, its output, and what's playing.
//!
//! **Layers and players.** The output has two layers, background and
//! overlay, each with two players (A and B). Firing a pad loads its clip
//! onto the layer's player that isn't on screen and starts it, while the
//! one that is on screen leaves on exactly the same frame: a
//! frame-accurate replacement. Firing the pad that's playing restarts it.
//! A clip stays loaded after it stops, so firing it again is instant, and
//! the rundown's standby pad is loaded ahead.
//!
//! **Locks.** The output is shared (`Arc<Mutex<Output>>`) so the app can
//! show its picture without waiting for the session. Slow work (probing,
//! reading audio, allocating pre-roll frames) happens without holding the
//! output's lock.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use stv_backend::{Output, OutputConfig, OutputError, OutputStatus, Program};
use stv_engine::{
    Clip, EventKind, FrameRate, Frames, PixelFormat, PlayState, PlayerId, SourceId, TimecodeBase,
    Timeline, VideoFormat,
};
use stv_media::preroll::OpenSource;
use stv_media::{ClipAudio, MediaError, MediaInfo};

use crate::log::{LogEntry, PlayLog, now};
use crate::media::Media;
use crate::show::{
    LayerDoc, PadDoc, RundownItem, Show, ShowError, resolve_file, seconds_to_frames,
};
use crate::undo::UndoHistory;

/// Players per layer (A/B), and layers.
const PER_LAYER: u32 = 2;
const PLAYERS: u32 = PER_LAYER * LayerDoc::ALL.len() as u32;
/// Frames each player decodes ahead.
const PREROLL_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq)]
pub enum SessionError {
    Show(ShowError),
    Output(OutputError),
    Media(MediaError),
    /// The clip doesn't fit the show's format.
    Unfit {
        file: String,
        problems: Vec<String>,
    },
    NoPad(u32),
    NothingStandingBy,
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Show(e) => write!(f, "{e}"),
            Self::Output(e) => write!(f, "{e}"),
            Self::Media(e) => write!(f, "{e}"),
            Self::Unfit { file, problems } => {
                let name = Path::new(file)
                    .file_name()
                    .map_or(file.clone(), |n| n.to_string_lossy().into_owned());
                write!(f, "{name} {}", problems.join("; "))
            }
            Self::NoPad(slot) => write!(f, "pad {} is empty", slot + 1),
            Self::NothingStandingBy => write!(f, "nothing is standing by"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<ShowError> for SessionError {
    fn from(e: ShowError) -> Self {
        Self::Show(e)
    }
}
impl From<OutputError> for SessionError {
    fn from(e: OutputError) -> Self {
        Self::Output(e)
    }
}
impl From<MediaError> for SessionError {
    fn from(e: MediaError) -> Self {
        Self::Media(e)
    }
}

pub type Result<T> = std::result::Result<T, SessionError>;

/// A probed clip with its audio, kept so it loads quickly next time.
#[derive(Clone)]
struct CachedClip {
    info: MediaInfo,
    audio: Arc<ClipAudio>,
}

/// What a player has loaded.
#[derive(Debug, Clone, Default)]
struct PlayerUse {
    /// The pad as it was when loaded (an edited pad is loaded again).
    pad: Option<PadDoc>,
}

/// How the output is driven.
enum OutputKind {
    /// A window output on its own clock.
    Window,
    /// No clock: tests render frames themselves.
    Offline,
}

#[derive(Debug, Clone, Serialize)]
pub struct PadState {
    pub slot: u32,
    /// "playing", "held", "loaded" (ready to fire) or "idle".
    pub state: &'static str,
    pub position: Frames,
    pub length: Frames,
    /// Seconds left (when playing or held).
    pub remaining: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionStatus {
    pub name: String,
    pub path: Option<String>,
    pub dirty: bool,
    pub undo: Option<String>,
    pub redo: Option<String>,
    pub standby: Option<usize>,
    pub output: OutputStatus,
    /// Pads that are loaded or on screen.
    pub pads: Vec<PadState>,
    pub log_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Problem {
    pub slot: Option<u32>,
    pub title: String,
    pub file: String,
    pub problem: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LibraryEntry {
    pub file: String,
    pub name: String,
    pub info: Option<MediaInfo>,
    /// Why it can't be played (missing, unreadable, wrong format).
    pub problems: Vec<String>,
    /// Pads that use it.
    pub pads: Vec<u32>,
}

pub struct Session {
    show: Show,
    path: Option<PathBuf>,
    dirty: bool,
    media: Arc<dyn Media>,
    kind: OutputKind,
    output: Arc<Mutex<Output>>,
    cache: HashMap<PathBuf, CachedClip>,
    players: Vec<PlayerUse>,
    standby: Option<usize>,
    history: UndoHistory,
    log: PlayLog,
}

fn output_config(show: &Show) -> Result<OutputConfig> {
    let format = show
        .video_format()
        .ok_or_else(|| ShowError::Invalid(format!("unknown format {}", show.video_format)))?;
    let mut config = OutputConfig::new(format);
    config.keyed = show.keyed;
    config.audio_channels = show.audio_channels;
    config.players = PLAYERS;
    config.preroll_depth = PREROLL_DEPTH;
    Ok(config)
}

fn lock(output: &Mutex<Output>) -> MutexGuard<'_, Output> {
    output.lock().unwrap_or_else(|e| e.into_inner())
}

impl Session {
    /// A session playing to a window output.
    pub fn new_window(show: Show, media: Arc<dyn Media>) -> Result<Session> {
        show.validate()?;
        let output = Output::open_window(output_config(&show)?)?;
        Ok(Self::with_output(show, media, output, OutputKind::Window))
    }

    /// A session whose output frames the caller renders with the returned
    /// [`Program`] (tests).
    pub fn new_offline(show: Show, media: Arc<dyn Media>) -> Result<(Session, Program)> {
        show.validate()?;
        let (output, program) = Output::create(output_config(&show)?, PixelFormat::Bgra8)?;
        Ok((
            Self::with_output(show, media, output, OutputKind::Offline),
            program,
        ))
    }

    fn with_output(show: Show, media: Arc<dyn Media>, output: Output, kind: OutputKind) -> Self {
        Session {
            show,
            path: None,
            dirty: false,
            media,
            kind,
            output: Arc::new(Mutex::new(output)),
            cache: HashMap::new(),
            players: vec![PlayerUse::default(); PLAYERS as usize],
            standby: None,
            history: UndoHistory::default(),
            log: PlayLog::new(PLAYERS as usize),
        }
    }

    /// The output, for showing its picture without the session's lock.
    /// Changes when the show's format changes.
    pub fn output(&self) -> Arc<Mutex<Output>> {
        Arc::clone(&self.output)
    }

    pub fn show(&self) -> &Show {
        &self.show
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn rate(&self) -> FrameRate {
        self.show
            .video_format()
            .unwrap_or(VideoFormat::Hd1080p5994)
            .frame_rate()
    }

    fn show_dir(&self) -> Option<&Path> {
        self.path.as_deref().and_then(Path::parent)
    }

    fn file_path(&self, file: &str) -> PathBuf {
        resolve_file(file, self.show_dir())
    }

    // -----------------------------------------------------------------
    // Shows
    // -----------------------------------------------------------------

    /// Replaces the show (open or new): stops everything, reopens the
    /// output if the format differs, forgets undo history.
    fn replace_show(&mut self, show: Show, path: Option<PathBuf>) -> Result<()> {
        show.validate()?;
        let reopen = output_config(&show)? != output_config(&self.show)?;
        lock(&self.output).stop_all_now();
        self.close_log_entries();
        self.show = show;
        self.path = path;
        self.dirty = false;
        self.history = UndoHistory::default();
        self.standby = None;
        if reopen {
            self.reopen_output()?;
        } else {
            for (p, used) in self.players.iter().enumerate() {
                if used.pad.is_some() {
                    let _ = lock(&self.output).unload(PlayerId(p as u32));
                }
            }
            self.players = vec![PlayerUse::default(); PLAYERS as usize];
        }
        Ok(())
    }

    pub fn new_show(&mut self, format: VideoFormat) -> Result<()> {
        self.replace_show(Show::new(format), None)
    }

    pub fn open_show(&mut self, path: &Path) -> Result<()> {
        let show = Show::load(path)?;
        self.replace_show(show, Some(path.to_path_buf()))
    }

    /// Saves to `path` (or where it was opened from).
    pub fn save_show(&mut self, path: Option<&Path>) -> Result<()> {
        let path = match path {
            Some(p) => p.to_path_buf(),
            None => self
                .path
                .clone()
                .ok_or_else(|| ShowError::Io("the show hasn't been saved yet".into()))?,
        };
        self.show.save(&path)?;
        self.path = Some(path);
        self.dirty = false;
        Ok(())
    }

    fn reopen_output(&mut self) -> Result<()> {
        let config = output_config(&self.show)?;
        let output = match self.kind {
            OutputKind::Window => Output::open_window(config)?,
            OutputKind::Offline => {
                return Err(SessionError::Output(OutputError::Busy));
            }
        };
        // The old output (and its thread) goes when the last user of it
        // lets go.
        self.output = Arc::new(Mutex::new(output));
        self.players = vec![PlayerUse::default(); PLAYERS as usize];
        // Clips are decoded in the output's pixel format and checked
        // against its format: probe again.
        self.cache.clear();
        Ok(())
    }

    // -----------------------------------------------------------------
    // Edits (each one undoable)
    // -----------------------------------------------------------------

    /// Applies `edit` to a copy of the show; if the result is valid, it
    /// becomes the show and the old one is recorded for undo as `label`.
    fn edit(&mut self, label: &str, edit: impl FnOnce(&mut Show)) -> Result<()> {
        let mut show = self.show.clone();
        edit(&mut show);
        if show == self.show {
            return Ok(());
        }
        show.validate()?;
        let before = std::mem::replace(&mut self.show, show);
        self.after_change(&before)?;
        self.history.record(label, before);
        self.dirty = true;
        Ok(())
    }

    /// Follows up a change of the show from `before`.
    fn after_change(&mut self, before: &Show) -> Result<()> {
        if output_config(before)? != output_config(&self.show)? {
            self.close_log_entries();
            self.reopen_output()?;
        }
        if self.standby.is_some_and(|i| i >= self.show.rundown.len()) {
            self.standby = None;
        }
        Ok(())
    }

    pub fn set_pad(&mut self, pad: PadDoc) -> Result<()> {
        let label = if self.show.pad(pad.slot).is_some() {
            "Edit Pad"
        } else {
            "Add Pad"
        };
        self.edit(label, |s| s.set_pad(pad))
    }

    pub fn clear_pad(&mut self, slot: u32) -> Result<()> {
        self.edit("Clear Pad", |s| {
            s.clear_pad(slot);
        })
    }

    pub fn set_rundown(&mut self, items: Vec<RundownItem>) -> Result<()> {
        self.edit("Edit Rundown", |s| s.rundown = items)
    }

    pub fn set_name(&mut self, name: &str) -> Result<()> {
        self.edit("Rename Show", |s| s.name = name.to_string())
    }

    /// Banks (their names), pads per bank and grid columns. Pads beyond
    /// the new size are refused (clear them first).
    pub fn set_banks(&mut self, banks: Vec<String>, slots: u32, columns: u32) -> Result<()> {
        self.edit("Edit Banks", |s| {
            s.banks = banks;
            s.slots = slots;
            s.columns = columns;
        })
    }

    /// The output format, fill + key, and audio channels. Reopens the
    /// output (everything stops).
    pub fn set_output_format(
        &mut self,
        format: VideoFormat,
        keyed: bool,
        channels: u16,
    ) -> Result<()> {
        self.edit("Change Output Format", |s| {
            s.video_format = format.name();
            s.keyed = keyed;
            s.audio_channels = channels;
        })
    }

    pub fn add_to_library(&mut self, files: &[String]) -> Result<usize> {
        let new: Vec<String> = files
            .iter()
            .filter(|f| !self.show.library.contains(f))
            .cloned()
            .collect();
        let added = new.len();
        self.edit("Add to Library", |s| s.library.extend(new))?;
        Ok(added)
    }

    pub fn remove_from_library(&mut self, file: &str) -> Result<()> {
        self.edit("Remove from Library", |s| s.library.retain(|f| f != file))
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.history.undo_label()
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.history.redo_label()
    }

    pub fn undo(&mut self) -> Result<Option<String>> {
        let Some((label, before)) = self.history.undo(self.show.clone()) else {
            return Ok(None);
        };
        let current = std::mem::replace(&mut self.show, before);
        self.after_change(&current)?;
        self.dirty = true;
        Ok(Some(label))
    }

    pub fn redo(&mut self) -> Result<Option<String>> {
        let Some((label, after)) = self.history.redo(self.show.clone()) else {
            return Ok(None);
        };
        let current = std::mem::replace(&mut self.show, after);
        self.after_change(&current)?;
        self.dirty = true;
        Ok(Some(label))
    }

    // -----------------------------------------------------------------
    // Media
    // -----------------------------------------------------------------

    /// A clip's properties and audio, probed once. SLOW the first time.
    fn clip(&mut self, path: &Path) -> Result<CachedClip> {
        if let Some(c) = self.cache.get(path) {
            return Ok(c.clone());
        }
        let p = path.to_string_lossy();
        let info = self.media.probe(&p)?;
        let audio = if info.audio_channels > 0 {
            self.media.open(&p, PixelFormat::Bgra8)?.read_audio()?
        } else {
            ClipAudio::default()
        };
        let clip = CachedClip {
            info,
            audio: Arc::new(audio),
        };
        self.cache.insert(path.to_path_buf(), clip.clone());
        Ok(clip)
    }

    /// Probes a file (cached), without its audio. For the library.
    fn probe(&mut self, path: &Path) -> std::result::Result<MediaInfo, MediaError> {
        if let Some(c) = self.cache.get(path) {
            return Ok(c.info.clone());
        }
        self.media.probe(&path.to_string_lossy())
    }

    /// Loads `pad` onto `player`.
    fn load_pad(&mut self, player: PlayerId, pad: &PadDoc) -> Result<()> {
        let path = self.file_path(&pad.file);
        let clip = self.clip(&path)?;
        let format = self.show.video_format().unwrap_or(VideoFormat::Hd1080p5994);
        let problems = clip.info.problems_for(format);
        if !problems.is_empty() {
            return Err(SessionError::Unfit {
                file: pad.file.clone(),
                problems,
            });
        }
        let timeline = Timeline::builder()
            .clip(Clip::new(SourceId(0), clip.info.frames))
            .end_action(pad.at_end.end_action())
            .build()
            .map_err(|e| ShowError::Invalid(e.to_string()))?;
        let spec = lock(&self.output).spec();
        let media = Arc::clone(&self.media);
        let file = path.to_string_lossy().into_owned();
        let pixel = spec.pixel;
        let open: OpenSource = Box::new(move |_| media.open(&file, pixel));
        let prepared = spec.prepare(
            timeline,
            vec![(SourceId(0), clip.audio)],
            open,
            Some(pad.title.clone()),
        );
        lock(&self.output).load_prepared(player, prepared)?;
        self.players[player.0 as usize].pad = Some(pad.clone());
        Ok(())
    }

    // -----------------------------------------------------------------
    // Playing
    // -----------------------------------------------------------------

    fn layer_players(layer: LayerDoc) -> [PlayerId; 2] {
        let first = layer.index() as u32 * PER_LAYER;
        [PlayerId(first), PlayerId(first + 1)]
    }

    /// The player that has `pad` loaded as it is now, if any.
    fn player_with(&self, pad: &PadDoc) -> Option<PlayerId> {
        Self::layer_players(pad.layer)
            .into_iter()
            .find(|p| self.players[p.0 as usize].pad.as_ref() == Some(pad))
    }

    /// A player on `layer` to load a pad on: one that isn't on screen or
    /// about to start. `None` if both are busy.
    fn free_player(&self, layer: LayerDoc) -> Option<PlayerId> {
        let mut out = lock(&self.output);
        Self::layer_players(layer)
            .into_iter()
            .find(|&p| out.is_free(p))
    }

    fn pad(&self, slot: u32) -> Result<PadDoc> {
        self.show
            .pad(slot)
            .cloned()
            .ok_or(SessionError::NoPad(slot))
    }

    /// Fires a pad: starts it a few frames from now, replacing what's on
    /// its layer on the same frame. Returns the output frame it starts
    /// on. Can be SLOW if the clip isn't loaded yet.
    pub fn fire(&mut self, slot: u32) -> Result<Frames> {
        self.poll();
        let pad = self.pad(slot)?;
        let player = match self.player_with(&pad) {
            Some(p) => p,
            None => {
                // Both busy (one is fading out): take the first.
                let p = self
                    .free_player(pad.layer)
                    .unwrap_or(Self::layer_players(pad.layer)[0]);
                self.load_pad(p, &pad)?;
                p
            }
        };
        let [a, b] = Self::layer_players(pad.layer);
        let other = if player == a { b } else { a };
        let fade_in = seconds_to_frames(pad.fade_in, self.rate()) as u32;
        let mut out = lock(&self.output);
        let replaced = (!out.is_free(other)).then_some((other, 0));
        Ok(out.play_replacing(player, fade_in, replaced)?)
    }

    /// Stops a pad (with its fade-out) if it's on screen.
    pub fn stop(&mut self, slot: u32) -> Result<()> {
        self.poll();
        let pad = self.pad(slot)?;
        let fade = seconds_to_frames(pad.fade_out, self.rate()) as u32;
        let mut out = lock(&self.output);
        for p in Self::layer_players(pad.layer) {
            let loaded = self.players[p.0 as usize]
                .pad
                .as_ref()
                .is_some_and(|l| l.slot == slot);
            if loaded && out.state(p) != PlayState::Stopped {
                out.fade_out(p, fade)?;
            }
        }
        Ok(())
    }

    /// Holds or resumes a pad that's on screen.
    pub fn toggle_hold(&mut self, slot: u32) -> Result<()> {
        self.poll();
        let mut out = lock(&self.output);
        for (i, used) in self.players.iter().enumerate() {
            if used.pad.as_ref().is_some_and(|p| p.slot == slot) {
                let p = PlayerId(i as u32);
                match out.state(p) {
                    PlayState::Playing => out.hold(p)?,
                    PlayState::Held => {
                        out.resume(p)?;
                    }
                    PlayState::Stopped => {}
                }
            }
        }
        Ok(())
    }

    /// Stops a layer, or everything, fading over `seconds`.
    pub fn stop_all(&mut self, layer: Option<LayerDoc>, seconds: f64) -> Result<()> {
        self.poll();
        let fade = seconds_to_frames(seconds, self.rate()) as u32;
        let mut out = lock(&self.output);
        for l in LayerDoc::ALL {
            if layer.is_some_and(|only| only != l) {
                continue;
            }
            for p in Self::layer_players(l) {
                if out.state(p) != PlayState::Stopped {
                    out.fade_out(p, fade)?;
                }
            }
        }
        Ok(())
    }

    // -----------------------------------------------------------------
    // Rundown
    // -----------------------------------------------------------------

    pub fn standby(&self) -> Option<usize> {
        self.standby
    }

    /// Puts a rundown line on standby and loads its pad ahead, so GO is
    /// instant. Can be SLOW (loading).
    pub fn set_standby(&mut self, index: Option<usize>) -> Result<()> {
        self.standby = index.filter(|&i| i < self.show.rundown.len());
        self.preload_standby()
    }

    fn preload_standby(&mut self) -> Result<()> {
        let Some(item) = self.standby.and_then(|i| self.show.rundown.get(i)) else {
            return Ok(());
        };
        let pad = self.pad(item.slot)?;
        if self.player_with(&pad).is_some() {
            return Ok(());
        }
        match self.free_player(pad.layer) {
            Some(player) => self.load_pad(player, &pad),
            None => Ok(()), // both players busy; it loads on GO
        }
    }

    /// Fires the standby line, moves standby to the next line and loads
    /// it. Returns the output frame the pad starts on.
    pub fn go(&mut self) -> Result<Frames> {
        let index = self.standby.ok_or(SessionError::NothingStandingBy)?;
        let slot = self
            .show
            .rundown
            .get(index)
            .ok_or(SessionError::NothingStandingBy)?
            .slot;
        let at = self.fire(slot)?;
        let next = index + 1;
        self.standby = (next < self.show.rundown.len()).then_some(next);
        // A failed preload shows up on GO; the fire itself worked.
        let _ = self.preload_standby();
        Ok(at)
    }

    // -----------------------------------------------------------------
    // Status, log, checks
    // -----------------------------------------------------------------

    /// Reads what the output did (for the play log). Called by the other
    /// methods; call it regularly too.
    pub fn poll(&mut self) {
        let (events, rate) = {
            let mut out = lock(&self.output);
            (out.take_events(), self.rate())
        };
        let per_frame = rate.frames_to_seconds(1);
        let tc = TimecodeBase::for_rate(rate);
        for event in events {
            match event.kind {
                EventKind::Started { player, .. } => {
                    let Some(pad) = self
                        .players
                        .get(player.0 as usize)
                        .and_then(|u| u.pad.clone())
                    else {
                        continue;
                    };
                    let slots = self.show.slots.max(1);
                    let entry = LogEntry {
                        started: now(),
                        start_frame: event.frame,
                        start_timecode: tc.timecode(event.frame).to_string(),
                        frames: 0,
                        seconds: 0.0,
                        show: self.show.name.clone(),
                        slot: pad.slot,
                        bank: pad.slot / slots + 1,
                        pad: pad.slot % slots + 1,
                        title: pad.title.clone(),
                        file: pad.file.clone(),
                        layer: match pad.layer {
                            LayerDoc::Background => "background",
                            LayerDoc::Overlay => "overlay",
                        }
                        .into(),
                        open: true,
                    };
                    self.log.start(player.0 as usize, entry, per_frame);
                }
                EventKind::Stopped { player } => {
                    self.log.stop(player.0 as usize, event.frame, per_frame);
                }
                _ => {}
            }
        }
    }

    fn close_log_entries(&mut self) {
        let frame = lock(&self.output).frame();
        let per_frame = self.rate().frames_to_seconds(1);
        for p in 0..PLAYERS as usize {
            self.log.stop(p, frame, per_frame);
        }
    }

    /// Folder for daily play log files (`YYYY-MM-DD.jsonl`, UTC days).
    pub fn set_log_dir(&mut self, dir: Option<PathBuf>) {
        self.log.dir = dir;
    }

    pub fn log_entries(&self) -> &[LogEntry] {
        self.log.entries()
    }

    pub fn clear_log(&mut self) {
        self.log.clear();
    }

    pub fn status(&mut self) -> SessionStatus {
        self.poll();
        let rate = self.rate();
        let mut out = lock(&self.output);
        let output = out.status();
        let mut pads: Vec<PadState> = Vec::new();
        for (i, used) in self.players.iter().enumerate() {
            let Some(pad) = &used.pad else { continue };
            let Some(p) = output.players.get(i) else {
                continue;
            };
            let state = match p.state {
                "playing" => "playing",
                "held" => "held",
                _ => "loaded",
            };
            let remaining = if state == "loaded" {
                0.0
            } else {
                rate.frames_to_seconds(p.length.saturating_sub(p.position + 1))
            };
            let s = PadState {
                slot: pad.slot,
                state,
                position: p.position,
                length: p.length,
                remaining,
            };
            // A pad loaded on both players: report the one on screen.
            match pads.iter_mut().find(|x| x.slot == pad.slot) {
                Some(x) if x.state == "loaded" => *x = s,
                Some(_) => {}
                None => pads.push(s),
            }
        }
        drop(out);
        SessionStatus {
            name: self.show.name.clone(),
            path: self.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            dirty: self.dirty,
            undo: self.undo_label().map(str::to_string),
            redo: self.redo_label().map(str::to_string),
            standby: self.standby,
            output,
            pads,
            log_error: self.log.last_error.clone(),
        }
    }

    /// Everything that would stop the show from playing: missing or
    /// unreadable files, clips that don't fit the format. SLOW (probes).
    pub fn preflight(&mut self) -> Vec<Problem> {
        let format = self.show.video_format().unwrap_or(VideoFormat::Hd1080p5994);
        let pads = self.show.pads.clone();
        let mut problems = Vec::new();
        for pad in pads {
            let path = self.file_path(&pad.file);
            let found = match self.probe(&path) {
                Ok(info) => info.problems_for(format),
                Err(e) => vec![e.to_string()],
            };
            for problem in found {
                problems.push(Problem {
                    slot: Some(pad.slot),
                    title: pad.title.clone(),
                    file: pad.file.clone(),
                    problem,
                });
            }
        }
        if self.show.pads.is_empty() {
            problems.push(Problem {
                slot: None,
                title: String::new(),
                file: String::new(),
                problem: "the show has no pads".into(),
            });
        }
        problems
    }

    /// The show's media files with their properties. SLOW (probes).
    pub fn library(&mut self) -> Vec<LibraryEntry> {
        let format = self.show.video_format().unwrap_or(VideoFormat::Hd1080p5994);
        let files = self.show.files();
        files
            .into_iter()
            .map(|file| {
                let path = self.file_path(&file);
                let (info, problems) = match self.probe(&path) {
                    Ok(info) => {
                        let problems = info.problems_for(format);
                        (Some(info), problems)
                    }
                    Err(e) => (None, vec![e.to_string()]),
                };
                let pads = self
                    .show
                    .pads
                    .iter()
                    .filter(|p| p.file == file)
                    .map(|p| p.slot)
                    .collect();
                let name = Path::new(&file)
                    .file_name()
                    .map_or(file.clone(), |n| n.to_string_lossy().into_owned());
                LibraryEntry {
                    file,
                    name,
                    info,
                    problems,
                    pads,
                }
            })
            .collect()
    }
}

/// Stops every player at once (no fades): used when the show changes.
trait StopAllNow {
    fn stop_all_now(&mut self);
}

impl StopAllNow for Output {
    fn stop_all_now(&mut self) {
        for p in 0..PLAYERS {
            let _ = self.stop(PlayerId(p));
        }
    }
}
