//! C ABI over the SportsTube session, consumed by the Swift app.
//! `include/sportstube.h` is hand-written and must be kept in sync with
//! this file; `tests/smoke.c` compiles against the header in CI to catch
//! drift.
//!
//! Conventions (as in Sportsball Jukebox):
//! * Every function is panic-safe: a panic is caught and reported as
//!   `STV_STATUS_INTERNAL_ERROR` rather than unwinding into Swift.
//! * Null pointers are tolerated and reported as `STV_STATUS_NULL_POINTER`.
//! * On failure, a human-readable message is available from
//!   `stv_last_error_message` on the same thread.
//! * Structured data crosses as JSON. Strings returned by the library must
//!   be freed with `stv_string_free`.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StvStatus {
    Ok = 0,
    NullPointer = 1,
    InvalidArgument = 2,
    InternalError = 3,
    Truncated = 4,
}

pub const STV_VERSION_LEN: usize = 32;

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct StvBuildInfo {
    pub version: [c_char; STV_VERSION_LEN],
    /// DeckLink SDI output is compiled in.
    pub decklink: bool,
}

// ---------------------------------------------------------------------
// Error reporting and helpers
// ---------------------------------------------------------------------

thread_local! {
    static LAST_ERROR: RefCell<String> = const { RefCell::new(String::new()) };
}

fn fail(status: StvStatus, message: impl Into<String>) -> StvStatus {
    LAST_ERROR.with(|e| *e.borrow_mut() = message.into());
    status
}

fn guard<F: FnOnce() -> StvStatus>(f: F) -> StvStatus {
    catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|_| fail(StvStatus::InternalError, "internal error (panic)"))
}

/// Copies `s` into a fixed C buffer, NUL-terminated. Returns false if it
/// had to be truncated (at a UTF-8 character boundary).
fn copy_str(s: &str, dst: &mut [c_char]) -> bool {
    let max = dst.len().saturating_sub(1);
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    for (d, b) in dst.iter_mut().zip(&s.as_bytes()[..end]) {
        *d = *b as c_char;
    }
    if let Some(nul) = dst.get_mut(end) {
        *nul = 0;
    }
    end == s.len()
}

/// Hands a string to C; free with `stv_string_free`.
fn to_c(s: String) -> *mut c_char {
    CString::new(s.replace('\0', ""))
        .map(CString::into_raw)
        .unwrap_or(std::ptr::null_mut())
}

// ---------------------------------------------------------------------
// General
// ---------------------------------------------------------------------

/// Frees a string returned by this library. Null is ignored.
///
/// # Safety
/// `s` must be null or a string returned by this library, not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_string_free(s: *mut c_char) {
    if !s.is_null() {
        // SAFETY: the pointer came from `CString::into_raw` in `to_c`.
        drop(unsafe { CString::from_raw(s) });
    }
}

/// Copies the calling thread's last error message into `buf` (always
/// NUL-terminated if `len > 0`). Returns the message length in bytes,
/// excluding the terminator, so callers can detect truncation.
///
/// # Safety
/// `buf` must be null or valid for writes of `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_last_error_message(buf: *mut c_char, len: usize) -> usize {
    LAST_ERROR.with(|e| {
        let e = e.borrow();
        if !buf.is_null() && len > 0 {
            // SAFETY: guaranteed by the caller.
            let dst = unsafe { std::slice::from_raw_parts_mut(buf, len) };
            copy_str(&e, dst);
        }
        e.len()
    })
}

/// Library version as a static NUL-terminated string.
#[unsafe(no_mangle)]
pub extern "C" fn stv_version() -> *const c_char {
    static VERSION: &CStr =
        match CStr::from_bytes_with_nul(concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes()) {
            Ok(v) => v,
            Err(_) => c"unknown",
        };
    VERSION.as_ptr()
}

/// Returns true if the caller's view of the shared structs matches this
/// library's. Callers pass `sizeof` each struct; the Swift app checks this
/// at startup so a stale header fails loudly instead of corrupting memory.
#[unsafe(no_mangle)]
pub extern "C" fn stv_abi_check(build_info_size: usize) -> bool {
    build_info_size == std::mem::size_of::<StvBuildInfo>()
}

/// Fills `out` with what this build can do.
///
/// # Safety
/// `out` must be null or valid for writes of one `StvBuildInfo`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_build_info(out: *mut StvBuildInfo) -> StvStatus {
    guard(|| {
        if out.is_null() {
            return fail(StvStatus::NullPointer, "out is null");
        }
        let info = stv_session::build_info();
        let mut c = StvBuildInfo {
            version: [0; STV_VERSION_LEN],
            decklink: info.decklink,
        };
        copy_str(info.version, &mut c.version);
        // SAFETY: `out` is non-null and valid for writes, per the contract.
        unsafe { out.write(c) };
        StvStatus::Ok
    })
}

