/* Linked ONLY into AddressSanitizer evidence builds with -Wl,--wrap=setrlimit.
 * host.c bounds RLIMIT_AS to 512 MiB, which AddressSanitizer's shadow
 * reservation cannot coexist with. This wrapper skips that single resource
 * and forwards every other limit (CPU, core, stack) unchanged. Production
 * builds (build.py) never link it, so the shipped host keeps all limits. */
#define _GNU_SOURCE
#include <sys/resource.h>

int __real_setrlimit(int, const struct rlimit *);
int __wrap_setrlimit(int resource, const struct rlimit *limit) {
    if (resource == RLIMIT_AS) return 0;
    return __real_setrlimit(resource, limit);
}
