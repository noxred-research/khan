/* Boundary stress for the shipped host API (host.h only; no engine internals
 * except genuine bytecode controls). Each case prints one JSON object:
 * {"group","case","expected","observed","pass"}. Run one group per process:
 *   stress strings|arrays|async|disposal|handles|bytecode|limits|pin|bytecode-file FILE
 * Allocation counters interpose malloc/free (glibc) unless KQ_NO_ALLOC_COUNT
 * is defined (sanitizer builds rely on ASAN/LSan instead). Exit status is 0
 * when every case passed, 1 when any case differed, 2 on misuse.
 */
#define _GNU_SOURCE
#include "host.h"
#include "quickjs.h"
#include <inttypes.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#ifndef KQ_NO_ALLOC_COUNT
#include <malloc.h>
extern void *__libc_malloc(size_t);
extern void *__libc_calloc(size_t, size_t);
extern void *__libc_realloc(void *, size_t);
extern void *__libc_memalign(size_t, size_t);
extern void __libc_free(void *);
static atomic_long live_blocks;
static atomic_llong live_bytes;
static void account(void *p, int sign) {
    atomic_fetch_add(&live_blocks, sign);
    atomic_fetch_add(&live_bytes, sign * (long long)malloc_usable_size(p));
}
void *malloc(size_t n) { void *p = __libc_malloc(n); if (p) account(p, 1); return p; }
void *calloc(size_t a, size_t b) { void *p = __libc_calloc(a, b); if (p) account(p, 1); return p; }
void *memalign(size_t a, size_t n) { void *p = __libc_memalign(a, n); if (p) account(p, 1); return p; }
void *aligned_alloc(size_t a, size_t n) { return memalign(a, n); }
int posix_memalign(void **out, size_t a, size_t n) { void *p = memalign(a, n); if (!p) return 12; *out = p; return 0; }
void free(void *p) { if (!p) return; account(p, -1); __libc_free(p); }
void *realloc(void *p, size_t n) {
    if (!p) return malloc(n);
    if (!n) { free(p); return NULL; }
    long long before = (long long)malloc_usable_size(p);
    void *q = __libc_realloc(p, n);
    if (q) atomic_fetch_add(&live_bytes, (long long)malloc_usable_size(q) - before);
    return q;
}
#define HAVE_COUNTERS 1
#else
static atomic_long live_blocks;
static atomic_llong live_bytes;
#define HAVE_COUNTERS 0
#endif

static const char *group_name = "";
static int failures, total;

static void json_string(const char *s, size_t n) {
    putchar('"');
    for (size_t i = 0; i < n; i++) {
        unsigned char c = (unsigned char)s[i];
        if (c == '"' || c == '\\') printf("\\%c", c);
        else if (c < 32 || c >= 127) printf("\\u00%02x", c);
        else putchar(c);
    }
    putchar('"');
}
static void record(const char *name, int pass, const char *expected, const char *observed) {
    total++;
    if (!pass) failures++;
    printf("{\"group\":");
    json_string(group_name, strlen(group_name));
    printf(",\"case\":");
    json_string(name, strlen(name));
    printf(",\"expected\":");
    json_string(expected, strlen(expected));
    printf(",\"observed\":");
    json_string(observed, strlen(observed));
    printf(",\"pass\":%s}\n", pass ? "true" : "false");
    fflush(stdout);
}

