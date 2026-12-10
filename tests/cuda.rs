//! Actual dynamic-loader FFI protocol fixtures; these do not execute PTX on a GPU.
#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use khan::cuda::{CudaOptions, CudaRuntime, ErrorKind};
use std::{
    ffi::{CString, c_char, c_void},
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

const DRIVER: &str = r#"
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
typedef void* H; typedef uint64_t P;
static int config[32],calls[32],next_handle=1; static H current; static H stack[128];static int depth;
static P allocations[8192];static size_t sizes[8192];static int allocation_count;
void fixture_set(int index,int value){config[index]=value;}
int fixture_get(int index){return index==30?depth:calls[index];}
int cuInit(unsigned x){calls[0]++;return config[1];}
int cuDriverGetVersion(int*x){*x=12080;return 0;}
int cuDeviceGetCount(int*x){*x=config[17]?0:1;return 0;}
int cuDeviceGet(int*x,int ordinal){*x=ordinal;return 0;}
int cuDeviceGetAttribute(int*x,int attribute,int dev){*x=attribute==75?8:attribute==76?0:attribute==5?(config[25]?config[25]:2147483647):(config[24]?config[24]:1024);return 0;}
int cuCtxGetCurrent(H*x){*x=current;return 0;}
int cuCtxSetCurrent(H x){if(x){if(depth)stack[depth-1]=x;else stack[depth++]=x;}else if(depth)depth--;current=depth?stack[depth-1]:0;return 0;}
int cuCtxPopCurrent_v2(H*x){if(!depth)return 201;*x=stack[--depth];current=depth?stack[depth-1]:0;return config[23];}
int cuCtxCreate_v2(H*x,unsigned flags,int dev){*x=(H)(uintptr_t)next_handle++;stack[depth++]=*x;current=*x;calls[1]++;calls[17]=flags;return 0;}
int cuCtxDestroy_v2(H x){calls[2]++;if(config[2])return config[2];for(int i=0;i<allocation_count;i++){if(allocations[i])free((void*)(uintptr_t)allocations[i]);allocations[i]=0;}allocation_count=0;if(depth&&stack[depth-1]==x)depth--;current=depth?stack[depth-1]:0;return 0;}
int cuModuleLoadData(H*x,const void*image){calls[3]++;if(config[3])return config[3];if(!strstr(image,".version"))return 200;*x=(H)(uintptr_t)next_handle++;return 0;}
int cuModuleGetFunction(H*x,H module,const char*name){*x=(H)(uintptr_t)next_handle++;return 0;}
int cuModuleUnload(H module){calls[4]++;return 0;}
int cuMemAlloc_v2(P*x,size_t bytes){calls[5]++;if(config[4])return config[4];if(config[5]&&allocation_count){*x=allocations[0]+(config[5]==2?4:0);return 0;}*x=(P)(uintptr_t)calloc(1,bytes);allocations[allocation_count]=*x;sizes[allocation_count++]=bytes;return 0;}
int cuMemFree_v2(P x){calls[6]++;if(config[13])return config[13];for(int i=0;i<allocation_count;i++)if(allocations[i]==x){free((void*)(uintptr_t)x);allocations[i]=0;return 0;}return 1;}
int cuMemcpyHtoD_v2(P dst,const void*src,size_t bytes){calls[7]++;if(config[6])return config[6];memcpy((void*)(uintptr_t)dst,src,bytes);return 0;}
int cuMemcpyDtoH_v2(void*dst,P src,size_t bytes){calls[8]++;if(config[12])return config[12];memcpy(dst,(void*)(uintptr_t)src,bytes);return 0;}
int cuStreamCreate(H*x,unsigned flags){calls[9]++;if(config[16])return config[16];*x=(H)(uintptr_t)next_handle++;return 0;}
int cuStreamDestroy_v2(H x){calls[10]++;return 0;}
int cuEventCreate(H*x,unsigned flags){calls[11]++;if(config[21])return config[21];*x=(H)(uintptr_t)next_handle++;return 0;}
int cuEventRecord(H event,H stream){calls[12]++;return config[8];}
int cuEventQuery(H event){calls[13]++;return config[9]?config[9]:config[15]?600:0;}
int cuEventSynchronize(H event){calls[14]++;return config[10];}
int cuEventDestroy_v2(H event){calls[15]++;return config[14];}
int cuLaunchKernel(H function,unsigned gx,unsigned gy,unsigned gz,unsigned bx,unsigned by,unsigned bz,unsigned shared,H stream,void**args,void**extra){
calls[16]++;if(gy!=1||gz!=1||by!=1||bz!=1||shared||extra)return 1;
// Independent increment source model, configured with known binding count/write mask. Never interprets PTX.
int bindings=config[18]?config[18]:1;int mask=config[19]?config[19]:1;int scalars=config[22];
calls[18]=gx;calls[19]=bx;if(scalars)calls[21]=*(uint32_t*)args[2*bindings];
uint32_t logical=*(uint32_t*)args[2*bindings+scalars];P fault=*(P*)args[2*bindings+scalars+1];calls[20]=logical;
if(config[11]){*(uint32_t*)(uintptr_t)fault=(uint32_t)(config[11]-1);}else for(int b=0;b<bindings;b++){
P data=*(P*)args[2*b];uint64_t physical=*(uint64_t*)args[2*b+1];
if(physical<logical){*(uint32_t*)(uintptr_t)fault=(uint32_t)physical;break;}
if(mask&(1<<b))for(uint32_t i=0;i<logical;i++){if(config[20])((uint32_t*)(uintptr_t)data)[i]=0x7f800000;else ((uint32_t*)(uintptr_t)data)[i]++;}}
return config[7];}
"#;
static NEXT: AtomicU64 = AtomicU64::new(0);
#[link(name = "dl")]
unsafe extern "C" {
    fn dlopen(path: *const c_char, flags: i32) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlclose(library: *mut c_void) -> i32;
}
struct Fixture {
    directory: PathBuf,
    path: PathBuf,
    library: *mut c_void,
    set: unsafe extern "C" fn(i32, i32),
    get: unsafe extern "C" fn(i32) -> i32,
}
impl Fixture {
    fn new() -> Self {
        let directory = std::env::temp_dir().join(format!(
            "khan-cuda-protocol-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&directory).unwrap();
        let source = directory.join("driver.c");
        let path = directory.join("driver.so");
        std::fs::write(&source, DRIVER).unwrap();
        let result = Command::new("clang")
            .args(["-shared", "-fPIC", "-std=c11", "-Wall", "-Werror"])
            .arg(source)
            .arg("-o")
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let cpath = CString::new(path.to_str().unwrap()).unwrap();
        let library = unsafe { dlopen(cpath.as_ptr(), 2) };
        assert!(!library.is_null());
        let set = unsafe {
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(i32, i32)>(dlsym(
                library,
                c"fixture_set".as_ptr(),
            ))
        };
        let get = unsafe {
            std::mem::transmute::<*mut c_void, unsafe extern "C" fn(i32) -> i32>(dlsym(
                library,
                c"fixture_get".as_ptr(),
            ))
        };
        Self {
            directory,
            path,
            library,
            set,
            get,
        }
    }
    fn configure(&self, index: i32, value: i32) {
        unsafe {
            (self.set)(index, value);
        }
    }
    fn calls(&self, index: i32) -> i32 {
        unsafe { (self.get)(index) }
    }
    fn runtime(&self) -> CudaRuntime {
        unsafe {
            CudaRuntime::load(
                self.path.to_str().unwrap(),
                CudaOptions::experimental_ptx_jit(),
            )
        }
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        unsafe {
            dlclose(self.library);
        }
        std::fs::remove_dir_all(&self.directory).unwrap();
    }
}

#[test]
fn missing_driver_is_explicit_and_never_becomes_cpu_execution() {
    let error = unsafe {
        CudaRuntime::load(
            "/nonexistent/khan-cuda-driver.so",
            CudaOptions::experimental_ptx_jit(),
        )
    }
    .err()
    .expect("missing driver must fail");
    assert_eq!(error.kind, ErrorKind::Unavailable);
    assert_eq!(error.driver_code, None);
}

#[test]
fn cpu_profile_rejects_implicit_driver_jit_before_native_entry() {
    let mut options = CudaOptions::experimental_ptx_jit();
    options.allow_driver_jit = false;
    let error = unsafe { CudaRuntime::load("/nonexistent/khan-cuda-driver.so", options) }
        .err()
        .expect("explicit JIT grant required");
    assert_eq!(error.kind, ErrorKind::Unsupported);
    assert_eq!(error.driver_code, None);
}

#[test]
fn actual_ffi_context_lifecycle_preserves_original_codes_and_retries_teardown() {
    use khan::cuda::RuntimeState;
    let fixture = Fixture::new();
    fixture.configure(1, 100);
    let error = unsafe {
        CudaRuntime::load(
            fixture.path.to_str().unwrap(),
            CudaOptions::experimental_ptx_jit(),
        )
    }
    .err()
    .unwrap();
    assert_eq!(error.driver_code, Some(100));
    assert_eq!(error.operation, "cuInit");
    assert_eq!(fixture.calls(1), 0);
    fixture.configure(1, 0);
    let mut runtime = fixture.runtime();
    assert_eq!(runtime.snapshot().compute_capability, (8, 0));
    fixture.configure(2, 700);
    let error = runtime.dispose().unwrap_err();
    assert_eq!(error.driver_code, Some(700));
    assert_eq!(runtime.snapshot().state, RuntimeState::Quarantined);
    fixture.configure(2, 0);
    runtime.dispose().unwrap();
    assert_eq!(runtime.snapshot().state, RuntimeState::Disposed);
    runtime.dispose().unwrap();
    assert_eq!(fixture.calls(2), 2);
}

#[test]
fn native_context_creation_preserves_the_ambient_thread_stack_depth() {
    let fixture = Fixture::new();
    let set = unsafe {
        std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void) -> i32>(dlsym(
            fixture.library,
            c"cuCtxSetCurrent".as_ptr(),
        ))
    };
    assert_eq!(unsafe { set(777usize as *mut c_void) }, 0);
    assert_eq!(fixture.calls(30), 1);
    let mut runtime = fixture.runtime();
    assert_eq!(
        fixture.calls(30),
        1,
        "context creation must pop its pushed context, not duplicate the ambient top"
    );
    let empty = runtime.upload(khan::gpu::GpuType::U32, &[]).unwrap();
    runtime.free(empty).unwrap();
    assert_eq!(fixture.calls(30), 1);
    runtime.dispose().unwrap();
    assert_eq!(fixture.calls(30), 1);
    assert_eq!(unsafe { set(std::ptr::null_mut()) }, 0);
    assert_eq!(fixture.calls(30), 0);
}

#[test]
fn typed_owned_allocations_transfers_and_physical_aliases_use_real_ffi() {
    use khan::gpu::GpuType;
    let fixture = Fixture::new();
    let mut runtime = fixture.runtime();
    let buffer = runtime
        .upload(
            GpuType::U32,
            &[7u32.to_le_bytes(), 9u32.to_le_bytes()].concat(),
        )
        .unwrap();
    assert_eq!(
        runtime.read(buffer).unwrap(),
        [7u32.to_le_bytes(), 9u32.to_le_bytes()].concat()
    );
    fixture.configure(5, 1);
    let error = runtime
        .upload(GpuType::U32, &1u32.to_le_bytes())
        .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Invalid);
    assert_eq!(fixture.calls(6), 0);
    fixture.configure(5, 2);
    assert_eq!(
        runtime
            .upload(GpuType::U32, &1u32.to_le_bytes())
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    assert_eq!(fixture.calls(6), 0);
    fixture.configure(5, 0);
    assert_eq!(
        runtime.read(buffer).unwrap(),
        [7u32.to_le_bytes(), 9u32.to_le_bytes()].concat()
    );
    runtime.free(buffer).unwrap();
    assert_eq!(fixture.calls(6), 1);
    assert!(runtime.read(buffer).is_err());
    assert_eq!(
        runtime
            .upload(GpuType::F32, &f32::NAN.to_le_bytes())
            .unwrap_err()
            .kind,
        ErrorKind::Numeric
    );
    assert_eq!(
        runtime
            .upload(GpuType::Bool, &0u32.to_le_bytes())
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );
    let zero = runtime.upload(GpuType::I32, &[]).unwrap();
    assert!(runtime.read(zero).unwrap().is_empty());
    runtime.free(zero).unwrap();
    assert_eq!(runtime.snapshot().allocated_bytes, 0);
    runtime.dispose().unwrap();
}

fn compiled(source: &str) -> khan::gpu::CompiledPtxArtifact {
    use khan::gpu::{self, GpuLimits, NvidiaArchitecture, NvptxOptions, Schedule};
    let checked = gpu::compile(
        source,
        &GpuLimits::default(),
        &Schedule { workgroup_size: 64 },
    )
    .unwrap();
    gpu::emit_nvptx(
        &checked,
        &NvptxOptions {
            architecture: NvidiaArchitecture::Sm70,
        },
    )
    .unwrap()
    .compile_ptx(std::path::Path::new("llc"))
    .unwrap()
}
const INCREMENT: &str = "kernel increment(inout y Buffer<u32>){y gpu.index y gpu.index gpu.load 1u32 gpu.add.wrap gpu.store}";

#[test]
fn actual_compiled_ptx_descriptor_launches_via_ffi_with_persistent_cross_stream_leases() {
    let fixture = Fixture::new();
    let mut runtime = fixture.runtime();
    let artifact = compiled(INCREMENT);
    let kernel = runtime.load_kernel(&artifact).unwrap();
    let first = runtime.create_stream().unwrap();
    let second = runtime.create_stream().unwrap();
    let data = runtime
        .upload(
            khan::gpu::GpuType::U32,
            &[u32::MAX.to_le_bytes(), 7u32.to_le_bytes()].concat(),
        )
        .unwrap();
    fixture.configure(15, 1);
    let job = runtime
        .submit(kernel, first, &[data], &[], 2, None)
        .unwrap();
    assert!(runtime.poll(job).unwrap().is_none());
    assert_eq!(runtime.snapshot().pending_jobs, 1);
    assert_eq!(
        runtime.write(data, &[0; 8]).unwrap_err().kind,
        ErrorKind::Lease
    );
    assert_eq!(runtime.read(data).unwrap_err().kind, ErrorKind::Lease);
    assert_eq!(runtime.free(data).unwrap_err().kind, ErrorKind::Lease);
    assert_eq!(
        runtime
            .submit(kernel, second, &[data], &[], 2, None)
            .unwrap_err()
            .kind,
        ErrorKind::Lease
    );
    assert_eq!(
        runtime.destroy_stream(first).unwrap_err().kind,
        ErrorKind::Lease
    );
    let output = runtime.wait(job).unwrap();
    assert_eq!(
        output.outputs[0].bytes,
        [0u32.to_le_bytes(), 8u32.to_le_bytes()].concat()
    );
    assert_eq!(runtime.snapshot().pending_jobs, 0);
    assert_eq!(runtime.snapshot().allocated_bytes, 8);
    assert!(!runtime.inspect(data).unwrap().writer);
    assert_eq!(fixture.calls(16), 1);
    runtime.destroy_stream(first).unwrap();
    runtime.destroy_stream(second).unwrap();
    runtime.free(data).unwrap();
    runtime.dispose().unwrap();
}

#[test]
fn real_ffi_uncertainty_never_releases_leases_or_allocations_before_context_teardown() {
    use khan::cuda::RuntimeState;
    let artifact = compiled(INCREMENT);
    for (failure, code, at_submit) in [
        (7, 719, true),
        (8, 700, true),
        (9, 700, false),
        (10, 700, false),
        (12, 700, false),
        (14, 999, false),
        (13, 999, false),
    ] {
        let fixture = Fixture::new();
        let mut runtime = fixture.runtime();
        let kernel = runtime.load_kernel(&artifact).unwrap();
        let stream = runtime.create_stream().unwrap();
        let data = runtime
            .upload(khan::gpu::GpuType::U32, &7u32.to_le_bytes())
            .unwrap();
        fixture.configure(failure, code);
        let result = runtime.submit(kernel, stream, &[data], &[], 1, None);
        let error = if at_submit {
            result.unwrap_err()
        } else {
            let job = result.unwrap();
            if failure == 9 {
                runtime.poll(job).unwrap_err()
            } else {
                runtime.wait(job).unwrap_err()
            }
        };
        assert_eq!(error.driver_code, Some(code));
        assert_eq!(runtime.snapshot().state, RuntimeState::Quarantined);
        assert_eq!(runtime.snapshot().pending_jobs, 1);
        assert_eq!(runtime.snapshot().allocated_bytes, 8);
        assert!(runtime.inspect(data).unwrap().writer);
        assert!(!runtime.inspect(data).unwrap().validity);
        assert!(runtime.read(data).is_err());
        assert!(runtime.write(data, &0u32.to_le_bytes()).is_err());
        assert!(runtime.free(data).is_err());
        fixture.configure(2, 700);
        assert_eq!(runtime.dispose().unwrap_err().driver_code, Some(700));
        assert_eq!(runtime.snapshot().allocated_bytes, 8);
        assert_eq!(runtime.snapshot().pending_jobs, 1);
        fixture.configure(2, 0);
        runtime.dispose().unwrap();
        assert_eq!(runtime.snapshot().allocated_bytes, 0);
        assert_eq!(runtime.snapshot().pending_jobs, 0);
    }
}

#[test]
fn completed_bounds_fault_invalidates_every_output_but_permits_explicit_reinitialization() {
    let artifact = compiled(
        "kernel pair(inout y Buffer<u32>,inout z Buffer<u32>){y gpu.index y gpu.index gpu.load 1u32 gpu.add.wrap gpu.store z gpu.index z gpu.index gpu.load 1u32 gpu.add.wrap gpu.store}",
    );
    let fixture = Fixture::new();
    fixture.configure(18, 2);
    fixture.configure(19, 3);
    let mut runtime = fixture.runtime();
    let kernel = runtime.load_kernel(&artifact).unwrap();
    let stream = runtime.create_stream().unwrap();
    let a = runtime
        .upload(khan::gpu::GpuType::U32, &5u32.to_le_bytes())
        .unwrap();
    let b = runtime
        .upload(khan::gpu::GpuType::U32, &6u32.to_le_bytes())
        .unwrap();
    fixture.configure(11, 1);
    let job = runtime
        .submit(kernel, stream, &[a, b], &[], 1, None)
        .unwrap();
    let error = runtime.wait(job).unwrap_err();
    assert_eq!(error.kind, ErrorKind::Bounds);
    assert_eq!(error.driver_code, None);
    assert!(!runtime.inspect(a).unwrap().validity);
    assert!(!runtime.inspect(b).unwrap().validity);
    assert!(!runtime.inspect(a).unwrap().writer);
    assert_eq!(runtime.snapshot().allocated_bytes, 8);
    assert_eq!(runtime.read(a).unwrap_err().kind, ErrorKind::Invalid);
    assert_eq!(fixture.calls(16), 1);
    runtime.write(a, &5u32.to_le_bytes()).unwrap();
    runtime.write(b, &6u32.to_le_bytes()).unwrap();
    fixture.configure(11, 0);
    let job = runtime
        .submit(kernel, stream, &[a, b], &[], 1, None)
        .unwrap();
    let result = runtime.wait(job).unwrap();
    assert_eq!(result.outputs[0].bytes, 6u32.to_le_bytes());
    assert_eq!(result.outputs[1].bytes, 7u32.to_le_bytes());
    runtime.dispose().unwrap();
}

#[test]
fn forgotten_handles_and_cancel_requests_preserve_native_work_until_observed_completion() {
    let artifact = compiled(INCREMENT);
    let fixture = Fixture::new();
    let mut runtime = fixture.runtime();
    let kernel = runtime.load_kernel(&artifact).unwrap();
    let stream = runtime.create_stream().unwrap();
    let data = runtime
        .upload(khan::gpu::GpuType::U32, &7u32.to_le_bytes())
        .unwrap();
    let forgotten = runtime
        .submit(kernel, stream, &[data], &[], 1, None)
        .unwrap();
    let _discarded = forgotten;
    assert_eq!(runtime.free(data).unwrap_err().kind, ErrorKind::Lease);
    assert_eq!(runtime.snapshot().pending_jobs, 1);
    runtime.cancel(forgotten).unwrap();
    fixture.configure(15, 1);
    assert!(runtime.poll(forgotten).unwrap().is_none());
    assert!(runtime.inspect(data).unwrap().writer);
    assert_eq!(
        runtime.wait(forgotten).unwrap_err().kind,
        ErrorKind::Canceled
    );
    assert!(!runtime.inspect(data).unwrap().validity);
    assert!(!runtime.inspect(data).unwrap().writer);
    runtime.write(data, &7u32.to_le_bytes()).unwrap();
    assert!(runtime.wait(forgotten).is_err());
    // Lose every public job token; the runtime still owns the native submission.
    let _ = runtime
        .submit(kernel, stream, &[data], &[], 1, None)
        .unwrap();
    assert_eq!(runtime.snapshot().pending_jobs, 1);
    assert_eq!(runtime.free(data).unwrap_err().kind, ErrorKind::Lease);
    assert_eq!(
        runtime.write(data, &0u32.to_le_bytes()).unwrap_err().kind,
        ErrorKind::Lease
    );
    runtime.dispose().unwrap();
}

#[test]
fn shared_input_leases_allow_reads_but_forbid_mutation_across_two_native_streams() {
    let artifact = compiled(
        "kernel reader(in x Buffer<u32>,inout y Buffer<u32>){x gpu.index gpu.load drop y gpu.index y gpu.index gpu.load 1u32 gpu.add.wrap gpu.store}",
    );
    let fixture = Fixture::new();
    fixture.configure(18, 2);
    fixture.configure(19, 2);
    let mut runtime = fixture.runtime();
    let kernel = runtime.load_kernel(&artifact).unwrap();
    let first = runtime.create_stream().unwrap();
    let second = runtime.create_stream().unwrap();
    let input = runtime
        .upload(khan::gpu::GpuType::U32, &1u32.to_le_bytes())
        .unwrap();
    let a = runtime
        .upload(khan::gpu::GpuType::U32, &2u32.to_le_bytes())
        .unwrap();
    let b = runtime
        .upload(khan::gpu::GpuType::U32, &3u32.to_le_bytes())
        .unwrap();
    let one = runtime
        .submit(kernel, first, &[input, a], &[], 1, None)
        .unwrap();
    let two = runtime
        .submit(kernel, second, &[input, b], &[], 1, None)
        .unwrap();
    assert_eq!(runtime.inspect(input).unwrap().readers, 2);
    assert_eq!(runtime.read(input).unwrap(), 1u32.to_le_bytes());
    assert_eq!(
        runtime.write(input, &0u32.to_le_bytes()).unwrap_err().kind,
        ErrorKind::Lease
    );
    assert_eq!(runtime.free(input).unwrap_err().kind, ErrorKind::Lease);
    runtime.wait(one).unwrap();
    assert_eq!(runtime.inspect(input).unwrap().readers, 1);
    runtime.wait(two).unwrap();
    assert_eq!(runtime.inspect(input).unwrap().readers, 0);
    runtime.dispose().unwrap();
}

#[test]
fn closed_profile_and_descriptor_denials_never_enter_a_kernel_launch() {
    use khan::gpu::{self, GpuLimits, GpuType, NvidiaArchitecture, NvptxOptions, Schedule};
    let fixture = Fixture::new();
    let mut options = CudaOptions::experimental_ptx_jit();
    options.minimum_driver_version = 13000;
    assert_eq!(
        unsafe { CudaRuntime::load(fixture.path.to_str().unwrap(), options) }
            .err()
            .unwrap()
            .kind,
        ErrorKind::Unsupported
    );
    assert_eq!(fixture.calls(1), 0);
    fixture.configure(17, 1);
    assert_eq!(
        unsafe {
            CudaRuntime::load(
                fixture.path.to_str().unwrap(),
                CudaOptions::experimental_ptx_jit(),
            )
        }
        .err()
        .unwrap()
        .kind,
        ErrorKind::Unavailable
    );
    fixture.configure(17, 0);
    let mut runtime = fixture.runtime();
    assert_eq!(fixture.calls(17), 0x80);
    let checked = gpu::compile(
        INCREMENT,
        &GpuLimits::default(),
        &Schedule { workgroup_size: 64 },
    )
    .unwrap();
    let newer = gpu::emit_nvptx(
        &checked,
        &NvptxOptions {
            architecture: NvidiaArchitecture::Sm90,
        },
    )
    .unwrap()
    .compile_ptx(std::path::Path::new("llc"))
    .unwrap();
    assert_eq!(
        runtime.load_kernel(&newer).unwrap_err().kind,
        ErrorKind::Unsupported
    );
    assert_eq!(fixture.calls(3), 0);
    let artifact = compiled(INCREMENT);
    fixture.configure(24, -1);
    assert_eq!(
        runtime.load_kernel(&artifact).unwrap_err().kind,
        ErrorKind::Unsupported
    );
    assert_eq!(fixture.calls(3), 0);
    fixture.configure(24, 0);
    let kernel = runtime.load_kernel(&artifact).unwrap();
    let stream = runtime.create_stream().unwrap();
    let data = runtime.upload(GpuType::U32, &0u32.to_le_bytes()).unwrap();
    assert_eq!(
        runtime
            .submit(kernel, stream, &[], &[], 1, None)
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    assert_eq!(
        runtime
            .submit(kernel, stream, &[data], &[], 2, None)
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    assert_eq!(
        runtime
            .submit(kernel, stream, &[data], &[gpu::Scalar::U32(1)], 1, None)
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    fixture.configure(25, -1);
    assert_eq!(
        runtime
            .submit(kernel, stream, &[data], &[], 1, None)
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );
    fixture.configure(25, 0);
    let other = Fixture::new();
    let mut foreign = other.runtime();
    let foreign_buffer = foreign.upload(GpuType::U32, &0u32.to_le_bytes()).unwrap();
    assert_eq!(
        runtime
            .submit(kernel, stream, &[foreign_buffer], &[], 1, None)
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    assert_eq!(foreign.read(data).unwrap_err().kind, ErrorKind::Invalid);
    runtime.free(data).unwrap();
    assert_eq!(
        runtime
            .submit(kernel, stream, &[data], &[], 1, None)
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    assert_eq!(fixture.calls(16), 0);
    runtime.dispose().unwrap();
    foreign.dispose().unwrap();
}

#[test]
fn actual_empty_buffers_and_jobs_use_no_device_allocation_event_or_dispatch_and_obey_quotas() {
    let fixture = Fixture::new();
    let mut options = CudaOptions::experimental_ptx_jit();
    options.max_buffers = 1;
    options.max_streams = 1;
    options.max_jobs = 1;
    options.max_modules = 1;
    options.budget_bytes = 4;
    let mut runtime =
        unsafe { CudaRuntime::load(fixture.path.to_str().unwrap(), options) }.unwrap();
    let artifact = compiled(INCREMENT);
    let kernel = runtime.load_kernel(&artifact).unwrap();
    assert_eq!(runtime.load_kernel(&artifact).unwrap(), kernel);
    let stream = runtime.create_stream().unwrap();
    assert_eq!(runtime.create_stream().unwrap_err().kind, ErrorKind::Budget);
    let empty = runtime.upload(khan::gpu::GpuType::U32, &[]).unwrap();
    assert_eq!(
        runtime
            .upload(khan::gpu::GpuType::U32, &[])
            .unwrap_err()
            .kind,
        ErrorKind::Budget
    );
    let job = runtime
        .submit(kernel, stream, &[empty], &[], 0, None)
        .unwrap();
    assert_eq!(
        runtime
            .submit(kernel, stream, &[empty], &[], 0, None)
            .unwrap_err()
            .kind,
        ErrorKind::Budget
    );
    runtime.free(empty).unwrap();
    assert!(runtime.wait(job).unwrap().outputs[0].bytes.is_empty());
    assert_eq!(fixture.calls(5), 0);
    assert_eq!(fixture.calls(11), 0);
    assert_eq!(fixture.calls(16), 0);
    let data = runtime
        .upload(khan::gpu::GpuType::U32, &0u32.to_le_bytes())
        .unwrap();
    assert_eq!(
        runtime
            .submit(kernel, stream, &[data], &[], 1, None)
            .unwrap_err()
            .kind,
        ErrorKind::Budget
    );
    assert!(runtime.inspect(data).unwrap().validity);
    assert_eq!(fixture.calls(16), 0);
    runtime.dispose().unwrap();
}

#[test]
fn scalar_wire_bits_and_finite_domain_grant_are_checked_without_claiming_gpu_numerics() {
    use khan::{
        cuda::FiniteDomain,
        gpu::{GpuType, Scalar},
    };
    let artifact = compiled(
        "kernel float_copy(inout y Buffer<f32>,a f32){a drop y gpu.index y gpu.index gpu.load gpu.store}",
    );
    let fixture = Fixture::new();
    fixture.configure(22, 1);
    let mut runtime = fixture.runtime();
    let kernel = runtime.load_kernel(&artifact).unwrap();
    let stream = runtime.create_stream().unwrap();
    let data = runtime.upload(GpuType::F32, &0f32.to_le_bytes()).unwrap();
    assert_eq!(
        runtime
            .submit(kernel, stream, &[data], &[Scalar::F32(-0.)], 1, None)
            .unwrap_err()
            .kind,
        ErrorKind::Numeric
    );
    assert_eq!(
        runtime
            .submit(
                kernel,
                stream,
                &[data],
                &[Scalar::U32(0)],
                1,
                Some(FiniteDomain::CallerAssumedFinite)
            )
            .unwrap_err()
            .kind,
        ErrorKind::Invalid
    );
    assert_eq!(
        runtime
            .submit(
                kernel,
                stream,
                &[data],
                &[Scalar::F32(f32::NAN)],
                1,
                Some(FiniteDomain::CallerAssumedFinite)
            )
            .unwrap_err()
            .kind,
        ErrorKind::Numeric
    );
    fixture.configure(20, 1);
    let job = runtime
        .submit(
            kernel,
            stream,
            &[data],
            &[Scalar::F32(-0.)],
            1,
            Some(FiniteDomain::CallerAssumedFinite),
        )
        .unwrap();
    assert_eq!(fixture.calls(21) as u32, (-0f32).to_bits());
    assert_eq!(fixture.calls(18), 1);
    assert_eq!(fixture.calls(19), 64);
    assert_eq!(fixture.calls(20), 1);
    assert_eq!(runtime.wait(job).unwrap_err().kind, ErrorKind::Numeric);
    assert!(!runtime.inspect(data).unwrap().validity);
    assert!(!runtime.inspect(data).unwrap().writer);
    runtime.dispose().unwrap();
    let artifact = compiled(
        "kernel bool_parameter(inout y Buffer<u32>,flag bool){flag drop y gpu.index y gpu.index gpu.load 1u32 gpu.add.wrap gpu.store}",
    );
    let fixture = Fixture::new();
    fixture.configure(22, 1);
    let mut runtime = fixture.runtime();
    let kernel = runtime.load_kernel(&artifact).unwrap();
    let stream = runtime.create_stream().unwrap();
    let data = runtime.upload(GpuType::U32, &0u32.to_le_bytes()).unwrap();
    let job = runtime
        .submit(kernel, stream, &[data], &[Scalar::Bool(true)], 1, None)
        .unwrap();
    assert_eq!(fixture.calls(21), 1);
    runtime.wait(job).unwrap();
    runtime.dispose().unwrap();
}

#[test]
fn real_system_driver_availability_probe_is_explicit_and_never_dispatches() {
    match unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::experimental_ptx_jit()) } {
        Ok(mut runtime) => {
            println!(
                "Real driver context probe only, no PTX execution: {:?}",
                runtime.snapshot()
            );
            runtime.dispose().unwrap();
        }
        Err(error) => {
            println!("Real driver unavailable/unsupported; no GPU execution: {error}");
            assert!(matches!(
                error.kind,
                ErrorKind::Unavailable | ErrorKind::Unsupported | ErrorKind::Driver
            ));
            if error.kind == ErrorKind::Driver {
                assert!(error.driver_code.is_some());
            }
        }
    }
}

#[test]
fn identical_real_ptx_never_erases_distinct_checked_type_and_numeric_contracts() {
    let integer =
        compiled("kernel copy(inout y Buffer<u32>){y gpu.index y gpu.index gpu.load gpu.store}");
    let float =
        compiled("kernel copy(inout y Buffer<f32>){y gpu.index y gpu.index gpu.load gpu.store}");
    assert_eq!(
        integer.ptx_sha256(),
        float.ptx_sha256(),
        "actual optimizer produces byte-identical PTX for this type pair"
    );
    let fixture = Fixture::new();
    let mut runtime = fixture.runtime();
    let a = runtime.load_kernel(&integer).unwrap();
    let b = runtime.load_kernel(&float).unwrap();
    assert_ne!(
        a, b,
        "PTX hash alone does not bind the checked host type/domain contract"
    );
    let stream = runtime.create_stream().unwrap();
    let data = runtime
        .upload(khan::gpu::GpuType::F32, &0f32.to_le_bytes())
        .unwrap();
    assert_eq!(
        runtime
            .submit(b, stream, &[data], &[], 1, None)
            .unwrap_err()
            .kind,
        ErrorKind::Numeric
    );
    runtime.dispose().unwrap();
}
