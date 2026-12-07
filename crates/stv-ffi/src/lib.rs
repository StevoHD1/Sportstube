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
    fn copy_str_truncates_on_char_boundary() {
        let mut buf = [0 as c_char; 4];
        assert!(!copy_str("aé€", &mut buf)); // 1 + 2 + 3 bytes
        assert_eq!(buf[3], 0);
    }
}