typedef struct { int rc; char *text; size_t n; } R;
static R evaluate(KQHost *h, const char *src, size_t n) {
    R r = {0, NULL, 0};
    r.rc = kq_eval_source(h, src, n, &r.text, &r.n);
    return r;
}
static R ev(KQHost *h, const char *src) { return evaluate(h, src, strlen(src)); }
static void release(R *r) { kq_result_free(r->text); r->text = NULL; }
/* Escaped, bounded rendering of a result for the receipt. */
static void render(char *dst, size_t cap, const R *r) {
    size_t used = (size_t)snprintf(dst, cap, "%s:", r->rc ? "err" : "ok");
    size_t shown = r->n < 120 ? r->n : 120;
    for (size_t i = 0; i < shown && used + 8 < cap; i++) {
        unsigned char c = (unsigned char)r->text[i];
        if (c >= 32 && c < 127 && c != '\\') dst[used++] = (char)c;
        else used += (size_t)snprintf(dst + used, cap - used, "\\x%02x", c);
    }
    if (r->n > shown) used += (size_t)snprintf(dst + used, cap - used, "...(%zu bytes)", r->n);
    dst[used] = 0;
}
static void expect_ok(const char *name, KQHost *h, const char *src, const char *want) {
    R r = ev(h, src);
    char obs[512], exp[512];
    render(obs, sizeof obs, &r);
    snprintf(exp, sizeof exp, "ok:%s", want);
    record(name, !r.rc && r.n == strlen(want) && !memcmp(r.text, want, r.n), exp, obs);
    release(&r);
}
static void expect_ok_bytes(const char *name, KQHost *h, const char *src, size_t srcn, const void *want, size_t n) {
    R r = evaluate(h, src, srcn);
    char obs[512], exp[512];
    render(obs, sizeof obs, &r);
    char *w = malloc(n * 4 + 16);
    R wr = {0, (char *)want, n};
    render(w, n * 4 + 16, &wr);
    snprintf(exp, sizeof exp, "%.480s", w);
    free(w);
    record(name, !r.rc && r.n == n && (!n || !memcmp(r.text, want, n)), exp, obs);
    release(&r);
}
static void expect_ok_len(const char *name, KQHost *h, const char *src, size_t srcn, size_t want_len, int want_ok) {
    R r = evaluate(h, src, srcn);
    char obs[512], exp[96];
    render(obs, sizeof obs, &r);
    snprintf(exp, sizeof exp, want_ok ? "ok:<%zu bytes>" : "err", want_len);
    record(name, want_ok ? (!r.rc && r.n == want_len) : r.rc != 0, exp, obs);
    release(&r);
}
static void expect_err(const char *name, KQHost *h, const char *src, const char *prefix) {
    R r = ev(h, src);
    char obs[512], exp[512];
    render(obs, sizeof obs, &r);
    snprintf(exp, sizeof exp, "err:*%s*", prefix);
    record(name, r.rc && r.text && strstr(r.text, prefix), exp, obs);
    release(&r);
}
static KQHost *fresh(void) {
    KQHost *h = kq_create(kq_default_limits(), 1);
    if (!h) { record("host-create", 0, "host", "kq_create returned NULL"); exit(1); }
    return h;
}
/* ---------- strings ---------- */
static size_t utf8_encode(unsigned cp, unsigned char *out) {
    if (cp < 0x80) { out[0] = (unsigned char)cp; return 1; }
    if (cp < 0x800) { out[0] = 0xc0 | (cp >> 6); out[1] = 0x80 | (cp & 63); return 2; }
    if (cp < 0x10000) { out[0] = 0xe0 | (cp >> 12); out[1] = 0x80 | ((cp >> 6) & 63); out[2] = 0x80 | (cp & 63); return 3; }
    out[0] = 0xf0 | (cp >> 18); out[1] = 0x80 | ((cp >> 12) & 63); out[2] = 0x80 | ((cp >> 6) & 63); out[3] = 0x80 | (cp & 63);
    return 4;
}
static void group_strings(void) {
    KQHost *h = fresh();
    char name[128];
    expect_ok("result-empty-string", h, "''", "");
    expect_err("result-empty-source-is-undefined", h, "", "KQ_RESULT");
    expect_err("result-number-refused", h, "1", "KQ_RESULT");
    expect_err("result-String-object-refused", h, "new String('x')", "KQ_RESULT");
    expect_ok_len("result-exactly-1MiB-ascii", h, "'a'.repeat(1048576)", 19, 1048576, 1);
    expect_ok_len("result-1MiB-plus-1-ascii-refused", h, "'a'.repeat(1048577)", 19, 0, 0);
    expect_err("result-1MiB-plus-1-diagnostic", h, "'a'.repeat(1048577)", "KQ_RESULT");
    expect_ok_len("result-exactly-1MiB-as-2-byte-utf8", h, "'\\u00e9'.repeat(524288)", strlen("'\\u00e9'.repeat(524288)"), 1048576, 1);
    expect_ok_len("result-1MiB-plus-2-as-2-byte-utf8-refused", h, "'\\u00e9'.repeat(524289)", strlen("'\\u00e9'.repeat(524289)"), 0, 0);
    expect_ok_len("result-char-count-under-limit-bytes-over-refused", h, "'\\u20ac'.repeat(400000)", strlen("'\\u20ac'.repeat(400000)"), 0, 0);
    expect_ok_bytes("result-embedded-NUL", h, "'a\\0b'", 6, "a\0b", 3);
    expect_ok_bytes("result-only-NUL", h, "'\\0'", 4, "\0", 1);
    expect_ok_bytes("result-wide-char-cyrillic", h, "'\\u0436'.repeat(3)", strlen("'\\u0436'.repeat(3)"), "\xd0\xb6\xd0\xb6\xd0\xb6", 6);
    expect_ok_bytes("result-non-BMP-escape", h, "'\\u{1F600}'", strlen("'\\u{1F600}'"), "\xf0\x9f\x98\x80", 4);
    expect_ok_bytes("result-surrogate-pair-escape", h, "'\\ud83d\\ude00'", strlen("'\\ud83d\\ude00'"), "\xf0\x9f\x98\x80", 4);
    expect_ok_bytes("result-surrogate-pair-joined-from-halves", h, "'\\ud83d'+'\\ude00'", strlen("'\\ud83d'+'\\ude00'"), "\xf0\x9f\x98\x80", 4);
    expect_err("result-lone-high-surrogate", h, "'\\ud800'", "KQ_UTF8");
    expect_err("result-lone-low-surrogate", h, "'\\udfff'", "KQ_UTF8");
    expect_err("result-reversed-surrogate-pair", h, "'\\udc00\\ud800'", "KQ_UTF8");
    expect_err("result-trailing-high-surrogate", h, "'a\\ud83d'", "KQ_UTF8");
    expect_err("result-leading-low-surrogate", h, "'\\ude00a'", "KQ_UTF8");
    expect_err("exception-text-lone-surrogate", h, "throw '\\ud800'", "KQ_UTF8");
    static const unsigned boundaries[] = {0x7f, 0x80, 0x7ff, 0x800, 0xd7ff, 0xe000, 0xfffd, 0xffff, 0x10000, 0x10ffff};
    for (size_t i = 0; i < sizeof boundaries / sizeof *boundaries; i++) {
        unsigned char want[4], src[64];
        size_t wn = utf8_encode(boundaries[i], want);
        int sn = snprintf((char *)src, sizeof src, "'\\u{%x}'", boundaries[i]);
        snprintf(name, sizeof name, "result-codepoint-boundary-U+%X", boundaries[i]);
        expect_ok_bytes(name, h, (char *)src, (size_t)sn, want, wn);
        unsigned char raw[16];
        raw[0] = '\'';
        memcpy(raw + 1, want, wn);
        raw[wn + 1] = '\'';
        snprintf(name, sizeof name, "source-raw-utf8-boundary-U+%X", boundaries[i]);
        expect_ok_bytes(name, h, (char *)raw, wn + 2, want, wn);
    }
    static const struct { const char *name; const char *bytes; size_t n; } invalid[] = {
        {"overlong-C0-80", "\xc0\x80", 2}, {"overlong-C1-BF", "\xc1\xbf", 2},
        {"overlong-E0-80-80", "\xe0\x80\x80", 3}, {"overlong-E0-9F-BF", "\xe0\x9f\xbf", 3},
        {"overlong-F0-80-80-80", "\xf0\x80\x80\x80", 4}, {"overlong-F0-8F-BF-BF", "\xf0\x8f\xbf\xbf", 4},
        {"surrogate-ED-A0-80", "\xed\xa0\x80", 3}, {"surrogate-ED-BF-BF", "\xed\xbf\xbf", 3},
        {"above-10FFFF-F4-90", "\xf4\x90\x80\x80", 4}, {"lead-F5", "\xf5\x80\x80\x80", 4},
        {"lead-FF", "\xff", 1}, {"lone-continuation-80", "\x80", 1}, {"lone-continuation-BF", "\xbf", 1},
        {"truncated-2-byte", "\xc3", 1}, {"truncated-3-byte", "\xe2\x82", 2}, {"truncated-4-byte", "\xf0\x9f\x98", 3},
        {"bad-continuation", "\xe2\x28\xa1", 3}, {"lead-C2-then-ASCII", "\xc2\x41", 2},
    };
    for (size_t i = 0; i < sizeof invalid / sizeof *invalid; i++) {
        char src[16];
        src[0] = '\'';
        memcpy(src + 1, invalid[i].bytes, invalid[i].n);
        src[invalid[i].n + 1] = '\'';
        snprintf(name, sizeof name, "source-invalid-utf8-%s", invalid[i].name);
        expect_ok_len(name, h, src, invalid[i].n + 2, 0, 0);
        R r = evaluate(h, src, invalid[i].n + 2);
        snprintf(name, sizeof name, "source-invalid-utf8-%s-diagnostic", invalid[i].name);
        record(name, r.rc && r.text && !strncmp(r.text, "KQ_SOURCE_ONLY", 14), "err:KQ_SOURCE_ONLY*", r.text ? r.text : "(null)");
        release(&r);
    }
    expect_ok_len("source-embedded-NUL-refused", h, "'a\0b'", 5, 0, 0);
    {
        R r = evaluate(h, NULL, 0);
        record("source-NULL-pointer-refused", r.rc && r.text && !strncmp(r.text, "KQ_SOURCE_ONLY", 14), "err:KQ_SOURCE_ONLY*", r.text ? r.text : "(null)");
        release(&r);
    }
    {
        size_t cap = 1048576;
        char *big = malloc(cap + 1);
        memset(big, ' ', cap + 1);
        memcpy(big, "'ok'", 4);
        R r = evaluate(h, big, cap);
        record("source-exactly-1MiB-accepted", !r.rc && r.n == 2 && !memcmp(r.text, "ok", 2), "ok:ok", r.text ? r.text : "(null)");
        release(&r);
        r = evaluate(h, big, cap + 1);
        record("source-1MiB-plus-1-refused", r.rc && r.text && !strncmp(r.text, "KQ_SOURCE_ONLY", 14), "err:KQ_SOURCE_ONLY*", r.text ? r.text : "(null)");
        release(&r);
        free(big);
    }
    expect_ok("source-utf8-BOM-prefix", h, "\xef\xbb\xbf'bom'", "bom");
    expect_ok("label-empty", h, "(()=>{const t=khan.open('',[]);const r=JSON.stringify(khan.label(t));khan.dispose(t);return r})()", "\"\"");
    expect_ok("label-65536-ascii-bytes-accepted", h, "(()=>{const t=khan.open('a'.repeat(65536),[]);const r=String(khan.label(t).length);khan.dispose(t);return r})()", "65536");
    expect_err("label-65537-ascii-bytes-refused", h, "khan.open('a'.repeat(65537),[]);'bad'", "KQ_LABEL_LIMIT");
    expect_ok("label-65536-bytes-as-2-byte-utf8-accepted", h, "(()=>{const t=khan.open('\\u00e9'.repeat(32768),[]);const r=String(khan.label(t).length);khan.dispose(t);return r})()", "32768");
    expect_err("label-65538-bytes-as-2-byte-utf8-refused", h, "khan.open('\\u00e9'.repeat(32769),[]);'bad'", "KQ_LABEL_LIMIT");
    expect_ok("label-aggregate-budget-and-release", h,
              "(()=>{const a=khan.open('a'.repeat(40000),[]);const b=khan.open('b'.repeat(25536),[]);let m;try{khan.open('c',[])}catch(e){m=e.message}"
              "khan.dispose(a);const c=khan.open('c'.repeat(40000),[]);khan.dispose(b);khan.dispose(c);return m})()", "KQ_LABEL_LIMIT");
    expect_ok("label-embedded-NUL-roundtrip", h, "(()=>{const t=khan.open('a\\0b',[]);const r=JSON.stringify(khan.label(t));khan.dispose(t);return r})()", "\"a\\u0000b\"");
    expect_ok("label-non-BMP-roundtrip", h,
              "(()=>{const t=khan.open('\\u{1F600}\\u{10FFFF}x',[]);const r=Array.from(khan.label(t)).map(c=>c.codePointAt(0).toString(16)).join(',');khan.dispose(t);return r})()", "1f600,10ffff,78");
    expect_ok("label-lone-surrogate-refused", h, "(()=>{try{khan.open('x\\ud83d',[])}catch(e){return e.message}return 'bad'})()", "KQ_UTF8: label contains a lone surrogate");
    expect_ok("label-non-string-refused", h, "(()=>{try{khan.open(123,[])}catch(e){return e.message}return 'bad'})()", "open(label, BigInt[])");
    expect_ok("label-String-object-refused", h, "(()=>{try{khan.open(new String('x'),[])}catch(e){return e.message}return 'bad'})()", "open(label, BigInt[])");
    expect_err("string-over-heap-limit-refused", h, "'x'.repeat(268435456).length+'bad'", "");
    expect_ok("recovers-after-heap-exhaustion", h, "'still usable'", "still usable");
    kq_destroy(h);
}

