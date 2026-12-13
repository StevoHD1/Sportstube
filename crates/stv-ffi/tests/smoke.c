/* Compiles against the public header and links the static library, so CI
 * catches drift between the header and the Rust exports. */
#include <stdio.h>
#include <string.h>
#include "sportstube.h"

#define CHECK(cond)                                                     \
    do {                                                                \
        if (!(cond)) {                                                  \
            char msg[256];                                              \
            stv_last_error_message(msg, sizeof msg);                    \
            fprintf(stderr, "smoke test failed: %s (line %d): %s\n",    \
                    #cond, __LINE__, msg);                              \
            return 1;                                                   \
        }                                                               \
    } while (0)

int main(void) {
    printf("sportstube core %s\n", stv_version());
    CHECK(stv_abi_check(sizeof(StvBuildInfo)));

    StvBuildInfo info;
    CHECK(stv_build_info(&info) == STV_STATUS_OK);
    CHECK(strcmp(info.version, stv_version()) == 0);
    printf("decklink: %s\n", info.decklink ? "yes" : "no");

    CHECK(stv_build_info(NULL) == STV_STATUS_NULL_POINTER);
    char msg[64];
    CHECK(stv_last_error_message(msg, sizeof msg) > 0);
    stv_string_free(NULL);

    char *formats = stv_formats();
    CHECK(formats != NULL && strstr(formats, "2160p59.94") != NULL);
    stv_string_free(formats);
    CHECK(stv_media_probe("/no/such/clip.mov", "1080p50") == NULL);
    CHECK(stv_last_error_message(NULL, 0) > 0);
    CHECK(stv_media_probe(NULL, NULL) == NULL);

    StvOutput *out = stv_output_open_window("720p50", true, 2);
    CHECK(out != NULL);
    CHECK(stv_output_open_window("720p49", false, 2) == NULL);
    CHECK(stv_output_load(out, 0, "/no/such/clip.mov", "stop") == NULL);
    CHECK(stv_output_play(out, 0, 0) == STV_STATUS_INVALID_ARGUMENT);
    CHECK(stv_output_hold(NULL, 0) == STV_STATUS_NULL_POINTER);
    char *status = stv_output_status(out);
    CHECK(status != NULL && strstr(status, "\"timecode\"") != NULL);
    stv_string_free(status);
    static uint8_t preview[32 * 18 * 4];
    (void)stv_output_preview(out, preview, sizeof preview, 32, 18);
    CHECK(!stv_output_preview(out, NULL, 0, 32, 18));
    stv_output_close(out);
    stv_output_close(NULL);

    StvSession *session = stv_session_new("720p50");
    CHECK(session != NULL);
    CHECK(stv_session_set_pad(session, "{\"slot\":0,\"file\":\"/no/clip.mov\"}") == STV_STATUS_OK);
    CHECK(stv_session_fire(session, 0) == STV_STATUS_INVALID_ARGUMENT);
    CHECK(stv_session_fire_many(session, "[0]") == STV_STATUS_INVALID_ARGUMENT);
    CHECK(stv_session_fire_many(session, "not json") == STV_STATUS_INVALID_ARGUMENT);
    CHECK(stv_session_fire_many(NULL, "[0]") == STV_STATUS_NULL_POINTER);
    CHECK(stv_session_set_rundown(session, "[{\"slot\":0}]") == STV_STATUS_OK);
    CHECK(stv_session_set_standby(session, -1) == STV_STATUS_OK);
    CHECK(stv_session_go(session) == STV_STATUS_INVALID_ARGUMENT);
    CHECK(stv_session_undo(session) == STV_STATUS_OK);
    char *show = stv_session_show(session);
    CHECK(show != NULL && strstr(show, "sportstube-show") != NULL);
    stv_string_free(show);
    char *problems = stv_session_preflight(session);
    CHECK(problems != NULL);
    stv_string_free(problems);
    CHECK(stv_session_stop_all(session, -1, 0.5) == STV_STATUS_OK);
    CHECK(stv_session_save(session, NULL) == STV_STATUS_INVALID_ARGUMENT);
    CHECK(stv_session_set_outputs(session,
        "[{\"name\":\"Program\",\"node\":\"This Mac\",\"channel\":0},"
        "{\"name\":\"Ribbon\",\"node\":\"This Mac\",\"channel\":1}]",
        "[]", 6) == STV_STATUS_OK);
    CHECK(stv_session_set_outputs(session, "[]", "[]", 6) == STV_STATUS_INVALID_ARGUMENT);
    (void)stv_session_preview(session, 1, preview, sizeof preview, 32, 18);
    CHECK(!stv_session_preview(session, 9, preview, sizeof preview, 32, 18));
    stv_session_free(session);
    stv_session_free(NULL);

    printf("ok\n");
    return 0;
}
