/* Source-only, dedicated-process QuickJS/Khan embedding. */
#ifndef KHAN_QUICKJS_HOST_H
#define KHAN_QUICKJS_HOST_H
#include <stddef.h>
#include <stdint.h>
typedef struct KQHost KQHost;
typedef struct {
    size_t heap_bytes, stack_bytes, source_bytes, result_bytes;
    uint32_t callbacks, jobs, resource_elements, resource_label_bytes;
    uint32_t evaluation_ms, callback_ms;
} KQLimits;
KQLimits kq_default_limits(void);
/* Process-wide watchdog and rlimits: call only in a dedicated host process.
 * The API is single-threaded, except kq_cancel. No engine values escape. */
KQHost *kq_create(KQLimits limits, int install_bridge);
/* Bytecode version this host is pinned to. kq_create returns NULL when the
 * linked engine serializes a different version. */
int kq_pinned_bc_version(void);
/* UTF-8 JavaScript source only. No bytecode deserialization API exists.
 * Drain bounded jobs; return copied UTF-8 result or diagnostic.
 * Native Khan traps and watchdog expiry terminate the dedicated process. */
int kq_eval_source(KQHost *, const char *, size_t, char **, size_t *);
void kq_cancel(KQHost *);
void kq_result_free(char *);
/* Cancels jobs, releases all host-owned resources, destroys context/runtime.
 * No JavaScript finalizer runs. Pass NULL safely; free each host once. */
void kq_destroy(KQHost *);
#endif