/* ---------- arrays ---------- */
#define OPEN_REFUSED(expr) "(()=>{try{khan.open('x'," expr ")}catch(e){return e.message}return 'bad'})()"
static void group_arrays(void) {
    KQHost *h = fresh();
    expect_ok("empty-array", h, "(()=>{const t=khan.open('',[]);const r=khan.values(t).length+'|'+khan.map(t,'api_square').length;khan.dispose(t);return r})()", "0|0");
    expect_ok("array-4096-accepted", h, "(()=>{const t=khan.open('m',Array(4096).fill(3n));const v=khan.values(t);khan.dispose(t);return v.length+'|'+v[0]+'|'+v[4095]})()", "4096|3|3");
    expect_ok("array-4097-refused", h, OPEN_REFUSED("Array(4097).fill(0n)"), "KQ_ARRAY_LIMIT");
    expect_ok("array-length-2^32-1-sparse-refused", h, OPEN_REFUSED("Object.assign([],{length:4294967295})"), "KQ_ARRAY_LIMIT");
    expect_ok("array-holes-Array(3)-refused", h, OPEN_REFUSED("Array(3)"), "KQ_I64: signed i64 requires BigInt");
    expect_ok("array-hole-in-literal-refused", h, OPEN_REFUSED("[1n,,2n]"), "KQ_I64: signed i64 requires BigInt");
    expect_ok("array-only-last-index-defined-refused", h, OPEN_REFUSED("(()=>{const a=[];a[2]=1n;return a})()"), "KQ_I64: signed i64 requires BigInt");
    expect_ok("array-nested-refused", h, OPEN_REFUSED("[[1n]]"), "KQ_I64: signed i64 requires BigInt");
    expect_ok("array-deeply-nested-100000-refused-without-recursion", h,
              "(()=>{let a=[1n];for(let i=0;i<100000;i++)a=[a];try{khan.open('x',a)}catch(e){return e.message}return 'bad'})()", "KQ_I64: signed i64 requires BigInt");
    expect_ok("array-deeply-nested-toString-is-engine-stack-bound", h,
              "(()=>{let a=[1n];for(let i=0;i<100000;i++)a=[a];try{String(a);return 'no error'}catch(e){return 'caught '+(e instanceof Error)}})()", "caught true");
    expect_ok("array-array-like-object-refused", h, OPEN_REFUSED("{length:1,0:1n}"), "KQ_ARRAY: Array required");
    expect_ok("array-string-refused", h, OPEN_REFUSED("'abc'"), "KQ_ARRAY: Array required");
    expect_ok("array-null-refused", h, OPEN_REFUSED("null"), "KQ_ARRAY: Array required");
    expect_ok("array-missing-argument-refused", h, "(()=>{try{khan.open('x')}catch(e){return e.message}return 'bad'})()", "open(label, BigInt[])");
    expect_ok("array-extra-argument-refused", h, "(()=>{try{khan.open('x',[],1)}catch(e){return e.message}return 'bad'})()", "open(label, BigInt[])");
    expect_ok("array-Number-element-refused", h, OPEN_REFUSED("[1]"), "KQ_I64: signed i64 requires BigInt");
    expect_ok("array-i64-min-max-roundtrip", h,
              "(()=>{const t=khan.open('b',[-(2n**63n),2n**63n-1n]);const v=khan.values(t).map(String).join(',');khan.dispose(t);return v})()", "-9223372036854775808,9223372036854775807");
    expect_ok("array-i64-max-plus-1-refused", h, OPEN_REFUSED("[2n**63n]"), "KQ_I64: outside signed i64");
    expect_ok("array-i64-min-minus-1-refused", h, OPEN_REFUSED("[-(2n**63n)-1n]"), "KQ_I64: outside signed i64");
    expect_ok("array-i64-huge-bigint-refused", h, OPEN_REFUSED("[2n**200n]"), "KQ_I64: outside signed i64");
    expect_ok("array-subclass-accepted", h, "(()=>{class A extends Array{};const t=khan.open('s',A.of(1n,2n));const v=khan.values(t).join(',');khan.dispose(t);return v})()", "1,2");
    expect_ok("array-frozen-accepted", h, "(()=>{const t=khan.open('f',Object.freeze([5n]));const v=khan.values(t).join(',');khan.dispose(t);return v})()", "5");
    expect_ok("array-throwing-getter-propagates-and-releases", h,
              "(()=>{const a=[0n];Object.defineProperty(a,0,{get(){throw new Error('getter boom')}});let m;try{khan.open('g',a)}catch(e){m=e.message}"
              "const t=khan.open('after',Array(4096).fill(1n));khan.dispose(t);return m})()", "getter boom");
    expect_ok("array-length-shrunk-by-getter-refused", h,
              "(()=>{const a=[1n,2n];Object.defineProperty(a,0,{get(){a.length=0;return 1n}});try{khan.open('s',a)}catch(e){return e.message}return 'bad'})()", "KQ_I64: signed i64 requires BigInt");
    expect_ok("array-total-element-budget-and-release", h,
              "(()=>{const a=khan.open('a',Array(2048).fill(1n));const b=khan.open('b',Array(2048).fill(1n));let m;try{khan.open('c',[1n])}catch(e){m=e.message}"
              "khan.dispose(a);const c=khan.open('c',[1n]);khan.dispose(b);khan.dispose(c);return m})()", "KQ_ARRAY_LIMIT");
    expect_ok("slots-32-live-33rd-refused-then-reusable", h,
              "(()=>{const ts=Array.from({length:32},(_, i)=>khan.open('s'+i,[BigInt(i)]));let m;try{khan.open('x',[])}catch(e){m=e.message.split(':')[0]}"
              "const r=ts.map(t=>khan.values(t)[0]).reduce((a,b)=>a+b,0n);ts.forEach(t=>khan.dispose(t));const u=khan.open('again',[]);khan.dispose(u);return m+'|'+r})()", "KQ_RESOURCE_LIMIT|496");
    expect_ok("open-map-dispose-4093-elements-exactly-4096-callbacks", h,
              "(()=>{const t=khan.open('m',Array(4093).fill(2n));const m=khan.map(t,'api_square');khan.dispose(t);return m.length+'|'+m[4092]})()", "4093|4");
    kq_destroy(h);
    h = fresh();
    expect_ok("map-4094-elements-exactly-at-callback-budget-without-dispose", h,
              "(()=>{const t=khan.open('m',Array(4094).fill(2n));const m=khan.map(t,'api_square');return m.length+'|'+m[4093]})()", "4094|4");
    kq_destroy(h);
    h = fresh();
    expect_err("map-4095-elements-over-callback-budget-refused", h,
               "(()=>{const t=khan.open('m',Array(4095).fill(2n));khan.map(t,'api_square');return 'bad'})()", "KQ_CALLBACK_LIMIT");
    kq_destroy(h);
    h = fresh();
    expect_ok("map-non-i64-export-refused", h, "(()=>{const t=khan.open('m',[1n]);try{khan.map(t,'api_both')}catch(e){return e.message}finally{khan.dispose(t)}return 'bad'})()", "KQ_MAP: export must be i64 -> i64");
    expect_ok("map-ungranted-name-refused", h, "(()=>{const t=khan.open('m',[1n]);const r=['api_missing','toString','__proto__','constructor','square',''].map(n=>{try{khan.map(t,n);return 'bad'}catch(e){return e.message}});khan.dispose(t);return r.filter((x,i)=>r.indexOf(x)===i).join('|')})()", "KQ_EXPORT: export not granted");
    expect_ok("map-non-string-name-refused", h, "(()=>{const t=khan.open('m',[1n]);try{khan.map(t,1)}catch(e){return e.message}finally{khan.dispose(t)}return 'bad'})()", "KQ_EXPORT: string name required");
    expect_ok("functions-table-has-null-prototype", h, "(()=>String(Object.getPrototypeOf(khan.functions)===null)+'|'+String(Object.getPrototypeOf(khan)===null)+'|'+typeof khan.functions.toString)()", "true|true|undefined");
    kq_destroy(h);
}