/// # Safety
/// `ptr` must be null or a valid NUL-terminated string.
unsafe fn read_str<'a>(ptr: *const c_char, what: &str) -> Result<&'a str, StvStatus> {
    if ptr.is_null() {
        return Err(fail(StvStatus::NullPointer, format!("{what} is null")));
    }
    // SAFETY: guaranteed by the caller.
    unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .map_err(|_| fail(StvStatus::InvalidArgument, format!("{what} is not UTF-8")))
}

/// Runs `f` with panics caught; a `None` result returns NULL (with the
/// error already set).
fn json_call(f: impl FnOnce() -> Option<serde_json::Value>) -> *mut c_char {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Some(v)) => to_c(v.to_string()),
        Ok(None) => std::ptr::null_mut(),
        Err(_) => {
            fail(StvStatus::InternalError, "internal error (panic)");
            std::ptr::null_mut()
        }
    }
}

// ---------------------------------------------------------------------
// Formats and media
// ---------------------------------------------------------------------

/// The video formats SportsTube outputs, as a JSON array of
/// `{name, width, height, interlaced, rate}`. Free with `stv_string_free`.
#[unsafe(no_mangle)]
pub extern "C" fn stv_formats() -> *mut c_char {
    json_call(|| {
        let formats: Vec<_> = stv_engine::VideoFormat::ALL
            .iter()
            .map(|f| {
                serde_json::json!({
                    "name": f.name(),
                    "width": f.width(),
                    "height": f.height(),
                    "interlaced": f.is_interlaced(),
                    "rate": f.frame_rate().to_string(),
                })
            })
            .collect();
        Some(serde_json::Value::Array(formats))
    })
}

/// Reads a clip's properties. If `format` names an output format
/// ("1080p59.94"), the result's `problems` says why the clip can't play
/// on it as it is. Returns JSON, or NULL on failure. SLOW (file I/O): call
/// off the main thread.
///
/// # Safety
/// `path` must be a valid string; `format` null or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_media_probe(
    path: *const c_char,
    format: *const c_char,
) -> *mut c_char {
    json_call(|| {
        // SAFETY: forwarded caller contract.
        let path = unsafe { read_str(path, "path") }.ok()?;
        let format = if format.is_null() {
            None
        } else {
            // SAFETY: forwarded caller contract.
            let name = unsafe { read_str(format, "format") }.ok()?;
            let Some(f) = stv_engine::VideoFormat::from_name(name) else {
                fail(StvStatus::InvalidArgument, format!("unknown format {name}"));
                return None;
            };
            Some(f)
        };
        let info = stv_media::probe(path)
            .map_err(|e| fail(StvStatus::InvalidArgument, e.to_string()))
            .ok()?;
        let problems = format.map(|f| info.problems_for(f)).unwrap_or_default();
        let mut v = serde_json::to_value(&info).ok()?;
        v["seconds"] = serde_json::json!(info.seconds());
        v["problems"] = serde_json::json!(problems);
        Some(v)
    })
}

/// Decode test: decodes `frames` frames of the clip on each of `streams`
/// threads, as BGRA (`keyed`, for fill + key outputs) or 10-bit 4:2:2.
/// Returns JSON (see `stv_media::bench::BenchResult`), or NULL on failure.
/// SLOW (seconds): call off the main thread.
///
/// # Safety
/// `path` must be a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_media_benchmark(
    path: *const c_char,
    streams: u32,
    frames: u32,
    keyed: bool,
) -> *mut c_char {
    json_call(|| {
        // SAFETY: forwarded caller contract.
        let path = unsafe { read_str(path, "path") }.ok()?;
        let pixel = if keyed {
            stv_engine::PixelFormat::Bgra8
        } else {
            stv_engine::PixelFormat::V210
        };
        let result = stv_media::bench::run(
            || stv_media::open(path, pixel),
            pixel,
            streams,
            u64::from(frames.max(1)),
        )
        .map_err(|e| fail(StvStatus::InvalidArgument, e.to_string()))
        .ok()?;
        serde_json::to_value(&result).ok()
    })
}

// ---------------------------------------------------------------------
// Outputs
// ---------------------------------------------------------------------

/// An output (opaque to C). Methods may be called from any thread.
pub struct StvOutput(std::sync::Mutex<stv_backend::Output>);

/// Runs `f` on the output, with null pointers, a poisoned lock and panics
/// reported as errors.
fn with_output<R>(
    output: *const StvOutput,
    f: impl FnOnce(&mut stv_backend::Output) -> Result<R, StvStatus>,
) -> Result<R, StvStatus> {
    if output.is_null() {
        return Err(fail(StvStatus::NullPointer, "output is null"));
    }
    // SAFETY: non-null pointers come from `stv_output_open_window` and
    // stay valid until `stv_output_close` (the caller's contract).
    let output = unsafe { &*output };
    catch_unwind(AssertUnwindSafe(|| {
        let mut o = output
            .0
            .lock()
            .map_err(|_| fail(StvStatus::InternalError, "output lock poisoned"))?;
        f(&mut o)
    }))
    .unwrap_or_else(|_| Err(fail(StvStatus::InternalError, "internal error (panic)")))
}

