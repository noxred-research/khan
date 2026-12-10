#ifndef KHAN_QUICKJS_BRIDGE_H
#define KHAN_QUICKJS_BRIDGE_H
#include "quickjs.h"
#include "host.h"
typedef JSValue (*KQCall)(JSContext *, int, JSValueConst *);
typedef struct { const char *name; KQCall call; int i64_map; } KQExport;
extern const KQExport kq_exports[];
extern const size_t kq_export_count;
int kq_callback_begin(JSContext *);
void kq_callback_end(JSContext *);
int kq_i64(JSContext *, JSValueConst, int64_t *);
int kq_i32(JSContext *, JSValueConst, int32_t *);
int kq_number(JSContext *, JSValueConst, double *, int);
int kq_bool(JSContext *, JSValueConst, uint32_t *);
#endif
