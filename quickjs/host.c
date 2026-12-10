#define _POSIX_C_SOURCE 200809L
#include "bridge.h"
#include <errno.h>
#include <float.h>
#include <inttypes.h>
#include <limits.h>
#include <math.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

#define KQ_SLOTS 32
#define KQ_REJECTIONS 64
#define KQ_DEPTH 8
/* Bytecode version of the pinned engine archive (quickjs.c BC_VERSION). The
 * host never reads bytecode; kq_create only checks that the linked engine
 * serializes this version, so a different engine cannot be linked silently. */
#define KQ_PINNED_BC_VERSION 5
struct KQResource {
    char *label;
    size_t label_len;
    int64_t *values;
    uint32_t count;
    uint64_t generation;
    int live;
};
struct KQHost {
    JSRuntime *runtime;
    JSContext *context;
    KQLimits limits;
    uint64_t identity, deadline, callback_deadlines[KQ_DEPTH];
    uint32_t callback_count, job_count, elements, label_bytes, depth;
    atomic_int cancelled;
    int active, poisoned, rejection_overflow;
    JSValue rejected[KQ_REJECTIONS];
    struct KQResource resources[KQ_SLOTS];
};
static atomic_uint_fast64_t next_identity = 1;

static uint64_t now_us(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) _exit(125);
    return (uint64_t)t.tv_sec * 1000000 + (uint64_t)t.tv_nsec / 1000;
}
static void expired(int sig) { (void)sig; _exit(124); }
int kq_pinned_bc_version(void) { return KQ_PINNED_BC_VERSION; }
static int engine_matches_pin(JSContext *ctx) {
    static const char probe[] = "0";
    JSValue function = JS_Eval(ctx, probe, sizeof(probe)-1, "<khan-pin>", JS_EVAL_TYPE_GLOBAL|JS_EVAL_FLAG_COMPILE_ONLY);
    if (JS_IsException(function)) {
        JS_FreeValue(ctx, JS_GetException(ctx));
        return 0;
    }
    size_t length = 0;
    uint8_t *bytes = JS_WriteObject(ctx, &length, function, JS_WRITE_OBJ_BYTECODE);
    JS_FreeValue(ctx, function);
    if (!bytes) {
        JS_FreeValue(ctx, JS_GetException(ctx));
        return 0;
    }
    int matches = length > 0 && bytes[0] == KQ_PINNED_BC_VERSION;
    js_free(ctx, bytes);
    return matches;
}
static void watchdog(KQHost *h) {
    uint64_t end = h->deadline;
    for (uint32_t i = 0; i < h->depth; i++)
        if (h->callback_deadlines[i] < end) end = h->callback_deadlines[i];
    uint64_t now = now_us(), remaining = end > now ? end - now : 1;
    struct itimerval timer = {0};
    timer.it_value.tv_sec = (time_t)(remaining / 1000000);
    timer.it_value.tv_usec = (suseconds_t)(remaining % 1000000);
    if (setitimer(ITIMER_REAL, &timer, NULL)) _exit(125);
}
static void watchdog_stop(void) {
    struct itimerval timer = {0};
    if (setitimer(ITIMER_REAL, &timer, NULL)) _exit(125);
}
static int interrupted(JSRuntime *rt, void *opaque) {
    (void)rt;
    KQHost *h = opaque;
    return atomic_load(&h->cancelled) || (h->active && now_us() >= h->deadline);
}
KQLimits kq_default_limits(void) {
    return (KQLimits){32*1024*1024, 512*1024, 1024*1024, 1024*1024,
                      4096, 4096, 4096, 64*1024, 2000, 250};
}
int kq_callback_begin(JSContext *ctx) {
    KQHost *h = JS_GetContextOpaque(ctx);
    if (!h || !h->active || h->poisoned || atomic_load(&h->cancelled)) {
        JS_ThrowInternalError(ctx, "KQ_CANCELLED: host inactive or cancelled");
        return -1;
    }
    if (h->callback_count >= h->limits.callbacks || h->depth >= KQ_DEPTH) {
        JS_ThrowRangeError(ctx, "KQ_CALLBACK_LIMIT");
        return -1;
    }
    h->callback_count++;
    h->callback_deadlines[h->depth++] = now_us() + (uint64_t)h->limits.callback_ms*1000;
    watchdog(h);
    return 0;
}
void kq_callback_end(JSContext *ctx) {
    KQHost *h = JS_GetContextOpaque(ctx);
    if (h->depth) h->depth--;
    watchdog(h);
}
int kq_i64(JSContext *ctx, JSValueConst value, int64_t *out) {
    if (!JS_IsBigInt(ctx, value)) {
        JS_ThrowTypeError(ctx, "KQ_I64: signed i64 requires BigInt");
        return -1;
    }
    size_t n;
    const char *text = JS_ToCStringLen(ctx, &n, value);
    if (!text) return -1;
    errno = 0;
    char *end;
    long long number = strtoll(text, &end, 10);
    int ok = n > 0 && n <= 20 && end == text+n && errno != ERANGE;
    JS_FreeCString(ctx, text);
    if (!ok) {
        JS_ThrowRangeError(ctx, "KQ_I64: outside signed i64");
        return -1;
    }
    *out = (int64_t)number;
    return 0;
}
int kq_i32(JSContext *ctx, JSValueConst value, int32_t *out) {
    double n;
    if (!JS_IsNumber(value) || JS_ToFloat64(ctx, &n, value) ||
        !isfinite(n) || trunc(n) != n || n < INT32_MIN || n > INT32_MAX) {
        JS_ThrowRangeError(ctx, "KQ_I32: exact signed i32 Number required");
        return -1;
    }
    *out = (int32_t)n;
    return 0;
}
int kq_number(JSContext *ctx, JSValueConst value, double *out, int f32) {
    double n;
    if (!JS_IsNumber(value) || JS_ToFloat64(ctx, &n, value) ||
        !isfinite(n) || (f32 && fabs(n) > FLT_MAX)) {
        JS_ThrowRangeError(ctx, "KQ_FLOAT: finite representable Number required");
        return -1;
    }
    *out = n;
    return 0;
}
int kq_bool(JSContext *ctx, JSValueConst value, uint32_t *out) {
    if (!JS_IsBool(value)) {
        JS_ThrowTypeError(ctx, "KQ_BOOL: Boolean required");
        return -1;
    }
    *out = (uint32_t)JS_ToBool(ctx, value);
    return 0;
}
static void release_resource(KQHost *h, struct KQResource *r) {
    if (!r->live) return;
    js_free(h->context, r->label);
    js_free(h->context, r->values);
    h->elements -= r->count;
    h->label_bytes -= (uint32_t)r->label_len;
    r->live = 0;
    r->label = NULL;
    r->values = NULL;
}
/* Canonical unsigned decimal: no sign, no whitespace, no leading zeros, no
 * overflow. Anything else cannot be a token this host issued. */
