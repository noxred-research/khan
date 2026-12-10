/* Unrestricted reference use of the pinned QuickJS engine, WITHOUT the Khan
 * embedding profile. It exists only to measure what the profile removes and
 * to produce/read genuine bytecode as controls. It is never linked into the
 * khan-qjs CLI or the host library.
 *
 *   bare-engine probe FILE          JS_NewContext (all intrinsics), global script
 *   bare-engine bc-write script|module FILE OUT   compile + JS_WriteObject
 *   bare-engine bc-read FILE        JS_ReadObject + JS_EvalFunction
 *   bare-engine version             BC byte written by this engine
 * Built with -DKQ_BARE_WITH_LIBC (quickjs-libc.c linked) `probe` instead
 * evaluates FILE as a module with std/os and the default file module loader.
 */
#define _POSIX_C_SOURCE 200809L
#include "quickjs.h"
#ifdef KQ_BARE_WITH_LIBC
#include "quickjs-libc.h"
#endif
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static uint8_t *slurp(const char *path, size_t *length) {
    FILE *file = fopen(path, "rb");
    if (!file) { perror(path); exit(2); }
    size_t capacity = 1 << 16, size = 0;
    uint8_t *data = malloc(capacity + 1);
    for (;;) {
        size_t got = fread(data + size, 1, capacity - size, file);
        size += got;
        if (size < capacity) break;
        capacity *= 2;
        data = realloc(data, capacity + 1);
    }
    fclose(file);
    data[size] = 0;
    *length = size;
    return data;
}
static void report(JSContext *ctx, JSValue error) {
    const char *text = JS_ToCString(ctx, error);
    fprintf(stderr, "%s\n", text ? text : "<unprintable exception>");
    JS_FreeCString(ctx, text);
}
static void drain(JSRuntime *rt) {
    JSContext *job;
    while (JS_IsJobPending(rt)) if (JS_ExecutePendingJob(rt, &job) < 0) break;
}
static int print_string(JSContext *ctx, JSValue value) {
    if (JS_IsException(value)) { JSValue e = JS_GetException(ctx); report(ctx, e); JS_FreeValue(ctx, e); return 1; }
    if (JS_PromiseState(ctx, value) == JS_PROMISE_FULFILLED) {
        JSValue inner = JS_PromiseResult(ctx, value);
        JS_FreeValue(ctx, value); value = inner;
    } else if (JS_PromiseState(ctx, value) == JS_PROMISE_REJECTED) {
        JSValue inner = JS_PromiseResult(ctx, value);
        report(ctx, inner); JS_FreeValue(ctx, inner); JS_FreeValue(ctx, value);
        return 1;
    }
    size_t n;
    const char *text = JS_ToCStringLen(ctx, &n, value);
    if (text) { fwrite(text, 1, n, stdout); fputc('\n', stdout); }
    JS_FreeCString(ctx, text);
    JS_FreeValue(ctx, value);
    return text ? 0 : 1;
}
static JSContext *make(JSRuntime *rt) {
#ifdef KQ_BARE_WITH_LIBC
    js_std_init_handlers(rt);
#endif
    JSContext *ctx = JS_NewContext(rt);
#ifdef KQ_BARE_WITH_LIBC
    JS_SetModuleLoaderFunc2(rt, NULL, js_module_loader, js_module_check_attributes, NULL);
    js_init_module_std(ctx, "std");
    js_init_module_os(ctx, "os");
    js_std_add_helpers(ctx, 0, NULL);
#endif
    return ctx;
}
static uint8_t first_blob_byte(JSContext *ctx) {
    JSValue f = JS_Eval(ctx, "0", 1, "<v>", JS_EVAL_TYPE_GLOBAL | JS_EVAL_FLAG_COMPILE_ONLY);
    size_t n = 0;
    uint8_t *bytes = JS_WriteObject(ctx, &n, f, JS_WRITE_OBJ_BYTECODE);
    uint8_t v = bytes && n ? bytes[0] : 0;
    js_free(ctx, bytes);
    JS_FreeValue(ctx, f);
    return v;
}
int main(int argc, char **argv) {
    if (argc < 2) { fputs("usage: bare-engine probe|bc-write|bc-read|version ...\n", stderr); return 2; }
    JSRuntime *rt = JS_NewRuntime();
    JSContext *ctx = make(rt);
    int status = 0;
    if (!strcmp(argv[1], "version")) {
        printf("%d\n", first_blob_byte(ctx));
    } else if (!strcmp(argv[1], "probe") && argc == 3) {
        size_t n;
        uint8_t *source = slurp(argv[2], &n);
#ifdef KQ_BARE_WITH_LIBC
        JSValue r = JS_Eval(ctx, (char *)source, n, argv[2], JS_EVAL_TYPE_MODULE);
        if (JS_IsException(r)) status = print_string(ctx, r);
        else {
            JS_FreeValue(ctx, r);
            js_std_loop(ctx);
            JSValue g = JS_GetGlobalObject(ctx);
            JSValue out = JS_GetPropertyStr(ctx, g, "__result");
            JS_FreeValue(ctx, g);
            status = print_string(ctx, out);
        }
#else
        JSValue r = JS_Eval(ctx, (char *)source, n, "<bare>", JS_EVAL_TYPE_GLOBAL);
        if (!JS_IsException(r)) drain(rt);
        status = print_string(ctx, r);
#endif
        free(source);
    } else if (!strcmp(argv[1], "bc-write") && argc == 5) {
        size_t n;
        uint8_t *source = slurp(argv[3], &n);
        int flags = JS_EVAL_FLAG_COMPILE_ONLY | (!strcmp(argv[2], "module") ? JS_EVAL_TYPE_MODULE : JS_EVAL_TYPE_GLOBAL);
        JSValue compiled = JS_Eval(ctx, (char *)source, n, "bytecode.js", flags);
        if (JS_IsException(compiled)) { status = print_string(ctx, compiled); }
        else {
            size_t length = 0;
            uint8_t *bytes = JS_WriteObject(ctx, &length, compiled, JS_WRITE_OBJ_BYTECODE);
            if (!bytes) status = 1;
            else {
                FILE *out = fopen(argv[4], "wb");
                if (!out || fwrite(bytes, 1, length, out) != length) status = 1;
                if (out) fclose(out);
                printf("%zu bytes, version byte %d\n", length, bytes[0]);
                js_free(ctx, bytes);
            }
            JS_FreeValue(ctx, compiled);
        }
        free(source);
    } else if (!strcmp(argv[1], "bc-read") && argc == 3) {
        size_t n;
        uint8_t *blob = slurp(argv[2], &n);
        JSValue object = JS_ReadObject(ctx, blob, n, JS_READ_OBJ_BYTECODE);
        if (JS_IsException(object)) status = print_string(ctx, object);
        else if (JS_VALUE_GET_TAG(object) == JS_TAG_MODULE && JS_ResolveModule(ctx, object) < 0) {
            JSValue e = JS_GetException(ctx); report(ctx, e); JS_FreeValue(ctx, e); status = 1;
        } else {
            JSValue result = JS_EvalFunction(ctx, object);
            if (!JS_IsException(result)) drain(rt);
            status = print_string(ctx, result);
        }
        free(blob);
    } else {
        fputs("usage: bare-engine probe FILE|bc-write script|module FILE OUT|bc-read FILE|version\n", stderr);
        status = 2;
    }
    JS_FreeContext(ctx);
    JS_FreeRuntime(rt);
    return status;
}
