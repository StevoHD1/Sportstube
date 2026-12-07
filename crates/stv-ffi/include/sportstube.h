/*
 * SportsTube core C API.
 *
 * Keep in sync with crates/stv-ffi/src/lib.rs.
 *
 * Conventions:
 *  - Functions returning StvStatus report failures there; the reason is
 *    available from stv_last_error_message() on the same thread.
 *  - All functions tolerate NULL pointers (STV_STATUS_NULL_POINTER).
 *  - Returned strings must be freed with stv_string_free().
 *  - Strings are NUL-terminated UTF-8.
 */
#ifndef SPORTSTUBE_H
#define SPORTSTUBE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef enum StvStatus {
    STV_STATUS_OK = 0,
    STV_STATUS_NULL_POINTER = 1,
    STV_STATUS_INVALID_ARGUMENT = 2,
    STV_STATUS_INTERNAL_ERROR = 3,
    STV_STATUS_TRUNCATED = 4,
} StvStatus;

#define STV_VERSION_LEN 32

typedef struct StvBuildInfo {
    char version[STV_VERSION_LEN];
    bool decklink; /* DeckLink SDI output is compiled in */
} StvBuildInfo;

/* ---- General ---------------------------------------------------------- */

const char *stv_version(void);

/* Copies the last error message on this thread into buf (NUL-terminated
 * when len > 0). Returns the full message length, excluding the NUL. */
size_t stv_last_error_message(char *buf, size_t len);

/* Frees a string returned by this library. */
void stv_string_free(char *s);

/* True if this header's struct layouts match the library's. Call at
 * startup: stv_abi_check(sizeof(StvBuildInfo)). */
bool stv_abi_check(size_t build_info_size);

/* What this build can do. */
StvStatus stv_build_info(StvBuildInfo *out);

/* ---- Formats and media -------------------------------------------------- */

/* The output video formats, as a JSON array of
 * {name, width, height, interlaced, rate}. Free with stv_string_free(). */
char *stv_formats(void);

/* A clip's properties as JSON (codec, size, frame_rate, frames, alpha,
 * audio...). If format names an output format ("1080p59.94"), "problems"
 * lists why the clip can't play on it as it is. NULL on failure (see
 * stv_last_error_message). SLOW: call off the main thread. */
char *stv_media_probe(const char *path, const char *format /* nullable */);

/* Decode test: decodes `frames` frames on each of `streams` threads, as
 * BGRA (keyed) or 10-bit 4:2:2. Returns JSON with total_fps, real_time,
 * estimated_real_time_streams...; NULL on failure. SLOW (seconds): call off
 * the main thread. */
char *stv_media_benchmark(const char *path, uint32_t streams, uint32_t frames, bool keyed);

#ifdef __cplusplus
}
#endif

#endif /* SPORTSTUBE_H */
