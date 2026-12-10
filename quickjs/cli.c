#include "host.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int main(int argc, char **argv) {
    KQLimits limits=kq_default_limits();
    int bridge=1, cancel=0;
    const char *path=NULL;
    for(int i=1;i<argc;i++) {
        if(!strcmp(argv[i],"--bare")) bridge=0;
        else if(!strcmp(argv[i],"--cancel")) cancel=1;
        else if(!strcmp(argv[i],"--bytecode")) {
            fputs("KQ_SOURCE_ONLY: QuickJS bytecode ingestion is not exposed\n",stderr); return 2;
        } else if(!strcmp(argv[i],"--tiny-heap")) limits.heap_bytes=256*1024;
        else if(!strcmp(argv[i],"--tiny-callbacks")) limits.callbacks=2;
        else if(!strcmp(argv[i],"--tiny-jobs")) limits.jobs=2;
        else if(argv[i][0]=='-' || path) {
            fputs("usage: khan-qjs [--bare|--cancel|--tiny-heap|--tiny-callbacks|--tiny-jobs] source.js\n",stderr); return 2;
        } else path=argv[i];
    }
    if(!path) { fputs("KQ_SOURCE_ONLY: source.js required\n",stderr); return 2; }
    KQHost *host=kq_create(limits,bridge);
    if(!host) { fputs("KQ_INIT: engine, watchdog or resource limits unavailable\n",stderr); return 2; }
    FILE *file=fopen(path,"rb");
    if(!file) { perror("source"); kq_destroy(host); return 2; }
    char *source=malloc(limits.source_bytes+1);
    if(!source) { fclose(file); kq_destroy(host); return 2; }
    size_t size=fread(source,1,limits.source_bytes+1,file);
    int io_error=ferror(file);
    fclose(file);
    if(io_error) { free(source); kq_destroy(host); return 2; }
    if(cancel) kq_cancel(host);
    char *result=NULL;
    size_t length=0;
    int status=kq_eval_source(host,source,size,&result,&length);
    free(source);
    if(result) { fwrite(result,1,length,status?stderr:stdout); fputc('\n',status?stderr:stdout); }
    kq_result_free(result);
    kq_destroy(host);
    return status ? 1 : 0;
}
