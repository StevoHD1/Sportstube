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

/* ---- Outputs ------------------------------------------------------------ */

/* An output: its engine, players and clock. Calls may come from any
 * thread. */
typedef struct StvOutput StvOutput;

/* Opens a window output (no card; the app shows its picture) in `format`
 * ("1080p59.94"). `keyed` decodes fill + key; `audio_channels` is 2 to 16.
 * NULL on failure. */
StvOutput *stv_output_open_window(const char *format, bool keyed, uint16_t audio_channels);

/* Stops and frees an output. NULL is ignored. */
void stv_output_close(StvOutput *output);

/* Loads a media file on `player` (0 to 3). `at_end` is "stop", "hold" or
 * "loop". Returns the clip's properties as JSON, NULL on failure. SLOW:
 * call off the main thread. */
char *stv_output_load(const StvOutput *output, uint32_t player, const char *path, const char *at_end);

StvStatus stv_output_unload(const StvOutput *output, uint32_t player);

/* Plays `player` from the top a few frames from now, fading in over
 * `fade_in` frames (0 = cut). */
StvStatus stv_output_play(const StvOutput *output, uint32_t player, uint32_t fade_in);

/* Freezes `player` on the frame it shows; resume continues after it. */
StvStatus stv_output_hold(const StvOutput *output, uint32_t player);
StvStatus stv_output_resume(const StvOutput *output, uint32_t player);

/* Cuts `player` off the output. */
StvStatus stv_output_stop(const StvOutput *output, uint32_t player);

/* Fades `player` out over `frames`, then stops it. */
StvStatus stv_output_fade_out(const StvOutput *output, uint32_t player, uint32_t frames);

/* Status as JSON: format, frame, timecode, counters (rendered, skipped,
 * repeated, empty, decoded, decode_errors, last_error), peaks of channels
 * 1 and 2, and players (clip, state, position, length). */
char *stv_output_status(const StvOutput *output);

/* Copies the newest picture, scaled to width x height BGRA (width * 4
 * bytes a row), into dst (len bytes). False if none yet or dst is too
 * small. */
bool stv_output_preview(const StvOutput *output, uint8_t *dst, size_t len, uint32_t width, uint32_t height);

/* ---- Sessions: a show playing on its outputs ----------------------------
 * Outputs are channels of nodes: "This Mac" (window outputs in this
 * process) or Macs running stv-node, found on the network or added by
 * address. Edits are undoable. JSON shapes follow the show file
 * (snake_case keys). Calls marked SLOW may load or probe clips, or wait
 * for a node: call them off the main thread. */

typedef struct StvSession StvSession;

/* A new session with an empty show in `format`, on a window output of this
 * Mac, browsing the network for nodes. NULL on failure. */
StvSession *stv_session_new(const char *format);
void stv_session_free(StvSession *session);

StvStatus stv_session_new_show(const StvSession *session, const char *format);
StvStatus stv_session_open(const StvSession *session, const char *path);
/* Saves to `path`, or (NULL) where it was opened from. */
StvStatus stv_session_save(const StvSession *session, const char *path);
/* The show document as JSON. */
char *stv_session_show(const StvSession *session);

/* Edits. `pad_json`: {slot, title, file, color, layer ("background" |
 * "overlay"), at_end ("stop" | "hold" | "loop"), fade_in, fade_out,
 * output (an output's name; "" for the first)}.
 * `items_json`: [{slot, also: [slots fired with it], note}]. `banks_json` and `files_json`: arrays of
 * strings. */
StvStatus stv_session_set_pad(const StvSession *session, const char *pad_json);
StvStatus stv_session_clear_pad(const StvSession *session, uint32_t slot);
StvStatus stv_session_set_rundown(const StvSession *session, const char *items_json);
StvStatus stv_session_set_name(const StvSession *session, const char *name);
StvStatus stv_session_set_banks(const StvSession *session, const char *banks_json, uint32_t slots, uint32_t columns);
/* Reopens every output: everything stops. */
StvStatus stv_session_set_output_format(const StvSession *session, const char *format, bool keyed, uint16_t audio_channels);
/* `outputs_json`: [{name, node, channel}]; `nodes_json`: [{name, address}]
 * (nodes added by address); `start_delay`: frames from firing to air. */
StvStatus stv_session_set_outputs(const StvSession *session, const char *outputs_json, const char *nodes_json, uint32_t start_delay);
StvStatus stv_session_add_files(const StvSession *session, const char *files_json);
StvStatus stv_session_remove_file(const StvSession *session, const char *file);
StvStatus stv_session_undo(const StvSession *session);
StvStatus stv_session_redo(const StvSession *session);

/* Playing. Fire is SLOW when the pad's clip isn't loaded yet. */
StvStatus stv_session_fire(const StvSession *session, uint32_t slot);
/* Fires pads (`slots_json`: [slot, …]) together, on the same frame on
 * every output (frame-locked across genlocked nodes). SLOW. */
StvStatus stv_session_fire_many(const StvSession *session, const char *slots_json);
StvStatus stv_session_stop(const StvSession *session, uint32_t slot);
/* Holds a playing pad, or resumes a held one. */
StvStatus stv_session_hold(const StvSession *session, uint32_t slot);
/* `layer`: 0 background, 1 overlay, -1 everything. */
StvStatus stv_session_stop_all(const StvSession *session, int32_t layer, double seconds);
/* Rundown: standby line `index` (-1: none) and GO (fires the line's pads
 * together). Both SLOW (loading). */
StvStatus stv_session_set_standby(const StvSession *session, int32_t index);
StvStatus stv_session_go(const StvSession *session);

/* Status JSON (name, path, dirty, undo, redo, standby, outputs [{name,
 * node, channel, link, status, error}], pads, nodes, log_error). NULL with
 * the error "busy" while the session is loading: keep showing the last
 * one. */
char *stv_session_status(const StvSession *session);
/* JSON arrays. SLOW (probing). */
char *stv_session_preflight(const StvSession *session);
char *stv_session_library(const StvSession *session);
/* The play log, newest last. */
char *stv_session_log(const StvSession *session);
StvStatus stv_session_clear_log(const StvSession *session);
/* Folder for daily play log files (NULL: none). */
StvStatus stv_session_set_log_dir(const StvSession *session, const char *dir);
/* Output `output`'s picture, as stv_output_preview. Never waits; a
 * node's pictures arrive a moment after they're first asked for. */
bool stv_session_preview(const StvSession *session, uint32_t output, uint8_t *dst, size_t len, uint32_t width, uint32_t height);

#ifdef __cplusplus
}
#endif

#endif /* SPORTSTUBE_H */