fn output_error(e: stv_backend::OutputError) -> StvStatus {
    fail(StvStatus::InvalidArgument, e.to_string())
}

fn status_of(r: Result<(), StvStatus>) -> StvStatus {
    r.err().unwrap_or(StvStatus::Ok)
}

/// Opens a window output (no card) in `format` ("1080p59.94"). `keyed`
/// decodes fill + key; `audio_channels` is 2 to 16. Returns NULL on
/// failure. Close with `stv_output_close`.
///
/// # Safety
/// `format` must be a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_output_open_window(
    format: *const c_char,
    keyed: bool,
    audio_channels: u16,
) -> *mut StvOutput {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: forwarded caller contract.
        let name = unsafe { read_str(format, "format") }.ok()?;
        let Some(format) = stv_engine::VideoFormat::from_name(name) else {
            fail(StvStatus::InvalidArgument, format!("unknown format {name}"));
            return None;
        };
        let mut config = stv_backend::OutputConfig::new(format);
        config.keyed = keyed;
        config.audio_channels = audio_channels.clamp(2, 16);
        let output = stv_backend::Output::open_window(config)
            .map_err(output_error)
            .ok()?;
        Some(Box::into_raw(Box::new(StvOutput(std::sync::Mutex::new(
            output,
        )))))
    }))
    .ok()
    .flatten()
    .unwrap_or_else(|| {
        fail(StvStatus::InternalError, "couldn't open the output");
        std::ptr::null_mut()
    })
}

/// Stops and frees an output. Null is ignored.
///
/// # Safety
/// `output` must be null or from `stv_output_open_window`, not yet closed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_output_close(output: *mut StvOutput) {
    if output.is_null() {
        return;
    }
    // SAFETY: guaranteed by the caller.
    let boxed = unsafe { Box::from_raw(output) };
    let _ = catch_unwind(AssertUnwindSafe(move || drop(boxed)));
}

/// Loads a media file on `player`. `at_end` is "stop", "hold" (the last
/// frame) or "loop". Returns the clip's properties as JSON, or NULL on
/// failure. SLOW (reads the clip's audio): call off the main thread.
///
/// # Safety
/// `output` from `stv_output_open_window`; `path` and `at_end` valid strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_output_load(
    output: *const StvOutput,
    player: u32,
    path: *const c_char,
    at_end: *const c_char,
) -> *mut c_char {
    json_call(|| {
        // SAFETY: forwarded caller contract.
        let path = unsafe { read_str(path, "path") }.ok()?;
        // SAFETY: forwarded caller contract.
        let end = match unsafe { read_str(at_end, "at_end") }.ok()? {
            "stop" => stv_engine::EndAction::Stop,
            "hold" => stv_engine::EndAction::HoldLastFrame,
            "loop" => stv_engine::EndAction::Loop,
            other => {
                fail(
                    StvStatus::InvalidArgument,
                    format!("unknown at_end {other}"),
                );
                return None;
            }
        };
        // The slow part (probing, reading audio, allocating frames) runs
        // without holding the output, so its picture keeps updating.
        let spec = with_output(output, |o| Ok(o.spec())).ok()?;
        let prepared = spec.prepare_file(path, end).map_err(output_error).ok()?;
        let info = prepared.info.clone()?;
        with_output(output, |o| {
            o.load_prepared(stv_engine::PlayerId(player), prepared)
                .map_err(output_error)
        })
        .ok()?;
        let mut v = serde_json::to_value(&info).ok()?;
        v["seconds"] = serde_json::json!(info.seconds());
        Some(v)
    })
}

/// Takes the clip off `player`.
///
/// # Safety
/// `output` from `stv_output_open_window`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_output_unload(output: *const StvOutput, player: u32) -> StvStatus {
    status_of(with_output(output, |o| {
        o.unload(stv_engine::PlayerId(player)).map_err(output_error)
    }))
}

/// Plays `player` from the top, fading in over `fade_in` frames (0 = cut).
///
/// # Safety
/// `output` from `stv_output_open_window`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_output_play(
    output: *const StvOutput,
    player: u32,
    fade_in: u32,
) -> StvStatus {
    status_of(with_output(output, |o| {
        o.play(stv_engine::PlayerId(player), fade_in)
            .map(|_| ())
            .map_err(output_error)
    }))
}

/// Freezes `player` on the frame it shows.
///
/// # Safety
/// `output` from `stv_output_open_window`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_output_hold(output: *const StvOutput, player: u32) -> StvStatus {
    status_of(with_output(output, |o| {
        o.hold(stv_engine::PlayerId(player)).map_err(output_error)
    }))
}