/* ---------- async ---------- */
static void group_async(void) {
    KQHost *h = fresh();
    expect_ok("chain-4096-jobs-exactly-at-budget", h, "(()=>{let p=Promise.resolve();for(let i=0;i<4095;i++)p=p.then(()=>0);return p.then(()=>'done')})()", "done");
    expect_err("chain-4097-jobs-over-budget-refused", h, "(()=>{let p=Promise.resolve();for(let i=0;i<4096;i++)p=p.then(()=>0);return p.then(()=>'done')})()", "KQ_JOB_LIMIT_OR_CANCELLED");
    expect_err("host-poisoned-after-job-exhaustion", h, "'next'", "KQ_CANCELLED: host unavailable");
    kq_destroy(h);
    h = fresh();
    expect_err("self-requeueing-job-bounded", h, "(()=>{const f=()=>{Promise.resolve().then(f)};f();return 'x'})()", "KQ_JOB_LIMIT_OR_CANCELLED");
    kq_destroy(h);
    h = fresh();
    expect_ok("rejection-handled-by-await", h, "(async()=>{try{await Promise.reject(new Error('r1'))}catch(e){return 'caught '+e.message}})()", "caught r1");
    expect_ok("rejection-handled-later-in-same-evaluation", h, "(()=>{const p=Promise.reject(1);Promise.resolve().then(()=>p.catch(()=>{}));return 'late handler'})()", "late handler");
    expect_err("rejection-never-handled-refused", h, "Promise.reject(new Error('lost'));'done'", "Error: lost");
    expect_ok("host-reusable-after-unhandled-rejection", h, "'reusable'", "reusable");
    expect_err("rejection-64-unhandled-refused", h, "(()=>{for(let i=0;i<64;i++)Promise.reject(i);return 'done'})()", "");
    expect_err("rejection-65-unhandled-reports-KQ_REJECTION_LIMIT", h, "(()=>{for(let i=0;i<65;i++)Promise.reject(i);return 'done'})()", "KQ_REJECTION_LIMIT");
    expect_err("pending-promise-result-refused", h, "new Promise(()=>{})", "KQ_PENDING");
    expect_ok("host-reusable-after-pending-refusal", h, "'reusable'", "reusable");
    expect_ok("await-resume-across-evaluations-1-start", h,
              "globalThis.done=0;(async()=>{await new Promise(r=>{globalThis.release=r});globalThis.done++})();'started'", "started");
    expect_ok("await-resume-across-evaluations-2-release", h, "release();'released'", "released");
    expect_ok("await-resume-across-evaluations-3-observed", h, "String(globalThis.done)", "1");
    expect_ok("await-mapAsync-ok", h, "(async()=>{const t=khan.open('a',[3n,-4n]);try{return (await khan.mapAsync(t,'api_square')).join(',')}finally{khan.dispose(t)}})()", "9,16");
    expect_ok("mapAsync-after-dispose-rejects-even-after-slot-reuse", h,
              "(async()=>{const t=khan.open('a',[1n]);const p=khan.mapAsync(t,'api_square');khan.dispose(t);const u=khan.open('b',[3n]);let m;try{await p}catch(e){m=e.message}const v=khan.values(u).join(',');khan.dispose(u);return m+'|'+v})()",
              "KQ_STALE_HANDLE: invalid, stale or cross-instance token|3");
    expect_ok("mapAsync-already-disposed-throws-synchronously", h, "(()=>{const t=khan.open('a',[1n]);khan.dispose(t);try{khan.mapAsync(t,'api_square')}catch(e){return e.message}return 'bad'})()", "KQ_STALE_HANDLE: invalid, stale or cross-instance token");
    expect_ok("mapAsync-ungranted-export-throws-synchronously", h, "(()=>{const t=khan.open('a',[1n]);try{khan.mapAsync(t,'api_missing')}catch(e){return e.message}finally{khan.dispose(t)}return 'bad'})()", "KQ_EXPORT: export not granted");
    expect_ok("mapAsync-non-i64-export-rejects", h, "(async()=>{const t=khan.open('a',[1n]);try{await khan.mapAsync(t,'api_both')}catch(e){return e.message}finally{khan.dispose(t)}return 'bad'})()", "KQ_MAP: export must be i64 -> i64");
    kq_destroy(h);
    h = fresh();
    expect_ok("mapAsync-4092-elements-with-dispose-exactly-4096-callbacks", h,
              "(async()=>{const t=khan.open('a',Array(4092).fill(2n));try{const r=await khan.mapAsync(t,'api_square');return r.length+'|'+r[4091]}finally{khan.dispose(t)}})()", "4092|4");
    kq_destroy(h);
    h = fresh();
    expect_ok("mapAsync-4093-elements-at-callback-budget-without-dispose", h,
              "(async()=>{const t=khan.open('a',Array(4093).fill(2n));const r=await khan.mapAsync(t,'api_square');return r.length+'|'+r[4092]})()", "4093|4");
    kq_destroy(h);
    h = fresh();
    expect_ok("mapAsync-4094-elements-over-callback-budget-rejects", h,
              "(async()=>{const t=khan.open('a',Array(4094).fill(2n));try{await khan.mapAsync(t,'api_square')}catch(e){return e.message}return 'bad'})()", "KQ_CALLBACK_LIMIT");
    kq_destroy(h);
    h = fresh();
    expect_err("mapAsync-flood-refused", h,
               "(()=>{const t=khan.open('a',[1n]);let i=0;try{for(;i<5000;i++)khan.mapAsync(t,'api_square').catch(()=>{})}catch(e){return i+'|'+e.message}return 'bad'})()", "");
    kq_destroy(h);
    h = fresh();
    expect_err("async-function-throw-after-await", h, "(async()=>{await 1;throw new Error('after await')})()", "Error: after await");
    kq_destroy(h);
}

