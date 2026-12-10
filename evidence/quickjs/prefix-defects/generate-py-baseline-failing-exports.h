/* Khan experimental C ABI: c-scalar-out-0. Not a qualified/stable ABI.
 * bool wire representation is uint32_t; see import/export contracts.
 */
#include <stdint.h>
#include <limits.h>
#include <float.h>
#ifdef __cplusplus
static_assert(CHAR_BIT == 8 && sizeof(float) == 4 && sizeof(double) == 8, "unsupported Khan C scalar layout");
static_assert(FLT_RADIX == 2 && FLT_MANT_DIG == 24 && FLT_MAX_EXP == 128 && DBL_MANT_DIG == 53 && DBL_MAX_EXP == 1024, "unsupported Khan floating format");
#else
_Static_assert(CHAR_BIT == 8 && sizeof(float) == 4 && sizeof(double) == 8, "unsupported Khan C scalar layout");
_Static_assert(FLT_RADIX == 2 && FLT_MANT_DIG == 24 && FLT_MAX_EXP == 128 && DBL_MANT_DIG == 53 && DBL_MAX_EXP == 1024, "unsupported Khan floating format");
#endif
#ifndef KHAN_C_ABI_CONTRACT
#define KHAN_C_ABI_CONTRACT 1
#elif KHAN_C_ABI_CONTRACT != 1
#error "conflicting Khan C ABI contract versions"
#endif
#ifdef __cplusplus
extern "C" {
#endif
/* Khan exports: bool results are 0/1; failures terminate the process.
 * Multiple outputs require distinct valid aligned writable typed storage.
 * Null output pointers fail before the Khan function executes.
 * Copy records cross by value under the System V x86-64 C ABI.
 * Array inputs are copied for the call and never retained; array outputs are
 * copied into caller storage of the stated capacity (R109 if too small). */
#ifndef KHAN_C_SYMBOL_api_both
#define KHAN_C_SYMBOL_api_both 0xeac55b5633713c35ULL
#elif KHAN_C_SYMBOL_api_both != 0xeac55b5633713c35ULL
#error "conflicting generated interface for api_both"
#endif
uint32_t api_both(uint32_t k_arg0, uint32_t k_arg1);
#ifndef KHAN_C_SYMBOL_api_divide
#define KHAN_C_SYMBOL_api_divide 0x2bcc5b49e0c6af35ULL
#elif KHAN_C_SYMBOL_api_divide != 0x2bcc5b49e0c6af35ULL
#error "conflicting generated interface for api_divide"
#endif
int64_t api_divide(int64_t k_arg0, int64_t k_arg1);
#ifndef KHAN_C_SYMBOL_api_idle
#define KHAN_C_SYMBOL_api_idle 0x3d5c6f16678a3ea5ULL
#elif KHAN_C_SYMBOL_api_idle != 0x3d5c6f16678a3ea5ULL
#error "conflicting generated interface for api_idle"
#endif
void api_idle(void);
#ifndef KHAN_C_SYMBOL_api_mix
#define KHAN_C_SYMBOL_api_mix 0x407f970e079b4968ULL
#elif KHAN_C_SYMBOL_api_mix != 0x407f970e079b4968ULL
#error "conflicting generated interface for api_mix"
#endif
void api_mix(int32_t k_arg0, int64_t k_arg1, float k_arg2, double k_arg3, int32_t *k_out0, int64_t *k_out1, float *k_out2, double *k_out3, uint32_t *k_out4);
#ifndef KHAN_C_SYMBOL_api_spin
#define KHAN_C_SYMBOL_api_spin 0xc48fef483ac2ee69ULL
#elif KHAN_C_SYMBOL_api_spin != 0xc48fef483ac2ee69ULL
#error "conflicting generated interface for api_spin"
#endif
int64_t api_spin(void);
#ifndef KHAN_C_SYMBOL_api_square
#define KHAN_C_SYMBOL_api_square 0xcd53ba0ca12465f1ULL
#elif KHAN_C_SYMBOL_api_square != 0xcd53ba0ca12465f1ULL
#error "conflicting generated interface for api_square"
#endif
int64_t api_square(int64_t k_arg0);
#ifdef __cplusplus
}
#endif
/* Khan experimental C ABI: c-scalar-out-0. Not a qualified/stable ABI.
 * bool wire representation is uint32_t; see import/export contracts.
 */
#include <stdint.h>
#include <limits.h>
#include <float.h>
#ifdef __cplusplus
static_assert(CHAR_BIT == 8 && sizeof(float) == 4 && sizeof(double) == 8, "unsupported Khan C scalar layout");
static_assert(FLT_RADIX == 2 && FLT_MANT_DIG == 24 && FLT_MAX_EXP == 128 && DBL_MANT_DIG == 53 && DBL_MAX_EXP == 1024, "unsupported Khan floating format");
#else
_Static_assert(CHAR_BIT == 8 && sizeof(float) == 4 && sizeof(double) == 8, "unsupported Khan C scalar layout");
_Static_assert(FLT_RADIX == 2 && FLT_MANT_DIG == 24 && FLT_MAX_EXP == 128 && DBL_MANT_DIG == 53 && DBL_MAX_EXP == 1024, "unsupported Khan floating format");
#endif
#ifndef KHAN_C_ABI_CONTRACT
#define KHAN_C_ABI_CONTRACT 1
#elif KHAN_C_ABI_CONTRACT != 1
#error "conflicting Khan C ABI contract versions"
#endif
#ifdef __cplusplus
extern "C" {
#endif
/* Unsafe imports: the linked implementation must obey these prototypes. */
#ifdef __cplusplus
}
#endif
