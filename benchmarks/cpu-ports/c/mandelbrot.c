/* Independently written C port of khan/mandelbrot.kh. Operation order is explicit; the harness pins the
   compiler flags (no fast-math, x86-64 baseline without fused multiply-add). */
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
static int64_t iterations(double cx, double cy) {
    double x = 0.0, y = 0.0;
    int64_t k = 0;
    while (k < 150 && x * x + y * y <= 4.0) {
        double nx = x * x - y * y + cx;
        double ny = 2.0 * x * y + cy;
        x = nx; y = ny; ++k;
    }
    return k;
}
int main(void) {
    int64_t total = 0;
    for (int64_t py = 0; py < 320; ++py)
        for (int64_t px = 0; px < 320; ++px)
            total += iterations((double)px / 128.0 - 2.0, (double)py / 128.0 - 1.25);
    return printf("%" PRId64 "\n", total) < 0 ? 1 : 0;
}