/// Continues a held player.
///
/// # Safety
/// `output` from `stv_output_open_window`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_output_resume(output: *const StvOutput, player: u32) -> StvStatus {
    status_of(with_output(output, |o| {
        o.resume(stv_engine::PlayerId(player))
            .map(|_| ())
            .map_err(output_error)
    }))
}

/// Cuts `player` off the output.
///
/// # Safety
/// `output` from `stv_output_open_window`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_output_stop(output: *const StvOutput, player: u32) -> StvStatus {
    status_of(with_output(output, |o| {
        o.stop(stv_engine::PlayerId(player)).map_err(output_error)
    }))
}

/// Fades `player` out over `frames`, then stops it.
///
/// # Safety
/// `output` from `stv_output_open_window`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_output_fade_out(
    output: *const StvOutput,
    player: u32,
    frames: u32,
) -> StvStatus {
    status_of(with_output(output, |o| {
        o.fade_out(stv_engine::PlayerId(player), frames)
            .map_err(output_error)
    }))
}

/// The output's status as JSON (frame, timecode, counters, audio peaks,
/// players). Free with `stv_string_free`.
///
/// # Safety
/// `output` from `stv_output_open_window`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_output_status(output: *const StvOutput) -> *mut c_char {
    json_call(|| {
        let status = with_output(output, |o| Ok(o.status())).ok()?;
        serde_json::to_value(&status).ok()
    })
}

/// Copies the newest picture, scaled to `width` × `height` BGRA (`width *
/// 4` bytes a row), into `dst` (`len` bytes). False if there is no picture
/// yet or `dst` is too small.
///
/// # Safety
/// `output` from `stv_output_open_window`; `dst` null or `len` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_output_preview(
    output: *const StvOutput,
    dst: *mut u8,
    len: usize,
    width: u32,
    height: u32,
) -> bool {
    if dst.is_null() {
        fail(StvStatus::NullPointer, "dst is null");
        return false;
    }
    // SAFETY: guaranteed by the caller.
    let dst = unsafe { std::slice::from_raw_parts_mut(dst, len) };
    with_output(output, |o| Ok(o.preview(dst, width, height))).unwrap_or(false)
}

// ---------------------------------------------------------------------
// Sessions: a show playing on its outputs (this Mac, render nodes)
// ---------------------------------------------------------------------

/// A session (opaque to C). Calls may come from any thread; slow ones
/// (marked SLOW) should be made off the main thread.
pub struct StvSession {
    session: std::sync::Mutex<stv_session::Session>,
    /// Where each output's preview comes from (previews must not wait for
    /// the session while it loads a clip).
    previews: std::sync::Mutex<Vec<stv_session::PreviewSource>>,
}

fn preview_sources(s: &stv_session::Session) -> Vec<stv_session::PreviewSource> {
    (0..s.show().outputs.len())
        .filter_map(|i| s.preview_source(i))
        .collect()
}

fn session_error(e: stv_session::SessionError) -> StvStatus {
    fail(StvStatus::InvalidArgument, e.to_string())
}

/// Runs `f` on the session, then refreshes the preview's output handle.
fn with_session<R>(
    session: *const StvSession,
    f: impl FnOnce(&mut stv_session::Session) -> Result<R, StvStatus>,
) -> Result<R, StvStatus> {
    if session.is_null() {
        return Err(fail(StvStatus::NullPointer, "session is null"));
    }
    // SAFETY: non-null pointers come from `stv_session_new` and stay
    // valid until `stv_session_free` (the caller's contract).
    let s = unsafe { &*session };
    catch_unwind(AssertUnwindSafe(|| {
        let mut guard = s.session.lock().unwrap_or_else(|e| e.into_inner());
        let result = f(&mut guard);
        let previews = preview_sources(&guard);
        drop(guard);
        *s.previews.lock().unwrap_or_else(|e| e.into_inner()) = previews;
        result
    }))
    .unwrap_or_else(|_| Err(fail(StvStatus::InternalError, "internal error (panic)")))
}

fn session_status<F>(session: *const StvSession, f: F) -> StvStatus
where
    F: FnOnce(&mut stv_session::Session) -> Result<(), stv_session::SessionError>,
{
    status_of(with_session(session, |s| f(s).map_err(session_error)))
}

fn parse_json<T: serde::de::DeserializeOwned>(json: &str, what: &str) -> Result<T, StvStatus> {
    serde_json::from_str(json).map_err(|e| fail(StvStatus::InvalidArgument, format!("{what}: {e}")))
}

fn format_named(name: &str) -> Result<stv_engine::VideoFormat, StvStatus> {
    stv_engine::VideoFormat::from_name(name)
        .ok_or_else(|| fail(StvStatus::InvalidArgument, format!("unknown format {name}")))
}

