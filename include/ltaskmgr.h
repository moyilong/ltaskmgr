#ifndef LTASKMGR_H
#define LTASKMGR_H
#include <stdint.h>

#if defined(_WIN32)
#define LTASKMGR_API __declspec(dllimport)
#define LTASKMGR_CALL __cdecl
#else
#define LTASKMGR_API
#define LTASKMGR_CALL
#endif

#ifdef __cplusplus
extern "C" {
#endif

typedef struct ltaskmgr_monitor ltaskmgr_monitor;
enum ltaskmgr_status {
    LTASKMGR_OK = 0,
    LTASKMGR_INVALID_ARGUMENT = 1,
    LTASKMGR_COLLECTION_ERROR = 2,
    LTASKMGR_INTERNAL_ERROR = 3
};

LTASKMGR_API uint32_t LTASKMGR_CALL ltaskmgr_abi_version(void);

/* interval_ms: 500, 1000, 2000 or 5000.
 * out is required; error is optional. Output storage must be distinct.
 * Outputs are initialized to NULL; success returns a monitor in *out.
 * On failure, *error contains an allocated UTF-8 error message if requested.
 * Use each monitor only on its creating thread. Calls must not overlap.
 */
LTASKMGR_API int32_t LTASKMGR_CALL ltaskmgr_create(
    uint32_t interval_ms, ltaskmgr_monitor **out, char **error);

/* Waits until the next interval, then collects a fresh sample.
 * Returns a NUL-terminated UTF-8 JSON object without a trailing newline.
 * out_json is required; error is optional; their storage must be distinct.
 * On failure *out_json is NULL. SMART is asynchronous; inspect smart.loading.
 * Returned strings remain valid independently of subsequent samples or destroy.
 */
LTASKMGR_API int32_t LTASKMGR_CALL ltaskmgr_sample_json(
    ltaskmgr_monitor *monitor, char **out_json, char **error);

/* Free every returned JSON/error string exactly once with this function.
 * Do not modify returned strings or use free(). NULL is accepted.
 */
LTASKMGR_API void LTASKMGR_CALL ltaskmgr_string_free(char *text);

/* Destroy once, with no call in progress. NULL is accepted.
 * Unload the library only after all monitors and strings have been released.
 */
LTASKMGR_API void LTASKMGR_CALL ltaskmgr_destroy(ltaskmgr_monitor *monitor);

#ifdef __cplusplus
}
#endif
#endif
