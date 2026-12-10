#define _POSIX_C_SOURCE 200809L
#include "host.h"
#include "quickjs.h"
#include <assert.h>
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

static void expect(KQHost *h, const char *script, const char *expected) {
    char *text=NULL;
    size_t n=0;
    int rc=kq_eval_source(h,script,strlen(script),&text,&n);
    if(rc || !text || n!=strlen(expected) || memcmp(text,expected,n)) {
        fprintf(stderr,"consumer mismatch: rc=%d actual=%s expected=%s\n",rc,text?text:"<null>",expected);
        assert(0);
    }
    kq_result_free(text);
}
static void *cancel_later(void *opaque) {
    struct timespec delay={0,50*1000*1000};
    nanosleep(&delay,NULL);
    kq_cancel(opaque);
    return NULL;
}
int main(void) {
    KQHost *one=kq_create(kq_default_limits(),1);
    KQHost *two=kq_create(kq_default_limits(),1);
    assert(one && two);
    expect(one,"String(khan.functions.api_square(-9n))","81");
    expect(one,"String(khan.functions.api_both(true,false))","false");
    expect(one,"(()=>{const a=khan.functions.api_mix(-2147483648,9223372036854775807n,1.25,-2.5);return a.map(String).join('|')})()",
           "-2147483648|9223372036854775807|1.25|-2.5|true");
    expect(one,"String(khan.functions.api_idle())","undefined");
    expect(one,"(()=>{try{khan.functions.api_square(9223372036854775808n)}catch(e){return e.message}return 'bad'})()",
           "KQ_I64: outside signed i64");
    expect(one,"(()=>{try{khan.functions.api_square(1)}catch(e){return e.message}return 'bad'})()",
           "KQ_I64: signed i64 requires BigInt");
    expect(one,"(()=>{const t=khan.open('hé😀\\0z',[-9n,0n,7n]);const copy=khan.values(t);copy[0]=123n;const result=JSON.stringify(khan.label(t))+'|'+khan.map(t,'api_square').map(String).join(',')+'|'+khan.values(t).map(String).join(',');khan.dispose(t);khan.dispose(t);return result})()",
           "\"hé😀\\u0000z\"|81,0,49|-9,0,7");
    expect(one,"(async()=>{const t=khan.open('owned async',[2n,-3n]);try{const a=await khan.mapAsync(t,'api_square');return khan.label(t)+'|'+a.map(String).join(',')}finally{khan.dispose(t)}})()",
           "owned async|4,9");
    expect(one,"(async()=>{const t=khan.open('race',[1n]);const p=khan.mapAsync(t,'api_square');khan.dispose(t);try{await p;return 'bad'}catch(e){return e.message}})()",
           "KQ_STALE_HANDLE: invalid, stale or cross-instance token");
    expect(one,"(()=>{const old=khan.open('old',[1n]);khan.dispose(old);const current=khan.open('new',[2n]);try{khan.values(old);return 'bad'}catch(e){return e.message}finally{khan.dispose(current)}})()",
           "KQ_STALE_HANDLE: invalid, stale or cross-instance token");
    /* Transfer copied token text, never raw JS values between runtimes. */
    char *token=NULL;
    size_t token_n=0;
    assert(!kq_eval_source(one,"khan.open('one',[42n])",strlen("khan.open('one',[42n])"),&token,&token_n));
    char script[256];
    snprintf(script,sizeof(script),"(()=>{try{khan.values('%s')}catch(e){return e.message}return 'bad'})()",token);
    expect(two,script,"KQ_STALE_HANDLE: invalid, stale or cross-instance token");
    kq_result_free(token);
    /* A real upstream-produced bytecode object must never be deserialized. */
    JSRuntime *rt=JS_NewRuntime();
    JSContext *ctx=JS_NewContext(rt);
    assert(rt && ctx);
    JSValue compiled=JS_Eval(ctx,"'bytecode'",strlen("'bytecode'"),"bytecode.js",JS_EVAL_TYPE_GLOBAL|JS_EVAL_FLAG_COMPILE_ONLY);
    assert(!JS_IsException(compiled));
    size_t bytecode_n;
    uint8_t *bytecode=JS_WriteObject(ctx,&bytecode_n,compiled,JS_WRITE_OBJ_BYTECODE);
    assert(bytecode && bytecode_n>0);
    char *rejected=NULL;
    size_t rejected_n=0;
    assert(kq_eval_source(two,(const char *)bytecode,bytecode_n,&rejected,&rejected_n));
    assert(rejected && strstr(rejected,"KQ_SOURCE_ONLY"));
    kq_result_free(rejected);
    js_free(ctx,bytecode); JS_FreeValue(ctx,compiled); JS_FreeContext(ctx); JS_FreeRuntime(rt);
    kq_destroy(one); kq_destroy(two);
    /* Shutdown releases owned arrays and queued jobs without requiring dispose. */
    KQHost *forgotten=kq_create(kq_default_limits(),1);
    assert(forgotten);
    expect(forgotten,"(()=>{for(let i=0;i<32;i++)khan.open('forgotten',[1n]);return 'owned'})()","owned");
    kq_destroy(forgotten);
    KQHost *cancelled=kq_create(kq_default_limits(),1);
    assert(cancelled);
    pthread_t thread;
    assert(!pthread_create(&thread,NULL,cancel_later,cancelled));
    char *error=NULL;
    size_t error_n=0;
    assert(kq_eval_source(cancelled,"while(true){}",strlen("while(true){}"),&error,&error_n));
    assert(!pthread_join(thread,NULL));
    kq_result_free(error);
    error=NULL;
    assert(kq_eval_source(cancelled,"'late'",6,&error,&error_n));
    assert(error && strstr(error,"KQ_CANCELLED"));
    kq_result_free(error); kq_destroy(cancelled);
    puts("quickjs-native-consumer-ok");
    return 0;
}