/// A new session with an empty show in `format` ("1080p59.94"), playing
/// to a window output on this Mac and looking for render nodes on the
/// network. NULL on failure. Free with `stv_session_free`.
///
/// # Safety
/// `format` must be a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_new(format: *const c_char) -> *mut StvSession {
    catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: forwarded caller contract.
        let name = unsafe { read_str(format, "format") }.ok()?;
        let format = format_named(name).ok()?;
        let media = std::sync::Arc::new(stv_session::FileMedia);
        let session = stv_session::Session::new_window(stv_session::Show::new(format), media)
            .map_err(session_error)
            .ok()?;
        let previews = preview_sources(&session);
        Some(Box::into_raw(Box::new(StvSession {
            session: std::sync::Mutex::new(session),
            previews: std::sync::Mutex::new(previews),
        })))
    }))
    .ok()
    .flatten()
    .unwrap_or_else(|| {
        fail(StvStatus::InternalError, "couldn't start the session");
        std::ptr::null_mut()
    })
}

/// Stops and frees a session. NULL is ignored.
///
/// # Safety
/// `session` must be null or from `stv_session_new`, not yet freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_free(session: *mut StvSession) {
    if session.is_null() {
        return;
    }
    // SAFETY: guaranteed by the caller.
    let boxed = unsafe { Box::from_raw(session) };
    let _ = catch_unwind(AssertUnwindSafe(move || drop(boxed)));
}

/// Replaces the show with an empty one in `format`.
///
/// # Safety
/// `session` from `stv_session_new`; `format` a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_new_show(
    session: *const StvSession,
    format: *const c_char,
) -> StvStatus {
    status_of(with_session(session, |s| {
        // SAFETY: forwarded caller contract.
        let format = format_named(unsafe { read_str(format, "format") }?)?;
        s.new_show(format).map_err(session_error)
    }))
}

/// Opens a show file.
///
/// # Safety
/// `session` from `stv_session_new`; `path` a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_open(
    session: *const StvSession,
    path: *const c_char,
) -> StvStatus {
    status_of(with_session(session, |s| {
        // SAFETY: forwarded caller contract.
        let path = unsafe { read_str(path, "path") }?;
        s.open_show(std::path::Path::new(path))
            .map_err(session_error)
    }))
}

/// Saves the show to `path`, or (NULL) where it was opened from.
///
/// # Safety
/// `session` from `stv_session_new`; `path` null or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_save(
    session: *const StvSession,
    path: *const c_char,
) -> StvStatus {
    status_of(with_session(session, |s| {
        let path = if path.is_null() {
            None
        } else {
            // SAFETY: forwarded caller contract.
            Some(std::path::Path::new(unsafe { read_str(path, "path") }?))
        };
        s.save_show(path).map_err(session_error)
    }))
}

/// The show document as JSON (see `stv_session::Show`).
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_show(session: *const StvSession) -> *mut c_char {
    json_call(|| {
        let show = with_session(session, |s| Ok(s.show().clone())).ok()?;
        serde_json::to_value(&show).ok()
    })
}

/// Puts a pad (JSON: slot, title, file, color, layer, at_end, fade_in,
/// fade_out) in its slot. Undoable.
///
/// # Safety
/// `session` from `stv_session_new`; `pad_json` a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_set_pad(
    session: *const StvSession,
    pad_json: *const c_char,
) -> StvStatus {
    status_of(with_session(session, |s| {
        // SAFETY: forwarded caller contract.
        let pad = parse_json(unsafe { read_str(pad_json, "pad") }?, "pad")?;
        s.set_pad(pad).map_err(session_error)
    }))
}

/// Empties a pad's slot. Undoable.
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_clear_pad(session: *const StvSession, slot: u32) -> StvStatus {
    session_status(session, |s| s.clear_pad(slot))
}

/// Replaces the rundown (JSON array of {slot, note}). Undoable.
///
/// # Safety
/// `session` from `stv_session_new`; `items_json` a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_set_rundown(
    session: *const StvSession,
    items_json: *const c_char,
) -> StvStatus {
    status_of(with_session(session, |s| {
        // SAFETY: forwarded caller contract.
        let items = parse_json(unsafe { read_str(items_json, "rundown") }?, "rundown")?;
        s.set_rundown(items).map_err(session_error)
    }))
}

/// Renames the show. Undoable.
///
/// # Safety
/// `session` from `stv_session_new`; `name` a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_set_name(
    session: *const StvSession,
    name: *const c_char,
) -> StvStatus {
    status_of(with_session(session, |s| {
        // SAFETY: forwarded caller contract.
        let name = unsafe { read_str(name, "name") }?;
        s.set_name(name).map_err(session_error)
    }))
}

/// Sets the banks (JSON array of names), pads per bank and grid columns.
/// Undoable.
///
/// # Safety
/// `session` from `stv_session_new`; `banks_json` a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_set_banks(
    session: *const StvSession,
    banks_json: *const c_char,
    slots: u32,
    columns: u32,
) -> StvStatus {
    status_of(with_session(session, |s| {
        // SAFETY: forwarded caller contract.
        let banks = parse_json(unsafe { read_str(banks_json, "banks") }?, "banks")?;
        s.set_banks(banks, slots, columns).map_err(session_error)
    }))
}

