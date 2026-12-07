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
#[allow(dead_code)] // used once JSON-returning functions exist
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

    #[test]
    fn copy_str_truncates_on_char_boundary() {
        let mut buf = [0 as c_char; 4];
        assert!(!copy_str("aé€", &mut buf)); // 1 + 2 + 3 bytes
        assert_eq!(buf[3], 0);
    }
}