/* ---------- disposal ---------- */
static void snapshot(long *blocks, long long *bytes) { *blocks = atomic_load(&live_blocks); *bytes = atomic_load(&live_bytes); }
static void leak_case(const char *name, long b0, long long y0) {
    long b; long long y;
    snapshot(&b, &y);
    char exp[] = "live allocations unchanged (blocks +0, bytes +0)", obs[160];
    if (!HAVE_COUNTERS) { record(name, 1, "allocation counters unavailable in this build", "unmeasured: counters disabled (sanitizer build)"); return; }
    snprintf(obs, sizeof obs, "blocks %+ld, bytes %+lld", b - b0, y - y0);
    record(name, b == b0 && y == y0, exp, obs);
}
static void workload(KQHost *h) {
    R r = ev(h, "(()=>{const ts=Array.from({length:32},(_, i)=>khan.open('w'+i,Array(64).fill(BigInt(i))));const m=ts.map(t=>khan.map(t,'api_square').length);"
                "for(let i=0;i<20000;i++){const o={};o.self=o;}ts.slice(0,16).forEach(t=>khan.dispose(t));return m.length+''})()");
    release(&r);
    r = ev(h, "(async()=>{const t=khan.open('y',[1n,2n]);const a=await khan.mapAsync(t,'api_square');return a.join(',')})()");
    release(&r);
}
struct Canceller { KQHost *h; };
static void *cancel_soon(void *opaque) {
    struct timespec d = {0, 20 * 1000 * 1000};
    nanosleep(&d, NULL);
    kq_cancel(((struct Canceller *)opaque)->h);
    return NULL;
}
static void group_disposal(void) {
    long b0; long long y0;
    char obs[256];
    /* Contract-level NULL handling. */
    kq_destroy(NULL); kq_cancel(NULL); kq_result_free(NULL);
    {
        R r = evaluate(NULL, "'x'", 3);
        record("eval-with-NULL-host-refused", r.rc && r.text && !strncmp(r.text, "KQ_CANCELLED", 12), "err:KQ_CANCELLED*", r.text ? r.text : "(null)");
        release(&r);
        size_t n = 7;
        int rc = kq_eval_source(NULL, "'x'", 3, NULL, &n);
        record("eval-with-NULL-output-pointer-refused-without-write", rc != 0 && n == 7, "rc!=0, length untouched", rc ? "rc!=0, length untouched" : "accepted");
    }
    /* Warm every lazily allocated runtime structure before measuring. */
    { KQHost *w = fresh(); workload(w); struct Canceller c = {w}; pthread_t t; pthread_create(&t, NULL, cancel_soon, &c);
      R r = ev(w, "while(true){}"); pthread_join(t, NULL); release(&r); kq_destroy(w); }
    snapshot(&b0, &y0);
    for (int i = 0; i < 200; i++) kq_destroy(fresh());
    leak_case("create-destroy-200-hosts-immediately", b0, y0);
    snapshot(&b0, &y0);
    for (int i = 0; i < 50; i++) { KQHost *h = fresh(); workload(h); kq_destroy(h); }
    leak_case("workload-50-hosts-32-resources-cycles-async-then-destroy", b0, y0);
    snapshot(&b0, &y0);
    { KQHost *h = fresh();
      R r = ev(h, "(()=>{for(let i=0;i<32;i++)khan.open('L'.repeat(2000),Array(128).fill(1n));return 'owned'})()"); release(&r);
      kq_destroy(h); }
    leak_case("destroy-with-32-live-resources-undisposed", b0, y0);
    snapshot(&b0, &y0);
    { KQHost *h = fresh();
      R r = ev(h, "(()=>{const f=()=>{Promise.resolve().then(f)};f();return 'x'})()"); release(&r);
      R again = ev(h, "'next'");
      record("poisoned-host-refuses-reuse", again.rc && !strncmp(again.text, "KQ_CANCELLED", 12), "err:KQ_CANCELLED*", again.text ? again.text : "(null)");
      release(&again);
      kq_destroy(h); }
    leak_case("destroy-poisoned-host-with-queued-jobs", b0, y0);
    snapshot(&b0, &y0);
    { KQHost *h = fresh(); kq_cancel(h); R r = ev(h, "'x'"); release(&r); kq_destroy(h); }
    leak_case("destroy-after-cancel-before-eval", b0, y0);
    snapshot(&b0, &y0);
    { KQLimits l = kq_default_limits(); l.heap_bytes = 256 * 1024;
      KQHost *h = kq_create(l, 1);
      R r = ev(h, "Array(1000000).fill('large')"); release(&r);
      R ok = ev(h, "'recovered'");
      record("tiny-heap-oom-then-recovers", !ok.rc && ok.n == 9 && !memcmp(ok.text, "recovered", 9), "ok:recovered", ok.text ? ok.text : "(null)");
      release(&ok);
      kq_destroy(h); }
    leak_case("destroy-after-heap-exhaustion", b0, y0);
    snapshot(&b0, &y0);
    { KQHost *h = fresh(); struct Canceller c = {h}; pthread_t t;
      pthread_create(&t, NULL, cancel_soon, &c);
      R r = ev(h, "while(true){}");
      pthread_join(t, NULL);
      record("cancel-during-execution", r.rc != 0, "err", r.text ? r.text : "(null)");
      release(&r); kq_destroy(h); }
    leak_case("destroy-after-cancel-during-execution", b0, y0);
    snapshot(&b0, &y0);
    { KQHost *a = fresh(), *b = fresh(), *c = fresh();
      workload(a); workload(b); workload(c);
      kq_destroy(b); kq_destroy(a); workload(c); kq_destroy(c);
      KQHost *d = fresh(), *e = fresh(); workload(d); workload(e); kq_destroy(d); kq_destroy(e); }
    leak_case("destroy-order-interleaved-multiple-live-hosts", b0, y0);
    snapshot(&b0, &y0);
    { KQHost *h = fresh();
      R r = ev(h, "(()=>{for(let i=0;i<1000;i++){const t=khan.open('churn',Array(64).fill(1n));khan.dispose(t)}return 'churned'})()");
      record("open-dispose-1000-cycles-inside-callback-budget", !r.rc && r.n == 7 && !memcmp(r.text, "churned", 7), "ok:churned (2000 of 4096 callbacks)", r.text ? r.text : "(null)");
      release(&r);
      for (int i = 0; i < 10; i++) { R q = ev(h, "(()=>{for(let i=0;i<1000;i++){const t=khan.open('churn',Array(64).fill(1n));khan.dispose(t)}return 'x'})()"); release(&q); }
      kq_destroy(h); }
    leak_case("destroy-after-open-dispose-churn", b0, y0);
    /* Limits can be lowered, never raised: every out-of-range field is refused. */
    snapshot(&b0, &y0);
    int refused = 0, tested = 0;
    KQLimits max = kq_default_limits();
    for (int field = 0; field < 10; field++) for (int mode = 0; mode < 2; mode++) {
        KQLimits l = max;
        size_t *s[] = {&l.heap_bytes, &l.stack_bytes, &l.source_bytes, &l.result_bytes};
        uint32_t *u[] = {&l.callbacks, &l.jobs, &l.resource_elements, &l.resource_label_bytes, &l.evaluation_ms, &l.callback_ms};
        if (field < 4) *s[field] = mode ? *s[field] + 1 : 0; else *u[field - 4] = mode ? *u[field - 4] + 1 : 0;
        KQHost *h = kq_create(l, 1);
        tested++;
        if (!h) refused++; else kq_destroy(h);
    }
    snprintf(obs, sizeof obs, "%d of %d refused", refused, tested);
    record("limits-above-max-or-zero-refused", refused == tested, "20 of 20 refused", obs);
    leak_case("refused-limits-leak-nothing", b0, y0);
    /* Lowering limits is accepted. */
    { KQLimits l = max; l.callbacks = 1; KQHost *h = kq_create(l, 1);
      record("limits-lowered-accepted", h != NULL, "host created", h ? "host created" : "NULL"); kq_destroy(h); }
    /* Bare host (no khan global) has the same disposal behaviour. */
    snapshot(&b0, &y0);
    { KQHost *h = kq_create(max, 0); R r = ev(h, "typeof khan"); record("bare-host-has-no-khan-global", !r.rc && r.n == 9 && !memcmp(r.text, "undefined", 9), "ok:undefined", r.text ? r.text : "(null)"); release(&r); kq_destroy(h); }
    leak_case("destroy-bare-host", b0, y0);
}