/// Sets the house format, fill + key and audio channels (2 to 16).
/// Reopens every output: everything stops. Undoable.
///
/// # Safety
/// `session` from `stv_session_new`; `format` a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_set_output_format(
    session: *const StvSession,
    format: *const c_char,
    keyed: bool,
    audio_channels: u16,
) -> StvStatus {
    status_of(with_session(session, |s| {
        // SAFETY: forwarded caller contract.
        let format = format_named(unsafe { read_str(format, "format") }?)?;
        s.set_output_format(format, keyed, audio_channels)
            .map_err(session_error)
    }))
}

/// Sets the show's outputs (JSON array of {name, node, channel}), nodes
/// added by address (JSON array of {name, address}) and the start delay
/// in frames. Undoable.
///
/// # Safety
/// `session` from `stv_session_new`; both JSON arguments valid strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_set_outputs(
    session: *const StvSession,
    outputs_json: *const c_char,
    nodes_json: *const c_char,
    start_delay: u32,
) -> StvStatus {
    status_of(with_session(session, |s| {
        // SAFETY: forwarded caller contract.
        let outputs = parse_json(unsafe { read_str(outputs_json, "outputs") }?, "outputs")?;
        // SAFETY: forwarded caller contract.
        let nodes = parse_json(unsafe { read_str(nodes_json, "nodes") }?, "nodes")?;
        s.set_outputs(outputs, nodes, start_delay)
            .map_err(session_error)
    }))
}

/// Adds media files (JSON array of paths) to the show's library. Undoable.
///
/// # Safety
/// `session` from `stv_session_new`; `files_json` a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_add_files(
    session: *const StvSession,
    files_json: *const c_char,
) -> StvStatus {
    status_of(with_session(session, |s| {
        // SAFETY: forwarded caller contract.
        let files: Vec<String> = parse_json(unsafe { read_str(files_json, "files") }?, "files")?;
        s.add_to_library(&files).map(|_| ()).map_err(session_error)
    }))
}

/// Takes a file out of the library (pads using it keep it). Undoable.
///
/// # Safety
/// `session` from `stv_session_new`; `file` a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_remove_file(
    session: *const StvSession,
    file: *const c_char,
) -> StvStatus {
    status_of(with_session(session, |s| {
        // SAFETY: forwarded caller contract.
        let file = unsafe { read_str(file, "file") }?;
        s.remove_from_library(file).map_err(session_error)
    }))
}

/// Undoes the last edit (status says what it was).
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_undo(session: *const StvSession) -> StvStatus {
    session_status(session, |s| s.undo().map(|_| ()))
}

/// Redoes the last undone edit.
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_redo(session: *const StvSession) -> StvStatus {
    session_status(session, |s| s.redo().map(|_| ()))
}

/// Fires a pad. SLOW if its clip isn't loaded yet.
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_fire(session: *const StvSession, slot: u32) -> StvStatus {
    session_status(session, |s| s.fire(slot).map(|_| ()))
}

/// Fires pads (a JSON array of slots) together: each starts on the same
/// instant on its own output, frame-locked across genlocked nodes. Pads
/// must be on different layers or outputs. SLOW when a clip isn't loaded.
///
/// # Safety
/// `session` from `stv_session_new`; `slots_json` a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_fire_many(
    session: *const StvSession,
    slots_json: *const c_char,
) -> StvStatus {
    status_of(with_session(session, |s| {
        // SAFETY: forwarded caller contract.
        let slots: Vec<u32> = parse_json(unsafe { read_str(slots_json, "slots") }?, "slots")?;
        s.fire_many(&slots).map(|_| ()).map_err(session_error)
    }))
}

/// Stops a pad (with its fade-out).
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_stop(session: *const StvSession, slot: u32) -> StvStatus {
    session_status(session, |s| s.stop(slot))
}

/// Holds a playing pad, or resumes a held one.
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_hold(session: *const StvSession, slot: u32) -> StvStatus {
    session_status(session, |s| s.toggle_hold(slot))
}

/// Stops a layer (0 background, 1 overlay) or everything (-1), fading
/// over `seconds`.
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_stop_all(
    session: *const StvSession,
    layer: i32,
    seconds: f64,
) -> StvStatus {
    let layer = match layer {
        0 => Some(stv_session::LayerDoc::Background),
        1 => Some(stv_session::LayerDoc::Overlay),
        _ => None,
    };
    session_status(session, |s| s.stop_all(layer, seconds))
}

/// Puts rundown line `index` on standby (-1: none) and loads its pad.
/// SLOW (loading).
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_set_standby(
    session: *const StvSession,
    index: i32,
) -> StvStatus {
    let index = usize::try_from(index).ok();
    session_status(session, |s| s.set_standby(index))
}

