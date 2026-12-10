/* Independently written C port of khan/modpow-sum.kh. */
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
static int64_t modpow(int64_t base) {
    int64_t result = 1, b = base, e = 65537;
    while (e != 0) {
        if (e % 2 == 1) result = result * b % 1000003;
        b = b * b % 1000003;
        e /= 2;
    }
    return result;
}
int main(void) {
    int64_t sum = 0;
    for (int64_t i = 1; i <= 1000000; ++i) sum += modpow(i);
    return printf("%" PRId64 "\n", sum) < 0 ? 1 : 0;
}
