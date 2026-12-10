/* Independently written Euclidean algorithm and the same fixed input set. */
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
static int64_t gcd(int64_t a, int64_t b) {
    while (b != 0) { int64_t remainder = a % b; a = b; b = remainder; }
    return a;
}
int main(void) {
    int64_t sum = 0;
    for (int64_t i = 1; i <= 1000; ++i) sum += gcd(i, 12345);
    return printf("%" PRId64 "\n", sum) < 0 ? 1 : 0;
}