static int canonical_u64(const char **cursor, const char *end, uint64_t *value) {
    const char *p = *cursor;
    if (p == end || *p < '0' || *p > '9' || (*p == '0' && p + 1 < end && p[1] >= '0' && p[1] <= '9')) return 0;
    uint64_t v = 0;
    for (; p < end && *p >= '0' && *p <= '9'; p++) {
        unsigned digit = (unsigned)(*p - '0');
        if (v > (UINT64_MAX - digit) / 10) return 0;
        v = v * 10 + digit;
    }
    *value = v;
    *cursor = p;
    return 1;
}
static int parse_token(const char *text, size_t length, uint64_t *owner, uint64_t *slot, uint64_t *generation) {
    const char *p = text, *end = text + length;
    if (length > 80 || length < 8 || memcmp(p, "kq:", 3)) return 0;
    p += 3;
    if (!canonical_u64(&p, end, owner) || p == end || *p++ != ':') return 0;
    if (!canonical_u64(&p, end, slot) || p == end || *p++ != ':') return 0;
    return canonical_u64(&p, end, generation) && p == end;
}
static struct KQResource *resource(JSContext *ctx, JSValueConst token, int allow_dead) {
    KQHost *h = JS_GetContextOpaque(ctx);
    if (!JS_IsString(token)) {
        JS_ThrowTypeError(ctx, "KQ_HANDLE: string token required");
        return NULL;
    }
    size_t length;
    const char *text = JS_ToCStringLen(ctx, &length, token);
    if (!text) return NULL;
    uint64_t owner = 0, slot = KQ_SLOTS, generation = 0;
    int parsed = parse_token(text, length, &owner, &slot, &generation);
    JS_FreeCString(ctx, text);
    if (!parsed || owner != h->identity || slot >= KQ_SLOTS || !generation ||
        h->resources[slot].generation != generation ||
        (!allow_dead && !h->resources[slot].live)) {
        JS_ThrowReferenceError(ctx, "KQ_STALE_HANDLE: invalid, stale or cross-instance token");
        return NULL;
    }
    return &h->resources[slot];
}
static int array_length(JSContext *ctx, JSValueConst value, uint32_t ceiling, uint32_t *count) {
    if (JS_IsArray(ctx, value) != 1) {
        JS_ThrowTypeError(ctx, "KQ_ARRAY: Array required");
        return -1;
    }
    JSValue length = JS_GetPropertyStr(ctx, value, "length");
    double n = -1;
    int failed = JS_IsException(length) || !JS_IsNumber(length) || JS_ToFloat64(ctx, &n, length);
    JS_FreeValue(ctx, length);
    if (failed || n < 0 || n > ceiling || trunc(n) != n) {
        JS_ThrowRangeError(ctx, "KQ_ARRAY_LIMIT");
        return -1;
    }
    *count = (uint32_t)n;
    return 0;
}
static int valid_utf8(const unsigned char *, size_t, int);
static JSValue open_resource(JSContext *ctx, int argc, JSValueConst *argv) {
    KQHost *h = JS_GetContextOpaque(ctx);
    if (argc != 2 || !JS_IsString(argv[0])) return JS_ThrowTypeError(ctx, "open(label, BigInt[])");
    uint32_t count;
    if (array_length(ctx, argv[1], h->limits.resource_elements-h->elements, &count)) return JS_EXCEPTION;
    size_t label_len;
    const char *label = JS_ToCStringLen(ctx, &label_len, argv[0]);
    if (!label) return JS_EXCEPTION;
    if (!valid_utf8((const unsigned char *)label,label_len,1)) {
        JS_FreeCString(ctx,label);
        return JS_ThrowTypeError(ctx,"KQ_UTF8: label contains a lone surrogate");
    }
    if (label_len > h->limits.resource_label_bytes-h->label_bytes) {
        JS_FreeCString(ctx, label);
        return JS_ThrowRangeError(ctx, "KQ_LABEL_LIMIT");
    }
    char *copy = js_malloc(ctx, label_len+1);
    int64_t *values = count ? js_malloc(ctx, (size_t)count*sizeof(*values)) : NULL;
    if (!copy || (count && !values)) {
        js_free(ctx, copy); js_free(ctx, values); JS_FreeCString(ctx, label);
        return JS_EXCEPTION;
    }
    memcpy(copy, label, label_len); copy[label_len] = 0;
    JS_FreeCString(ctx, label);
    for (uint32_t i = 0; i < count; i++) {
        JSValue v = JS_GetPropertyUint32(ctx, argv[1], i);
        int failed = JS_IsException(v) || kq_i64(ctx, v, &values[i]);
        JS_FreeValue(ctx, v);
        if (failed) { js_free(ctx, copy); js_free(ctx, values); return JS_EXCEPTION; }
    }
    uint32_t slot = 0;
    while (slot < KQ_SLOTS && (h->resources[slot].live || h->resources[slot].generation == UINT64_MAX)) slot++;
    if (slot == KQ_SLOTS || count > h->limits.resource_elements-h->elements ||
        label_len > h->limits.resource_label_bytes-h->label_bytes) {
        js_free(ctx,copy); js_free(ctx,values);
        return JS_ThrowRangeError(ctx,"KQ_RESOURCE_LIMIT: admission changed during array getters");
    }
    uint64_t generation = h->resources[slot].generation+1;
    char token[80];
    int n = snprintf(token, sizeof(token), "kq:%" PRIu64 ":%u:%" PRIu64, h->identity, slot, generation);
    JSValue result = JS_NewStringLen(ctx, token, (size_t)n);
    if (JS_IsException(result)) { js_free(ctx, copy); js_free(ctx, values); return result; }
    h->resources[slot] = (struct KQResource){copy,label_len,values,count,generation,1};
    h->elements += count; h->label_bytes += (uint32_t)label_len;
    return result;
}
static const KQExport *find_export(JSContext *ctx, JSValueConst name) {
    if (!JS_IsString(name)) { JS_ThrowTypeError(ctx, "KQ_EXPORT: string name required"); return NULL; }
    size_t length;
    const char *text = JS_ToCStringLen(ctx, &length, name);
    if (!text) return NULL;
    const KQExport *found = NULL;
    for (size_t i = 0; i < kq_export_count; i++)
        if (strlen(kq_exports[i].name) == length && !memcmp(text,kq_exports[i].name,length)) {
            found = &kq_exports[i]; break;
        }
    JS_FreeCString(ctx, text);
    if (!found) JS_ThrowReferenceError(ctx, "KQ_EXPORT: export not granted");
    return found;
}
static JSValue map_resource(JSContext *ctx, JSValueConst token, JSValueConst name) {
    struct KQResource *r = resource(ctx, token, 0);
    const KQExport *e = r ? find_export(ctx, name) : NULL;
    if (!e) return JS_EXCEPTION;
    if (!e->i64_map) return JS_ThrowTypeError(ctx, "KQ_MAP: export must be i64 -> i64");
    /* Copy first: getters, callbacks and disposal cannot alias host storage. */
    uint32_t count = r->count;
    int64_t *snapshot = count ? js_malloc(ctx, (size_t)count*sizeof(*snapshot)) : NULL;
    if (count && !snapshot) return JS_EXCEPTION;
    if (count) memcpy(snapshot,r->values,(size_t)count*sizeof(*snapshot));
    JSValue result = JS_NewArray(ctx);
    if (JS_IsException(result)) { js_free(ctx,snapshot); return result; }
    for (uint32_t i = 0; i < count; i++) {
        JSValue arg = JS_NewBigInt64(ctx, snapshot[i]);
        JSValue value = JS_IsException(arg) ? JS_EXCEPTION : e->call(ctx,1,&arg);
        JS_FreeValue(ctx,arg);
        if (JS_IsException(value) || JS_DefinePropertyValueUint32(ctx,result,i,value,JS_PROP_C_W_E) < 0) {
            JS_FreeValue(ctx,result); js_free(ctx,snapshot); return JS_EXCEPTION;
        }
    }
    js_free(ctx,snapshot);
    return result;
}
/* magic: 0 open, 1 label, 2 values, 3 dispose, 4 map, 5 mapAsync. */
static JSValue map_job(JSContext *ctx, int argc, JSValueConst *argv) {
    (void)argc;
    JSValue value;
    if (kq_callback_begin(ctx)) value = JS_EXCEPTION;
    else { value = map_resource(ctx,argv[0],argv[1]); kq_callback_end(ctx); }
    int failed = JS_IsException(value);
    if (failed) value = JS_GetException(ctx);
    JSValue called = JS_Call(ctx,argv[failed ? 3 : 2],JS_UNDEFINED,1,&value);
    JS_FreeValue(ctx,value);
    return called;
}
static JSValue resource_call(JSContext *ctx, JSValueConst self, int argc, JSValueConst *argv, int magic) {
    (void)self;
    if (kq_callback_begin(ctx)) return JS_EXCEPTION;
    JSValue result = JS_EXCEPTION;
    if (magic == 0) result = open_resource(ctx,argc,argv);
    else if (argc != ((magic == 4 || magic == 5) ? 2 : 1))
        result = JS_ThrowTypeError(ctx,"KQ_ARGUMENTS");
    else if (magic == 4) result = map_resource(ctx,argv[0],argv[1]);
    else if (magic == 5) {
        if (resource(ctx,argv[0],0) && find_export(ctx,argv[1])) {
            JSValue funcs[2];
            result = JS_NewPromiseCapability(ctx,funcs);
            if (!JS_IsException(result)) {
                JSValue args[] = {argv[0],argv[1],funcs[0],funcs[1]};
                if (JS_EnqueueJob(ctx,map_job,4,args) < 0) { JS_FreeValue(ctx,result); result=JS_EXCEPTION; }
                JS_FreeValue(ctx,funcs[0]); JS_FreeValue(ctx,funcs[1]);
            }
        }
    } else {
        struct KQResource *r = resource(ctx,argv[0],magic == 3);
        if (r && magic == 1) result = JS_NewStringLen(ctx,r->label,r->label_len);
        else if (r && magic == 3) { release_resource(JS_GetContextOpaque(ctx),r); result=JS_UNDEFINED; }
        else if (r && magic == 2) {
            result = JS_NewArray(ctx);
            if (!JS_IsException(result)) for (uint32_t i=0;i<r->count;i++) {
                JSValue value=JS_NewBigInt64(ctx,r->values[i]);
                if (JS_IsException(value) || JS_DefinePropertyValueUint32(ctx,result,i,value,JS_PROP_C_W_E) < 0) {
                    JS_FreeValue(ctx,result); result=JS_EXCEPTION; break;
                }
            }
        }
    }
    kq_callback_end(ctx);
    return result;
}
static JSValue export_call(JSContext *ctx, JSValueConst self, int argc, JSValueConst *argv, int magic) {
    (void)self;
    if (magic < 0 || (size_t)magic >= kq_export_count) return JS_ThrowInternalError(ctx,"KQ_EXPORT");
    return kq_exports[magic].call(ctx,argc,argv);
}
static void rejection(JSContext *ctx, JSValueConst promise, JSValueConst reason, JS_BOOL handled, void *opaque) {
    (void)reason;
    KQHost *h = opaque;
    for (unsigned i=0;i<KQ_REJECTIONS;i++) {
        if (!JS_IsUndefined(h->rejected[i]) && JS_VALUE_GET_PTR(h->rejected[i]) == JS_VALUE_GET_PTR(promise)) {
            if (handled) { JS_FreeValue(ctx,h->rejected[i]); h->rejected[i]=JS_UNDEFINED; }
            return;
        }
    }
    if (!handled) {
        for (unsigned i=0;i<KQ_REJECTIONS;i++) if (JS_IsUndefined(h->rejected[i])) {
            h->rejected[i]=JS_DupValue(ctx,promise); return;
        }
        h->rejection_overflow=1;
    }
}
static int define(JSContext *ctx, JSValueConst object, const char *name, JSValue value) {
    if (JS_IsException(value)) return -1;
    return JS_DefinePropertyValueStr(ctx,object,name,value,JS_PROP_ENUMERABLE);
}
static int install(KQHost *h, int bridge) {
    JSContext *ctx=h->context;
    JSValue global=JS_GetGlobalObject(ctx);
    JSValue math=JS_GetPropertyStr(ctx,global,"Math");
    if (JS_IsException(math)) { JS_FreeValue(ctx,global); return -1; }
    int failed=JS_DefinePropertyValueStr(ctx,math,"random",JS_UNDEFINED,0)<0;
    JS_FreeValue(ctx,math);
    if (!failed && bridge) {
        JSValue api=JS_NewObjectProto(ctx,JS_NULL), functions=JS_NewObjectProto(ctx,JS_NULL);
        if (JS_IsException(api) || JS_IsException(functions)) {
            JS_FreeValue(ctx,api); JS_FreeValue(ctx,functions); JS_FreeValue(ctx,global); return -1;
        }
        for (size_t i=0;i<kq_export_count && !failed;i++)
            failed=define(ctx,functions,kq_exports[i].name,JS_NewCFunctionMagic(ctx,export_call,kq_exports[i].name,0,JS_CFUNC_generic_magic,(int)i))<0;
        if (define(ctx,api,"functions",functions)<0) failed=1;
        const char *names[]={"open","label","values","dispose","map","mapAsync"};
        for (int i=0;i<6 && !failed;i++)
            failed=define(ctx,api,names[i],JS_NewCFunctionMagic(ctx,resource_call,names[i],i==0||i>=4?2:1,JS_CFUNC_generic_magic,i))<0;
        if (define(ctx,global,"khan",api)<0) failed=1;
    }
    JS_FreeValue(ctx,global);
    return failed ? -1 : 0;
}
KQHost *kq_create(KQLimits l, int bridge) {
    KQLimits max=kq_default_limits();
    if (!l.heap_bytes || l.heap_bytes>max.heap_bytes || !l.stack_bytes || l.stack_bytes>max.stack_bytes ||
        !l.source_bytes || l.source_bytes>max.source_bytes || !l.result_bytes || l.result_bytes>max.result_bytes ||
        !l.callbacks || l.callbacks>max.callbacks || !l.jobs || l.jobs>max.jobs ||
        !l.resource_elements || l.resource_elements>max.resource_elements ||
        !l.resource_label_bytes || l.resource_label_bytes>max.resource_label_bytes ||
        !l.evaluation_ms || l.evaluation_ms>max.evaluation_ms || !l.callback_ms || l.callback_ms>max.callback_ms)
        return NULL;
    struct sigaction action={0};
    action.sa_handler=expired; sigemptyset(&action.sa_mask);
    if (sigaction(SIGALRM,&action,NULL)) return NULL;
    sigset_t unblocked;
    sigemptyset(&unblocked); sigaddset(&unblocked,SIGALRM);
    if (sigprocmask(SIG_UNBLOCK,&unblocked,NULL)) return NULL;
    /* Bound allocations outside the JS allocator, native recursion and CPU.
     * Limits are process-wide and cannot be raised by this API. */
    struct rlimit as={512*1024*1024,512*1024*1024}, cpu={30,30}, core={0,0}, stack={8*1024*1024,8*1024*1024};
    if (setrlimit(RLIMIT_AS,&as) || setrlimit(RLIMIT_CPU,&cpu) || setrlimit(RLIMIT_CORE,&core) || setrlimit(RLIMIT_STACK,&stack)) return NULL;
    KQHost *h=calloc(1,sizeof(*h));
    if (!h) return NULL;
    h->limits=l; h->identity=atomic_fetch_add(&next_identity,1);
    if (!h->identity || h->identity==UINT64_MAX) { free(h); return NULL; }
    atomic_init(&h->cancelled,0);
    for (unsigned i=0;i<KQ_REJECTIONS;i++) h->rejected[i]=JS_UNDEFINED;
    h->runtime=JS_NewRuntime();
    if (!h->runtime) { free(h); return NULL; }
    JS_SetMemoryLimit(h->runtime,l.heap_bytes);
    JS_SetMaxStackSize(h->runtime,l.stack_bytes);
    JS_SetInterruptHandler(h->runtime,interrupted,h);
    JS_SetHostPromiseRejectionTracker(h->runtime,rejection,h);
    h->context=JS_NewContextRaw(h->runtime);
    if (!h->context) { kq_destroy(h); return NULL; }
    JS_SetContextOpaque(h->context,h);
    JS_AddIntrinsicBaseObjects(h->context);
    JS_AddIntrinsicEval(h->context);
    if (!engine_matches_pin(h->context)) { kq_destroy(h); return NULL; }
    JS_AddIntrinsicJSON(h->context);
    JS_AddIntrinsicPromise(h->context);
    if (install(h,bridge)) { kq_destroy(h); return NULL; }
    return h;
}
static int valid_utf8(const unsigned char *p, size_t n, int allow_nul) {
    for (size_t i=0;i<n;) {
        unsigned c=p[i++];
        if (!c && !allow_nul) return 0;
        if (c<128) continue;
        unsigned need, value, minimum;
        if (c>=0xc2 && c<=0xdf) {need=1;value=c&31;minimum=128;}
        else if(c>=0xe0 && c<=0xef) {need=2;value=c&15;minimum=2048;}
        else if(c>=0xf0 && c<=0xf4) {need=3;value=c&7;minimum=65536;}
        else return 0;
        if (need>n-i) return 0;
        while (need--) { c=p[i++]; if((c&0xc0)!=0x80)return 0; value=(value<<6)|(c&63); }
        if(value<minimum || value>0x10ffff || (value>=0xd800 && value<=0xdfff))return 0;
    }
    return 1;
}
static int copy_text(KQHost *h, JSValueConst value, char **out, size_t *length) {
    size_t n;
    const char *s=JS_ToCStringLen(h->context,&n,value);
    if (!s) return -1;
    if (!valid_utf8((const unsigned char *)s,n,1)) {
        JS_FreeCString(h->context,s);
        JS_ThrowTypeError(h->context,"KQ_UTF8: copied text contains a lone surrogate");
        return -2;
    }
    if (n>h->limits.result_bytes) { JS_FreeCString(h->context,s); return -1; }
    char *copy=malloc(n+1);
    if (!copy) { JS_FreeCString(h->context,s); return -1; }
    memcpy(copy,s,n); copy[n]=0;
    JS_FreeCString(h->context,s);
    *out=copy; *length=n;
    return 0;
}
static int diagnostic(const char *s, char **out, size_t *n) {
    *n=strlen(s); *out=malloc(*n+1);
    if (*out) memcpy(*out,s,*n+1); else *n=0;
    return -1;
}
int kq_eval_source(KQHost *h, const char *source, size_t n, char **out, size_t *length) {
    if (!out || !length) return -1;
    *out=NULL; *length=0;
    if (!h || h->active || h->poisoned || atomic_load(&h->cancelled)) return diagnostic("KQ_CANCELLED: host unavailable",out,length);
    if (!source || n>h->limits.source_bytes || !valid_utf8((const unsigned char *)source,n,0))
        return diagnostic("KQ_SOURCE_ONLY: bounded non-NUL UTF-8 source required; bytecode rejected",out,length);
    /* JS_Eval requires a trailing NUL despite its explicit source length. */
    char *input=js_malloc(h->context,n+1);
    if (!input) return diagnostic("KQ_HEAP_LIMIT",out,length);
    memcpy(input,source,n); input[n]=0;
    h->active=1; h->callback_count=0; h->job_count=0; h->depth=0;
    h->deadline=now_us()+(uint64_t)h->limits.evaluation_ms*1000;
    watchdog(h);
    JSValue result=JS_Eval(h->context,input,n,"<khan-source>",JS_EVAL_TYPE_GLOBAL|JS_EVAL_FLAG_STRICT);
    js_free(h->context,input);
    int failed=JS_IsException(result);
    while (!failed && JS_IsJobPending(h->runtime)) {
        if (h->job_count++ >= h->limits.jobs || interrupted(h->runtime,h)) {
            h->poisoned=1; failed=1;
            JS_ThrowRangeError(h->context,"KQ_JOB_LIMIT_OR_CANCELLED"); break;
        }
        JSContext *jobctx=NULL;
        if (JS_ExecutePendingJob(h->runtime,&jobctx)<0) failed=1;
    }
    if (!failed && interrupted(h->runtime,h)) {
        JS_ThrowInternalError(h->context,"KQ_CANCELLED_OR_DEADLINE");
        failed=1;
    }
    JSPromiseStateEnum state=JS_PromiseState(h->context,result);
    if (!failed && (state==JS_PROMISE_FULFILLED || state==JS_PROMISE_REJECTED)) {
        int rejected=state==JS_PROMISE_REJECTED;
        JSValue value=JS_PromiseResult(h->context,result);
        JS_FreeValue(h->context,result); result=value;
        if (rejected) { JS_Throw(h->context,JS_DupValue(h->context,result)); failed=1; }
    } else if (!failed && state==JS_PROMISE_PENDING) {
        JS_ThrowInternalError(h->context,"KQ_PENDING: no granted external completion authority"); failed=1;
    }
    if (!failed && h->rejection_overflow) { JS_ThrowRangeError(h->context,"KQ_REJECTION_LIMIT"); failed=1; }
    if (!failed) for (unsigned i=0;i<KQ_REJECTIONS;i++) if (!JS_IsUndefined(h->rejected[i])) {
        JSValue reason=JS_PromiseResult(h->context,h->rejected[i]);
        JS_Throw(h->context,reason); failed=1; break;
    }
    if (failed) {
        JSValue error=JS_GetException(h->context);
        int copied=copy_text(h,error,out,length);
        if (copied) {
            JSValue discarded=JS_GetException(h->context);
            JS_FreeValue(h->context,discarded);
            diagnostic(copied==-2 ? "KQ_UTF8: copied text contains a lone surrogate" : "KQ_EXCEPTION_OR_HEAP_LIMIT",out,length);
        }
        JS_FreeValue(h->context,error);
    } else {
        int copied=JS_IsString(result) ? copy_text(h,result,out,length) : -1;
        if (copied) {
            failed=1;
            JSValue discarded=JS_GetException(h->context);
            JS_FreeValue(h->context,discarded);
            diagnostic(copied==-2 ? "KQ_UTF8: copied text contains a lone surrogate" : "KQ_RESULT: bounded string completion required",out,length);
        }
    }
    JS_FreeValue(h->context,result);
    for(unsigned i=0;i<KQ_REJECTIONS;i++) { JS_FreeValue(h->context,h->rejected[i]); h->rejected[i]=JS_UNDEFINED; }
    h->rejection_overflow=0;
    if (JS_IsJobPending(h->runtime)) h->poisoned=1;
    watchdog_stop(); h->active=0;
    return failed ? -1 : 0;
}
void kq_cancel(KQHost *h) { if(h)atomic_store(&h->cancelled,1); }
void kq_result_free(char *s) { free(s); }
void kq_destroy(KQHost *h) {
    if (!h) return;
    atomic_store(&h->cancelled,1);
    if(h->context) {
        for(unsigned i=0;i<KQ_SLOTS;i++) release_resource(h,&h->resources[i]);
        for(unsigned i=0;i<KQ_REJECTIONS;i++) JS_FreeValue(h->context,h->rejected[i]);
        JS_FreeContext(h->context);
    }
    if(h->runtime)JS_FreeRuntime(h->runtime);
    free(h);
}