/// Fires the standby line and stands by the next. SLOW (loads the next).
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_go(session: *const StvSession) -> StvStatus {
    session_status(session, |s| s.go().map(|_| ()))
}

/// Status as JSON (show name, path, dirty, undo/redo labels, standby,
/// each output's link and status, pads that are loaded or playing, nodes).
/// Returns NULL with the error "busy" while the session is loading a
/// clip: keep the last one.
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_status(session: *const StvSession) -> *mut c_char {
    json_call(|| {
        if session.is_null() {
            fail(StvStatus::NullPointer, "session is null");
            return None;
        }
        // SAFETY: as in `with_session`.
        let s = unsafe { &*session };
        let mut guard = match s.session.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                fail(StvStatus::InvalidArgument, "busy");
                return None;
            }
        };
        serde_json::to_value(guard.status()).ok()
    })
}

/// Problems that would stop the show (missing files, clips that don't
/// fit the format, nodes that can't be reached), checked on each output's
/// node, as a JSON array. SLOW.
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_preflight(session: *const StvSession) -> *mut c_char {
    json_call(|| {
        let problems = with_session(session, |s| Ok(s.preflight())).ok()?;
        serde_json::to_value(problems).ok()
    })
}

/// The show's media files with their properties, as a JSON array. SLOW.
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_library(session: *const StvSession) -> *mut c_char {
    json_call(|| {
        let library = with_session(session, |s| Ok(s.library())).ok()?;
        serde_json::to_value(library).ok()
    })
}

/// The play log (newest last) as a JSON array.
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_log(session: *const StvSession) -> *mut c_char {
    json_call(|| {
        let entries = with_session(session, |s| Ok(s.log_entries().to_vec())).ok()?;
        serde_json::to_value(entries).ok()
    })
}

/// Forgets the play log shown in the app (files on disk stay).
///
/// # Safety
/// `session` from `stv_session_new`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_clear_log(session: *const StvSession) -> StvStatus {
    session_status(session, |s| {
        s.clear_log();
        Ok(())
    })
}

/// Folder for the daily play log files (NULL: don't write files).
///
/// # Safety
/// `session` from `stv_session_new`; `dir` null or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_set_log_dir(
    session: *const StvSession,
    dir: *const c_char,
) -> StvStatus {
    status_of(with_session(session, |s| {
        let dir = if dir.is_null() {
            None
        } else {
            // SAFETY: forwarded caller contract.
            Some(std::path::PathBuf::from(unsafe { read_str(dir, "dir") }?))
        };
        s.set_log_dir(dir);
        Ok(())
    }))
}

