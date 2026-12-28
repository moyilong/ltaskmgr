#include "ltaskmgr.h"
#include <stdio.h>

int main(void) {
    ltaskmgr_monitor *monitor = NULL;
    char *error = NULL;
    if (ltaskmgr_abi_version() != 1) return 1;
    if (ltaskmgr_create(500, &monitor, &error) != LTASKMGR_OK) {
        fprintf(stderr, "%s\n", error ? error : "create failed");
        ltaskmgr_string_free(error);
        return 1;
    }
    for (int i = 0; i < 2; ++i) {
        char *json = NULL;
        if (ltaskmgr_sample_json(monitor, &json, &error) != LTASKMGR_OK) {
            fprintf(stderr, "%s\n", error ? error : "sample failed");
            ltaskmgr_string_free(error);
            ltaskmgr_destroy(monitor);
            return 1;
        }
        puts(json);
        ltaskmgr_string_free(json);
    }
    ltaskmgr_destroy(monitor);
    return 0;
}
