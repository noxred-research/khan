/* Host-authority fixtures for P009-T05. Built with clang for wasm32 (-mcpu=mvp); these exercise the loader's
 * import contract and are not Khan compiler output. One FIXTURE_* macro selects the behavior. */
typedef unsigned char u8;
typedef int i32;
typedef long long i64;

#define IMPORT(n) __attribute__((import_module("khan_host"), import_name(#n)))
#define RAW_IMPORT(m, n) __attribute__((import_module(m), import_name(n)))

static u8 input[4096];
static u8 scratch[8192];
static i32 input_length;
static i32 state;
static i32 handle;

__attribute__((export_name("khan_input_ptr"))) i32 khan_input_ptr(void) { return (i32)(unsigned long)input; }
__attribute__((export_name("khan_begin"))) i32 khan_begin(i32 length) { input_length = length; state = 0; return 0; }

/* optnone keeps clang from turning the loop into an env.memcpy/memmove import. */
static __attribute__((noinline, optnone)) void copy(u8 *to, const u8 *from, i32 count) {
  for (i32 i = 0; i < count; i++) to[i] = from[i];
}
static i32 append(i32 at, const char *text) {
  while (*text) scratch[at++] = (u8)*text++;
  return at;
}
static i32 append_int(i32 at, i64 value) {
  char digits[24];
  int n = 0;
  if (value < 0) { scratch[at++] = '-'; value = -value; }
  do { digits[n++] = (char)('0' + value % 10); value /= 10; } while (value);
  while (n) scratch[at++] = (u8)digits[--n];
  return at;
}

#if defined(FIXTURE_FETCH)
IMPORT(console_write) i32 console_write(i32, i32);
IMPORT(fetch_start) i32 fetch_start(i32, i32);
IMPORT(async_status) i32 async_status(i32);
IMPORT(async_result) i32 async_result(i32, i32, i32);
IMPORT(async_cancel) i32 async_cancel(i32);
IMPORT(async_release) i32 async_release(i32);

/* 0 start, 1 poll. A request URL is the input. Input starting with '!' cancels right after starting. */
__attribute__((export_name("khan_step"))) i32 khan_step(void) {
  if (state == 0) {
    int cancel = input[0] == '!';
    handle = fetch_start((i32)(unsigned long)(input + cancel), input_length - cancel);
    if (handle < 0) {
      i32 at = append(0, "denied:");
      at = append_int(at, handle);
      console_write((i32)(unsigned long)scratch, at);
      return 0;
    }
    if (cancel) {
      async_cancel(handle);
      i32 at = append(0, "cancelled:");
      at = append_int(at, async_status(handle));
      console_write((i32)(unsigned long)scratch, at);
      async_release(handle);
      return 0;
    }
    state = 1;
    return 2; /* one explicit step before the first poll */
  }
  i32 status = async_status(handle);
  if (status == 0) return 1; /* waiting: the host awaits the request between steps */
  if (status == 1) {
    i32 length = async_result(handle, (i32)(unsigned long)scratch + 16, 4096);
    i32 at = append(0, "ok:");
    at = append_int(at, length);
    scratch[at++] = ':';
    if (length > 3000) length = 3000;
    copy(scratch + at, scratch + 16, length);
    at += length;
    console_write((i32)(unsigned long)scratch, at);
  } else {
    i32 code = async_result(handle, (i32)(unsigned long)scratch + 16, 4096);
    i32 at = append(0, "failed:");
    at = append_int(at, status);
    scratch[at++] = ':';
    at = append_int(at, code);
    console_write((i32)(unsigned long)scratch, at);
  }
  async_release(handle);
  return 0;
}