/// Copies output `output`'s newest picture, scaled to width × height
/// BGRA, into dst. Never waits for the session. False if there's none yet
/// (a render node's previews arrive a moment after they're first asked
/// for).
///
/// # Safety
/// `session` from `stv_session_new`; `dst` null or `len` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stv_session_preview(
    session: *const StvSession,
    output: u32,
    dst: *mut u8,
    len: usize,
    width: u32,
    height: u32,
) -> bool {
    if session.is_null() || dst.is_null() {
        fail(StvStatus::NullPointer, "session or dst is null");
        return false;
    }
    // SAFETY: guaranteed by the caller.
    let s = unsafe { &*session };
    // SAFETY: guaranteed by the caller.
    let dst = unsafe { std::slice::from_raw_parts_mut(dst, len) };
    catch_unwind(AssertUnwindSafe(|| {
        let source = s
            .previews
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(output as usize)
            .cloned();
        source.is_some_and(|(link, channel)| link.preview(channel, dst, width, height))
    }))
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_info_round_trip() {
        let mut info = std::mem::MaybeUninit::<StvBuildInfo>::uninit();
        // SAFETY: valid pointer to writable storage.
        assert_eq!(unsafe { stv_build_info(info.as_mut_ptr()) }, StvStatus::Ok);
        // SAFETY: initialised by the call above.
        let info = unsafe { info.assume_init() };
        // SAFETY: copy_str always NUL-terminates.
        let v = unsafe { CStr::from_ptr(info.version.as_ptr()) };
        assert_eq!(v.to_str().unwrap(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn null_out_is_reported() {
        // SAFETY: null is allowed.
        let status = unsafe { stv_build_info(std::ptr::null_mut()) };
        assert_eq!(status, StvStatus::NullPointer);
        let mut buf = [0 as c_char; 64];
        // SAFETY: buf is valid for 64 bytes.
        let n = unsafe { stv_last_error_message(buf.as_mut_ptr(), buf.len()) };
        assert_eq!(n, "out is null".len());
    }

    fn take(s: *mut c_char) -> Option<String> {
        if s.is_null() {
            return None;
        }
        // SAFETY: a string from this library.
        let out = unsafe { CStr::from_ptr(s) }.to_str().unwrap().to_string();
        // SAFETY: freed once.
        unsafe { stv_string_free(s) };
        Some(out)
    }

    #[test]
    fn formats_are_listed() {
        let json = take(stv_formats()).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 22);
        assert!(json.contains("1080i59.94"));
    }

    #[test]
    fn probe_reports_errors() {
        // SAFETY: valid strings.
        let r = unsafe { stv_media_probe(c"/no/such/clip.mov".as_ptr(), std::ptr::null()) };
        assert!(take(r).is_none());
        let mut buf = [0 as c_char; 128];
        // SAFETY: buf is valid.
        assert!(unsafe { stv_last_error_message(buf.as_mut_ptr(), buf.len()) } > 0);
        // SAFETY: null path is allowed and reported.
        assert!(take(unsafe { stv_media_probe(std::ptr::null(), std::ptr::null()) }).is_none());
    }

    #[test]
    fn output_calls_tolerate_null() {
        let null = std::ptr::null();
        // SAFETY: null is allowed.
        let status = unsafe { stv_output_play(null, 0, 0) };
        assert_eq!(status, StvStatus::NullPointer);
        // SAFETY: null is allowed.
        let preview = unsafe { stv_output_preview(null, std::ptr::null_mut(), 0, 1, 1) };
        assert!(!preview);
        // SAFETY: null is allowed.
        unsafe { stv_output_close(std::ptr::null_mut()) };
    }

    #[test]
    fn window_output_runs() {
        let format = CString::new("720p50").unwrap();
        // SAFETY: valid string.
        let out = unsafe { stv_output_open_window(format.as_ptr(), true, 2) };
        assert!(!out.is_null());
        std::thread::sleep(std::time::Duration::from_millis(100));
        let mut buf = vec![0u8; 64 * 36 * 4];
        // SAFETY: valid output and buffer.
        let shown = unsafe { stv_output_preview(out, buf.as_mut_ptr(), buf.len(), 64, 36) };
        assert!(shown);
        // SAFETY: valid output.
        let status = take(unsafe { stv_output_status(out) }).unwrap();
        let v: serde_json::Value = serde_json::from_str(&status).unwrap();
        assert!(v["rendered"].as_u64().unwrap() > 0);
        assert_eq!(v["format"], "720p50");
        // Nothing loaded.
        // SAFETY: valid output.
        let played = unsafe { stv_output_play(out, 0, 0) };
        assert_eq!(played, StvStatus::InvalidArgument);
        // SAFETY: valid output, closed once.
        unsafe { stv_output_close(out) };
    }

    #[test]
    fn session_round_trip() {
        let format = CString::new("720p50").unwrap();
        // SAFETY: valid string.
        let s = unsafe { stv_session_new(format.as_ptr()) };
        assert!(!s.is_null());
        let pad = CString::new(r#"{"slot":0,"file":"/no/such.mov","title":"Intro"}"#).unwrap();
        // SAFETY: valid session and string.
        let set = unsafe { stv_session_set_pad(s, pad.as_ptr()) };
        assert_eq!(set, StvStatus::Ok);
        // SAFETY: valid session.
        let show = take(unsafe { stv_session_show(s) }).unwrap();
        assert!(show.contains("Intro"));
        // The file doesn't exist: firing fails with a message.
        // SAFETY: valid session.
        let fired = unsafe { stv_session_fire(s, 0) };
        assert_eq!(fired, StvStatus::InvalidArgument);
        // SAFETY: valid session.
        let problems = take(unsafe { stv_session_preflight(s) }).unwrap();
        assert!(problems.contains("\"slot\":0"));
        // SAFETY: valid session.
        let status = take(unsafe { stv_session_status(s) }).unwrap();
        assert!(status.contains("\"undo\":\"Add Pad\""));
        // SAFETY: valid session.
        assert_eq!(unsafe { stv_session_undo(s) }, StvStatus::Ok);
        let bad = CString::new("not json").unwrap();
        // SAFETY: valid session and string.
        let refused = unsafe { stv_session_set_rundown(s, bad.as_ptr()) };
        assert_eq!(refused, StvStatus::InvalidArgument);
        std::thread::sleep(std::time::Duration::from_millis(60));
        let mut buf = vec![0u8; 16 * 9 * 4];
        // SAFETY: valid session and buffer.
        let shown = unsafe { stv_session_preview(s, 0, buf.as_mut_ptr(), buf.len(), 16, 9) };
        assert!(shown);
        // SAFETY: valid session, freed once.
        unsafe { stv_session_free(s) };
        // SAFETY: null is allowed.
        let went = unsafe { stv_session_go(std::ptr::null()) };
        assert_eq!(went, StvStatus::NullPointer);
    }

    #[test]
    fn copy_str_truncates_on_char_boundary() {
        let mut buf = [0 as c_char; 4];
        assert!(!copy_str("aé€", &mut buf)); // 1 + 2 + 3 bytes
        assert_eq!(buf[3], 0);
    }
}