/* ---------- handles ---------- */
static int parse_token(const char *t, uint64_t *owner, unsigned *slot, uint64_t *gen) {
    unsigned long long o, g; unsigned s;
    if (sscanf(t, "kq:%llu:%u:%llu", &o, &s, &g) != 3) return 0;
    *owner = o; *slot = s; *gen = g;
    return 1;
}
static void group_handles(void) {
    KQHost *h = fresh(), *other = fresh();
    R tok = ev(h, "khan.open('h',[5n])");
    R otok = ev(other, "khan.open('o',[6n])");
    uint64_t owner, gen; unsigned slot;
    uint64_t other_owner = 0, other_gen; unsigned other_slot;
    if (!otok.text || !parse_token(otok.text, &other_owner, &other_slot, &other_gen)) { record("token-format-other-host", 0, "kq:<owner>:<slot>:<generation>", otok.text ? otok.text : "(null)"); exit(1); }
    if (!tok.text || !parse_token(tok.text, &owner, &slot, &gen)) { record("token-format", 0, "kq:<owner>:<slot>:<generation>", tok.text ? tok.text : "(null)"); exit(1); }
    record("token-format", 1, "kq:<owner>:<slot>:<generation>", tok.text);
    char src[512], name[160], want[256];
    snprintf(src, sizeof src, "String(khan.values('%s'))", tok.text);
    expect_ok("canonical-token-accepted-control", h, src, "5");
    /* Variants derived from the live token: each must be refused. */
    struct { const char *what; char text[160]; } forged[32];
    int count = 0;
    #define FORGE(what_, ...) do { forged[count].what = what_; snprintf(forged[count].text, sizeof forged[count].text, __VA_ARGS__); count++; } while (0)
    FORGE("owner-plus-1", "kq:%" PRIu64 ":%u:%" PRIu64, owner + 1, slot, gen);
    FORGE("owner-zero", "kq:0:%u:%" PRIu64, slot, gen);
    FORGE("owner-of-other-live-host", "kq:%" PRIu64 ":%u:%" PRIu64, other_owner, slot, gen);
    FORGE("slot-unallocated-1", "kq:%" PRIu64 ":1:%" PRIu64, owner, gen);
    FORGE("slot-32-out-of-range", "kq:%" PRIu64 ":32:%" PRIu64, owner, gen);
    FORGE("slot-uint32-max", "kq:%" PRIu64 ":4294967295:%" PRIu64, owner, gen);
    FORGE("slot-2^32-wraps-to-0", "kq:%" PRIu64 ":4294967296:%" PRIu64, owner, gen);
    FORGE("slot-negative-2^32-wraps-to-0", "kq:%" PRIu64 ":-4294967296:%" PRIu64, owner, gen);
    FORGE("generation-plus-1", "kq:%" PRIu64 ":%u:%" PRIu64, owner, slot, gen + 1);
    FORGE("generation-zero", "kq:%" PRIu64 ":%u:0", owner, slot);
    FORGE("generation-uint64-max", "kq:%" PRIu64 ":%u:18446744073709551615", owner, slot);
    FORGE("generation-2^64-overflow", "kq:%" PRIu64 ":%u:18446744073709551617", owner, slot);
    FORGE("generation-leading-zero", "kq:%" PRIu64 ":%u:0%" PRIu64, owner, slot, gen);
    FORGE("generation-explicit-plus", "kq:%" PRIu64 ":%u:+%" PRIu64, owner, slot, gen);
    FORGE("owner-leading-zero", "kq:0%" PRIu64 ":%u:%" PRIu64, owner, slot, gen);
    FORGE("slot-leading-zero", "kq:%" PRIu64 ":0%u:%" PRIu64, owner, slot, gen);
    FORGE("space-after-prefix", "kq: %" PRIu64 ":%u:%" PRIu64, owner, slot, gen);
    FORGE("tab-before-slot", "kq:%" PRIu64 ":\\t%u:%" PRIu64, owner, slot, gen);
    FORGE("newline-before-generation", "kq:%" PRIu64 ":%u:\\n%" PRIu64, owner, slot, gen);
    FORGE("trailing-space", "kq:%" PRIu64 ":%u:%" PRIu64 " ", owner, slot, gen);
    FORGE("trailing-colon", "kq:%" PRIu64 ":%u:%" PRIu64 ":", owner, slot, gen);
    FORGE("uppercase-prefix", "KQ:%" PRIu64 ":%u:%" PRIu64, owner, slot, gen);
    FORGE("over-80-chars", "kq:%" PRIu64 ":%u:%0100" PRIu64, owner, slot, gen);
    FORGE("empty", "%s", "");
    for (int i = 0; i < count; i++) {
        snprintf(src, sizeof src, "(()=>{try{khan.values('%s');return 'ACCEPTED'}catch(e){return e.message}})()", forged[i].text);
        snprintf(name, sizeof name, "forged-%s", forged[i].what);
        expect_ok(name, h, src, "KQ_STALE_HANDLE: invalid, stale or cross-instance token");
    }
    expect_ok("forged-embedded-NUL-suffix", h, "(()=>{const t=khan.open('n',[1n]);try{khan.values(t+'\\0junk');return 'ACCEPTED'}catch(e){return e.message}finally{khan.dispose(t)}})()", "KQ_STALE_HANDLE: invalid, stale or cross-instance token");
    /* Exhaustive single-edit mutation of a live token: only the identical string may open it. */
    expect_ok("mutation-fuzz-no-noncanonical-token-accepted", h,
              "(()=>{const t=khan.open('f',[5n]);const chars=['0','1','2','9',' ','+','-',':','x','\\u0000','\\n','\\u0660'];const accepted=[];let tested=0;"
              "const probe=s=>{if(s===t)return;tested++;try{khan.values(s);accepted.push(s)}catch(e){}};"
              "for(let i=0;i<=t.length;i++){if(i<t.length)probe(t.slice(0,i)+t.slice(i+1));for(const c of chars){probe(t.slice(0,i)+c+t.slice(i));if(i<t.length)probe(t.slice(0,i)+c+t.slice(i+1))}}"
              "const parts=t.split(':');for(const [k,v] of [[2,'4294967296'],[2,'-4294967296'],[2,'00'],[2,'+0'],[3,'0'+parts[3]],[3,'+'+parts[3]],[3,' '+parts[3]],[1,'+'+parts[1]],[1,' '+parts[1]],[1,'0'+parts[1]]]){const q=parts.slice();q[k]=v;probe(q.join(':'))}"
              "khan.dispose(t);return JSON.stringify({accepted})})()", "{\"accepted\":[]}");
    /* Non-string tokens. */
    expect_ok("non-string-tokens-refused-as-handles", h,
              "(()=>{const t=khan.open('n',[1n]);const bad=[1,1n,{},[],null,undefined,true,Symbol('x'),new String(t),{toString(){return t}},[t],()=>t];"
              "const r=bad.map(x=>{try{khan.values(x);return 'ACCEPTED'}catch(e){return e.message}});khan.dispose(t);return r.filter((x,i)=>r.indexOf(x)===i).join('|')})()", "KQ_HANDLE: string token required");
    /* Use after dispose and double dispose. */
    expect_ok("use-after-dispose-all-operations-refused", h,
              "(()=>{const t=khan.open('u',[2n]);khan.dispose(t);const ops=[()=>khan.values(t),()=>khan.label(t),()=>khan.map(t,'api_square'),()=>khan.mapAsync(t,'api_square')];"
              "return ops.map(f=>{try{f();return 'ACCEPTED'}catch(e){return e.message}}).join('|')})()",
              "KQ_STALE_HANDLE: invalid, stale or cross-instance token|KQ_STALE_HANDLE: invalid, stale or cross-instance token|KQ_STALE_HANDLE: invalid, stale or cross-instance token|KQ_STALE_HANDLE: invalid, stale or cross-instance token");
    expect_ok("double-dispose-is-idempotent", h, "(()=>{const t=khan.open('d',[1n]);khan.dispose(t);khan.dispose(t);khan.dispose(t);return 'idempotent'})()", "idempotent");
    expect_ok("dispose-does-not-resurrect-or-disturb-other-slot", h,
              "(()=>{const a=khan.open('a',[1n]);const b=khan.open('b',[2n]);khan.dispose(a);khan.dispose(a);const r=khan.values(b).join(',');khan.dispose(b);return r})()", "2");
    /* Generation churn on one slot: every earlier generation stays refused. */
    expect_ok("generation-churn-300-reuses-refuses-every-old-token", h,
              "(()=>{const old=[];let t=khan.open('g',[1n]);for(let i=0;i<300;i++){old.push(t);khan.dispose(t);t=khan.open('g',[BigInt(i)])}"
              "let accepted=0,probes=0;for(const o of old.slice(0,1000)){probes++;try{khan.values(o);accepted++}catch(e){}try{khan.dispose(o)}catch(e){}}"
              "const live=khan.values(t).length;khan.dispose(t);return accepted+'|'+probes+'|'+live})()", "0|300|1");
    expect_ok("old-generation-dispose-does-not-free-current-resource", h,
              "(()=>{const a=khan.open('x',[7n]);khan.dispose(a);const b=khan.open('x',[8n]);try{khan.dispose(a)}catch(e){}const r=khan.values(b).join(',');khan.dispose(b);return r})()", "8");
    /* Cross-instance. */
    snprintf(src, sizeof src, "(()=>{const t='%s';return ['values','label','dispose'].map(n=>{try{khan[n](t);return 'ACCEPTED'}catch(e){return e.message}}).join('|')})()", otok.text);
    snprintf(want, sizeof want, "%s", "KQ_STALE_HANDLE: invalid, stale or cross-instance token|KQ_STALE_HANDLE: invalid, stale or cross-instance token|KQ_STALE_HANDLE: invalid, stale or cross-instance token");
    expect_ok("cross-instance-token-refused-in-host-A", h, src, want);
    snprintf(src, sizeof src, "String(khan.values('%s'))", otok.text);
    expect_ok("cross-instance-dispose-did-not-free-owner-resource", other, src, "6");
    /* A token that outlives its host never validates in a later host. */
    kq_destroy(h);
    KQHost *later = fresh();
    snprintf(src, sizeof src, "(()=>{try{khan.values('%s');return 'ACCEPTED'}catch(e){return e.message}})()", tok.text);
    expect_ok("token-from-destroyed-host-refused-in-new-host", later, src, "KQ_STALE_HANDLE: invalid, stale or cross-instance token");
    kq_destroy(later);
    kq_destroy(other);
    release(&tok); release(&otok);
}