#elif defined(FIXTURE_ADAPTER)
IMPORT(console_write) i32 console_write(i32, i32);
#if defined(USE_COMPUTE)
IMPORT(gpu_compute_granted) i32 gpu_compute_granted(void);
#endif
#if defined(USE_KIND)
IMPORT(gpu_adapter_kind) i32 gpu_adapter_kind(void);
#endif
#if defined(USE_INFO)
IMPORT(gpu_coarse_vendor) i32 gpu_coarse_vendor(i32, i32);
IMPORT(gpu_coarse_architecture) i32 gpu_coarse_architecture(i32, i32);
#endif
__attribute__((export_name("khan_step"))) i32 khan_step(void) {
  i32 at = 0;
#if defined(USE_COMPUTE)
  at = append(at, "compute=");
  at = append_int(at, gpu_compute_granted());
  at = append(at, " ");
#endif
#if defined(USE_KIND)
  at = append(at, "kind=");
  at = append_int(at, gpu_adapter_kind());
  at = append(at, " ");
#endif
#if defined(USE_INFO)
  at = append(at, "vendor=");
  i32 n = gpu_coarse_vendor((i32)(unsigned long)scratch + 4096, 64);
  copy(scratch + at, scratch + 4096, n);
  if (n > 0) at += n;
  at = append(at, " arch=");
  n = gpu_coarse_architecture((i32)(unsigned long)scratch + 4096, 64);
  copy(scratch + at, scratch + 4096, n);
  if (n > 0) at += n;
#endif
  console_write((i32)(unsigned long)scratch, at);
  return 0;
}

#elif defined(FIXTURE_DOM)
IMPORT(console_write) i32 console_write(i32, i32);
IMPORT(dom_set_text) i32 dom_set_text(i32, i32, i32);
__attribute__((export_name("khan_step"))) i32 khan_step(void) {
  i32 at = append(0, "dom:");
  i32 first = dom_set_text(0, (i32)(unsigned long)input, input_length);
  i32 second = dom_set_text(7, (i32)(unsigned long)input, input_length); /* slot 7 is not declared */
  at = append_int(at, first);
  at = append(at, ",");
  at = append_int(at, second);
  console_write((i32)(unsigned long)scratch, at);
  return 0;
}

#elif defined(FIXTURE_UTILITY)
IMPORT(console_write) i32 console_write(i32, i32);
IMPORT(clock_coarse_ms) i64 clock_coarse_ms(void);
IMPORT(random_fill) i32 random_fill(i32, i32);
IMPORT(storage_set) i32 storage_set(i32, i32, i32, i32);
IMPORT(storage_get) i32 storage_get(i32, i32, i32, i32);
__attribute__((export_name("khan_step"))) i32 khan_step(void) {
  i32 at = append(0, "clock=");
  at = append_int(at, clock_coarse_ms());
  at = append(at, " random=");
  at = append_int(at, random_fill((i32)(unsigned long)scratch + 4096, 16));
  at = append(at, " set=");
  at = append_int(at, storage_set((i32)(unsigned long)"k", 1, (i32)(unsigned long)"value", 5));
  at = append(at, " get=");
  i32 n = storage_get((i32)(unsigned long)"k", 1, (i32)(unsigned long)scratch + 4096, 64);
  at = append_int(at, n);
  at = append(at, " big=");
  at = append_int(at, storage_set((i32)(unsigned long)"k2", 2, (i32)(unsigned long)scratch, 5000));
  console_write((i32)(unsigned long)scratch, at);
  return 0;
}

#elif defined(FIXTURE_CPU_ONLY)
__attribute__((export_name("khan_step"))) i32 khan_step(void) { return 0; }

#elif defined(FIXTURE_FORBIDDEN)
/* Imports named like a forbidden function; FORBIDDEN_NAME is the import name. */
RAW_IMPORT("khan_host", FORBIDDEN_NAME) i32 forbidden(void);
__attribute__((export_name("khan_step"))) i32 khan_step(void) { return forbidden(); }

#elif defined(FIXTURE_WASI)
RAW_IMPORT("wasi_snapshot_preview1", "fd_write") i32 fd_write(i32, i32, i32, i32);
__attribute__((export_name("khan_step"))) i32 khan_step(void) { return fd_write(1, 0, 0, 0); }

#elif defined(FIXTURE_AMBIENT)
RAW_IMPORT("env", "fetch") i32 ambient_fetch(void);
__attribute__((export_name("khan_step"))) i32 khan_step(void) { return ambient_fetch(); }

#else
#error "select a FIXTURE_* macro"
#endif
