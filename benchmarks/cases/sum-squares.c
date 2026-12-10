/* Independently written equivalent loop; all values fit in int64_t. */
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
int main(void) {
    int64_t sum = 0;
    for (int64_t i = 1; i <= 30000; ++i) sum += i * i;
    return printf("%" PRId64 "\n", sum) < 0 ? 1 : 0;
}