/* ---------- bytecode ---------- */
static uint8_t *write_blob(JSContext *ctx, const char *source, int flags, size_t *n) {
    JSValue compiled = JS_Eval(ctx, source, strlen(source), "bytecode.js", flags | JS_EVAL_FLAG_COMPILE_ONLY);
    if (JS_IsException(compiled)) return NULL;
    uint8_t *blob = JS_WriteObject(ctx, n, compiled, JS_WRITE_OBJ_BYTECODE);
    JS_FreeValue(ctx, compiled);
    return blob;
}
/* Result of reading/executing `blob` in an unrestricted engine: 1 read ok. */
static int engine_reads(const uint8_t *blob, size_t n, char *message, size_t cap) {
    JSRuntime *rt = JS_NewRuntime();
    JSContext *ctx = JS_NewContext(rt);
    int ok = 0;
    JSValue object = JS_ReadObject(ctx, blob, n, JS_READ_OBJ_BYTECODE);
    if (JS_IsException(object)) {
        JSValue e = JS_GetException(ctx);
        const char *text = JS_ToCString(ctx, e);
        snprintf(message, cap, "%s", text ? text : "?");
        JS_FreeCString(ctx, text); JS_FreeValue(ctx, e);
    } else {
        ok = 1;
        snprintf(message, cap, "read ok");
        JS_FreeValue(ctx, object);
    }
    JS_FreeContext(ctx); JS_FreeRuntime(rt);
    return ok;
}
static void group_bytecode(void) {
    JSRuntime *rt = JS_NewRuntime();
    JSContext *ctx = JS_NewContext(rt);
    const char *script = "globalThis.__bytecode_ran=1;'ran'";
    const char *module = "globalThis.__bytecode_ran=1;export default 'ran';";
    size_t sn = 0, mn = 0;
    uint8_t *sblob = write_blob(ctx, script, JS_EVAL_TYPE_GLOBAL, &sn);
    uint8_t *mblob = write_blob(ctx, module, JS_EVAL_TYPE_MODULE, &mn);
    char obs[300];
    record("engine-writes-script-bytecode", sblob && sn > 1, "genuine bytecode produced by pinned engine", sblob ? "produced" : "failed");
    record("engine-writes-module-bytecode", mblob && mn > 1, "genuine bytecode produced by pinned engine", mblob ? "produced" : "failed");
    if (!sblob || !mblob) { exit(1); }
    snprintf(obs, sizeof obs, "%u", sblob[0]);
    char exp[32]; snprintf(exp, sizeof exp, "%d", kq_pinned_bc_version());
    record("blob-leading-byte-equals-host-pin", sblob[0] == kq_pinned_bc_version() && mblob[0] == kq_pinned_bc_version(), exp, obs);
    /* Positive control: the unrestricted engine accepts and runs this exact blob. */
    {
        JSRuntime *rt2 = JS_NewRuntime(); JSContext *c2 = JS_NewContext(rt2);
        JSValue obj = JS_ReadObject(c2, sblob, sn, JS_READ_OBJ_BYTECODE);
        JSValue res = JS_IsException(obj) ? obj : JS_EvalFunction(c2, obj);
        const char *text = JS_IsException(res) ? NULL : JS_ToCString(c2, res);
        record("control-unrestricted-engine-executes-script-blob", text && !strcmp(text, "ran"), "ran", text ? text : "(exception)");
        JS_FreeCString(c2, text); JS_FreeValue(c2, res); JS_FreeContext(c2); JS_FreeRuntime(rt2);
        char message[200];
        int ok = engine_reads(mblob, mn, message, sizeof message);
        record("control-unrestricted-engine-reads-module-blob", ok, "read ok", message);
    }
    KQHost *h = fresh();
    R r = evaluate(h, (const char *)sblob, sn);
    record("host-refuses-genuine-script-bytecode", r.rc && r.text && !strncmp(r.text, "KQ_SOURCE_ONLY", 14), "err:KQ_SOURCE_ONLY*", r.text ? r.text : "(null)");
    release(&r);
    r = evaluate(h, (const char *)mblob, mn);
    record("host-refuses-genuine-module-bytecode", r.rc && r.text && !strncmp(r.text, "KQ_SOURCE_ONLY", 14), "err:KQ_SOURCE_ONLY*", r.text ? r.text : "(null)");
    release(&r);
    expect_ok("refused-bytecode-had-no-effect", h, "typeof globalThis.__bytecode_ran", "undefined");
    /* Every possible leading version byte: the engine accepts exactly the pin; the host refuses all 256. */
    int engine_accept = 0, host_refuse = 0, engine_first = -1, mismatch_accepts = 0;
    char engine_message[200] = "";
    uint8_t *copy = malloc(sn);
    for (int v = 0; v < 256; v++) {
        memcpy(copy, sblob, sn);
        copy[0] = (uint8_t)v;
        char message[200];
        int accepted = engine_reads(copy, sn, message, sizeof message);
        if (accepted) { engine_accept++; engine_first = v; } else if (v == 6) snprintf(engine_message, sizeof engine_message, "%s", message);
        if (accepted && v != kq_pinned_bc_version()) mismatch_accepts++;
        R q = evaluate(h, (const char *)copy, sn);
        if (q.rc && q.text && !strncmp(q.text, "KQ_SOURCE_ONLY", 14)) host_refuse++;
        release(&q);
    }
    snprintf(obs, sizeof obs, "engine accepts %d (value %d), mismatched versions accepted %d", engine_accept, engine_first, mismatch_accepts);
    snprintf(exp, sizeof exp, "engine accepts only %d", kq_pinned_bc_version());
    record("control-engine-accepts-only-pinned-version-byte", engine_accept == 1 && engine_first == kq_pinned_bc_version() && mismatch_accepts == 0, exp, obs);
    snprintf(obs, sizeof obs, "%d of 256 refused", host_refuse);
    record("host-refuses-all-256-leading-version-bytes", host_refuse == 256, "256 of 256 refused", obs);
    record("control-engine-diagnostic-for-version-6", strstr(engine_message, "invalid version (6 expected=5)") != NULL, "invalid version (6 expected=5)", engine_message);
    /* Truncated blobs: host refuses every prefix. */
    int trunc_refused = 0, trunc_tested = 0;
    for (size_t k = 0; k < sn; k++) {
        R q = evaluate(h, (const char *)sblob, k);
        trunc_tested++;
        if (q.rc) trunc_refused++;
        release(&q);
    }
    snprintf(obs, sizeof obs, "%d of %d refused", trunc_refused, trunc_tested);
    record("host-refuses-every-truncation-of-a-genuine-blob", trunc_refused == trunc_tested, "all refused", obs);
    /* Version-byte-prefixed valid UTF-8 is parsed as source text, never as bytecode. */
    {
        char text[16]; snprintf(text, sizeof text, "%c'x'", kq_pinned_bc_version());
        R q = evaluate(h, text, 4);
        record("version-byte-prefixed-utf8-treated-as-source-text", q.rc != 0 && q.text && strncmp(q.text, "KQ_SOURCE_ONLY", 14) != 0, "err: parse error from JS_Eval (not bytecode)", q.text ? q.text : "(null)");
        release(&q);
    }
    expect_ok("host-still-usable-after-bytecode-refusals", h, "'usable'", "usable");
    kq_destroy(h);
    js_free(ctx, sblob); js_free(ctx, mblob); free(copy);
    JS_FreeContext(ctx); JS_FreeRuntime(rt);
}
static void bytecode_file(const char *path) {
    FILE *f = fopen(path, "rb");
    if (!f) { perror(path); exit(2); }
    fseek(f, 0, SEEK_END); long n = ftell(f); fseek(f, 0, SEEK_SET);
    char *data = malloc((size_t)n + 1);
    if (fread(data, 1, (size_t)n, f) != (size_t)n) exit(2);
    fclose(f);
    KQHost *h = fresh();
    R r = evaluate(h, data, (size_t)n);
    char name[256];
    snprintf(name, sizeof name, "host-refuses-bytecode-file-%s", strrchr(path, '/') ? strrchr(path, '/') + 1 : path);
    record(name, r.rc && r.text && !strncmp(r.text, "KQ_SOURCE_ONLY", 14), "err:KQ_SOURCE_ONLY*", r.text ? r.text : "(null)");
    release(&r);
    expect_ok("refused-file-had-no-effect", h, "typeof globalThis.__bytecode_ran", "undefined");
    kq_destroy(h);
    free(data);
}

/* Deliberate leak: proves LeakSanitizer is live in sanitizer builds. */
static __attribute__((noinline)) void deliberate_leak(void) {
    volatile char *p = malloc(77);
    p[0] = 1;
}
/* ---------- limits and pin ---------- */
static void group_pin(void) {
    char obs[128], exp[64];
    KQHost *h = kq_create(kq_default_limits(), 1);
    snprintf(obs, sizeof obs, "%s", h ? "created" : "NULL");
    snprintf(exp, sizeof exp, "pin %d matches linked engine: created", kq_pinned_bc_version());
    JSRuntime *rt = JS_NewRuntime(); JSContext *ctx = JS_NewContext(rt);
    size_t n = 0; uint8_t *blob = write_blob(ctx, "0", JS_EVAL_TYPE_GLOBAL, &n);
    int engine = blob ? blob[0] : -1;
    js_free(ctx, blob); JS_FreeContext(ctx); JS_FreeRuntime(rt);
    char line[200];
    snprintf(line, sizeof line, "host pin %d, linked engine writes %d, kq_create %s", kq_pinned_bc_version(), engine, obs);
    printf("{\"group\":\"pin\",\"case\":\"pin-report\",\"host_pin\":%d,\"engine_blob_version\":%d,\"kq_create\":\"%s\",\"expected\":\"%s\",\"observed\":\"%s\",\"pass\":%s}\n",
           kq_pinned_bc_version(), engine, obs, exp, line, (engine == kq_pinned_bc_version()) == (h != NULL) ? "true" : "false");
    total++;
    if (!((engine == kq_pinned_bc_version()) == (h != NULL))) failures++;
    kq_destroy(h);
}

int main(int argc, char **argv) {
    if (argc < 2) { fputs("usage: stress strings|arrays|async|disposal|handles|bytecode|pin|bytecode-file FILE\n", stderr); return 2; }
    group_name = argv[1];
    if (!strcmp(argv[1], "strings")) group_strings();
    else if (!strcmp(argv[1], "arrays")) group_arrays();
    else if (!strcmp(argv[1], "async")) group_async();
    else if (!strcmp(argv[1], "disposal")) group_disposal();
    else if (!strcmp(argv[1], "handles")) group_handles();
    else if (!strcmp(argv[1], "bytecode")) group_bytecode();
    else if (!strcmp(argv[1], "pin")) group_pin();
    else if (!strcmp(argv[1], "leak-control")) {
        deliberate_leak();
        puts("deliberate 77-byte leak made");
    }
    else if (!strcmp(argv[1], "bytecode-file") && argc == 3) bytecode_file(argv[2]);
    else { fputs("unknown group\n", stderr); return 2; }
    fprintf(stderr, "stress %s: %d cases, %d differed\n", argv[1], total, failures);
    return failures ? 1 : 0;
}
