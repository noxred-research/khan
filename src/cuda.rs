//! Explicit Linux x86_64 CUDA Driver experiment. No CUDA library is linked.
//! The native library, host and compiler are trusted; no hardware qualification is implied.
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Unavailable,
    Unsupported,
    Invalid,
    Budget,
    Driver,
    Lease,
    Quarantined,
    Bounds,
    Numeric,
    Canceled,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CudaError {
    pub kind: ErrorKind,
    pub operation: &'static str,
    pub driver_code: Option<i32>,
    pub detail: String,
}
impl fmt::Display for CudaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} (driver {:?})",
            self.operation, self.detail, self.driver_code
        )
    }
}
impl std::error::Error for CudaError {}
type Result<T> = std::result::Result<T, CudaError>;
fn error(kind: ErrorKind, operation: &'static str, detail: impl Into<String>) -> CudaError {
    CudaError {
        kind,
        operation,
        driver_code: None,
        detail: detail.into(),
    }
}
fn checked(code: i32, operation: &'static str) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(CudaError {
            kind: ErrorKind::Driver,
            operation,
            driver_code: Some(code),
            detail: "original CUDA Driver result".into(),
        })
    }
}

struct OwnerNamespace {
    next: AtomicU64,
}
impl OwnerNamespace {
    fn reserve(&self) -> Result<u64> {
        // Zero is terminal, never an owner. MAX is issued once, then retires the namespace.
        // Atomic reservation orders identities; no unrelated memory publication is required.
        self.next
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
                (next != 0).then(|| next.checked_add(1).unwrap_or(0))
            })
            .map_err(|_| {
                error(
                    ErrorKind::Budget,
                    "owner-identity",
                    "CUDA owner namespace exhausted permanently",
                )
            })
    }
}
static OWNERS: OwnerNamespace = OwnerNamespace {
    next: AtomicU64::new(1),
};

#[cfg(test)]
mod owner_namespace_tests {
    use super::*;
    use std::{collections::BTreeSet, sync::Arc, thread};

    #[test]
    fn final_owner_is_reserved_once_then_exhaustion_remains_terminal() {
        let owners = OwnerNamespace {
            next: AtomicU64::new(u64::MAX),
        };
        assert_eq!(owners.reserve().unwrap(), u64::MAX);
        for _ in 0..8 {
            let failure = owners.reserve().unwrap_err();
            assert_eq!(failure.kind, ErrorKind::Budget);
            assert_eq!(failure.operation, "owner-identity");
            assert_eq!(failure.driver_code, None);
        }
    }

    #[test]
    fn concurrent_reservations_never_wrap_or_reuse_retired_owner_ids() {
        let first = u64::MAX - 255;
        let owners = Arc::new(OwnerNamespace {
            next: AtomicU64::new(first),
        });
        let workers: Vec<_> = (0..64)
            .map(|_| {
                let owners = Arc::clone(&owners);
                thread::spawn(move || (0..8).map(|_| owners.reserve()).collect::<Vec<_>>())
            })
            .collect();
        let observations: Vec<_> = workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect();
        let reserved: Vec<_> = observations
            .iter()
            .filter_map(|result| result.as_ref().ok().copied())
            .collect();
        assert_eq!(reserved.len(), 256);
        assert_eq!(
            reserved.iter().copied().collect::<BTreeSet<_>>(),
            (first..=u64::MAX).collect()
        );
        assert_eq!(
            observations.iter().filter(|result| result.is_err()).count(),
            256
        );
        for failure in observations
            .iter()
            .filter_map(|result| result.as_ref().err())
        {
            assert_eq!(failure.kind, ErrorKind::Budget);
        }
        assert_eq!(owners.reserve().unwrap_err().kind, ErrorKind::Budget);
    }
}
#[derive(Clone, Debug)]
pub struct CudaOptions {
    pub allow_driver_jit: bool,
    pub allow_native_images: bool,
    pub device_ordinal: i32,
    pub minimum_driver_version: i32,
    pub budget_bytes: usize,
    pub max_buffers: usize,
    pub max_streams: usize,
    pub max_jobs: usize,
    pub max_modules: usize,
}
impl CudaOptions {
    pub fn experimental_ptx_jit() -> Self {
        Self {
            allow_driver_jit: true,
            allow_native_images: false,
            device_ordinal: 0,
            minimum_driver_version: 12080,
            budget_bytes: 16 * 1024 * 1024,
            max_buffers: 4096,
            max_streams: 8,
            max_jobs: 32,
            max_modules: 32,
        }
    }
    /// Native images only: this grant never enables the PTX driver-JIT route.
    pub fn native_aot() -> Self {
        Self {
            allow_driver_jit: false,
            allow_native_images: true,
            minimum_driver_version: 12090,
            ..Self::experimental_ptx_jit()
        }
    }
    fn validate(&self) -> Result<()> {
        if !self.allow_driver_jit && !self.allow_native_images {
            return Err(error(
                ErrorKind::Unsupported,
                "options",
                "native images or experimental PTX driver JIT must be explicitly enabled",
            ));
        }
        if self.device_ordinal < 0
            || self.minimum_driver_version < 12080
            || self.budget_bytes == 0
            || self.budget_bytes > 16 * 1024 * 1024
            || self.max_buffers == 0
            || self.max_buffers > 4096
            || self.max_streams == 0
            || self.max_streams > 64
            || self.max_jobs == 0
            || self.max_jobs > 256
            || self.max_modules == 0
            || self.max_modules > 64
        {
            return Err(error(
                ErrorKind::Invalid,
                "options",
                "invalid bounded experimental driver profile",
            ));
        }
        Ok(())
    }
}

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod platform {
    use super::*;
    use crate::gpu::{
        Access, CompiledCubinArtifact, CompiledPtxArtifact, CudaImagePackage, GpuType,
        NvptxArtifact, NvptxParameterKind, Scalar,
    };
    use crate::gpu_native_collective::{CompiledNativeProgram, FaultClass};
    use std::{
        collections::BTreeMap,
        ffi::{CStr, CString, c_char, c_void},
        marker::PhantomData,
        ptr,
        rc::Rc,
    };
    type Handle = *mut c_void;
    #[link(name = "dl")]
    unsafe extern "C" {
        fn dlopen(name: *const c_char, flags: i32) -> Handle;
        fn dlsym(lib: Handle, name: *const c_char) -> Handle;
        fn dlclose(lib: Handle) -> i32;
        fn dlerror() -> *const c_char;
    }
    struct Library {
        handle: Handle,
        retain: bool,
    }
    impl Drop for Library {
        fn drop(&mut self) {
            if !self.retain {
                unsafe {
                    dlclose(self.handle);
                }
            }
        }
    }
    fn loader_error() -> String {
        let p = unsafe { dlerror() };
        if p.is_null() {
            "dynamic CUDA loader unavailable".into()
        } else {
            unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
        }
    }
    struct Api {
        library: Library,
        init: unsafe extern "C" fn(u32) -> i32,
        version: unsafe extern "C" fn(*mut i32) -> i32,
        count: unsafe extern "C" fn(*mut i32) -> i32,
        device: unsafe extern "C" fn(*mut i32, i32) -> i32,
        attribute: unsafe extern "C" fn(*mut i32, i32, i32) -> i32,
        create: unsafe extern "C" fn(*mut Handle, u32, i32) -> i32,
        destroy: unsafe extern "C" fn(Handle) -> i32,
        current: unsafe extern "C" fn(*mut Handle) -> i32,
        pop_current: unsafe extern "C" fn(*mut Handle) -> i32,
        set_current: unsafe extern "C" fn(Handle) -> i32,
        alloc: unsafe extern "C" fn(*mut u64, usize) -> i32,
        free: unsafe extern "C" fn(u64) -> i32,
        htod: unsafe extern "C" fn(u64, *const c_void, usize) -> i32,
        dtoh: unsafe extern "C" fn(*mut c_void, u64, usize) -> i32,
        stream_create: unsafe extern "C" fn(*mut Handle, u32) -> i32,
        stream_destroy: unsafe extern "C" fn(Handle) -> i32,
        module_load: unsafe extern "C" fn(*mut Handle, *const c_void) -> i32,
        module_unload: unsafe extern "C" fn(Handle) -> i32,
        function: unsafe extern "C" fn(*mut Handle, Handle, *const c_char) -> i32,
        event_create: unsafe extern "C" fn(*mut Handle, u32) -> i32,
        event_record: unsafe extern "C" fn(Handle, Handle) -> i32,
        event_query: unsafe extern "C" fn(Handle) -> i32,
        event_wait: unsafe extern "C" fn(Handle) -> i32,
        event_destroy: unsafe extern "C" fn(Handle) -> i32,
        launch: unsafe extern "C" fn(
            Handle,
            u32,
            u32,
            u32,
            u32,
            u32,
            u32,
            u32,
            Handle,
            *mut *mut c_void,
            *mut *mut c_void,
        ) -> i32,
    }
    impl Api {
        unsafe fn load(path: &str) -> Result<Self> {
            let name = CString::new(path)
                .map_err(|_| error(ErrorKind::Invalid, "dlopen", "driver path contains NUL"))?;
            let handle = unsafe { dlopen(name.as_ptr(), 2) };
            if handle.is_null() {
                return Err(error(ErrorKind::Unavailable, "dlopen", loader_error()));
            }
            let library = Library {
                handle,
                retain: false,
            };
            macro_rules! symbol {
                ($name:literal,$ty:ty) => {{
                    let name = CString::new($name).unwrap();
                    let address = unsafe { dlsym(handle, name.as_ptr()) };
                    if address.is_null() {
                        return Err(error(
                            ErrorKind::Unavailable,
                            "dlsym",
                            concat!("missing CUDA symbol ", $name),
                        ));
                    }
                    unsafe { std::mem::transmute::<Handle, $ty>(address) }
                }};
            }
            Ok(Self {
                init: symbol!("cuInit", unsafe extern "C" fn(u32) -> i32),
                version: symbol!("cuDriverGetVersion", unsafe extern "C" fn(*mut i32) -> i32),
                count: symbol!("cuDeviceGetCount", unsafe extern "C" fn(*mut i32) -> i32),
                device: symbol!("cuDeviceGet", unsafe extern "C" fn(*mut i32, i32) -> i32),
                attribute: symbol!(
                    "cuDeviceGetAttribute",
                    unsafe extern "C" fn(*mut i32, i32, i32) -> i32
                ),
                create: symbol!(
                    "cuCtxCreate_v2",
                    unsafe extern "C" fn(*mut Handle, u32, i32) -> i32
                ),
                destroy: symbol!("cuCtxDestroy_v2", unsafe extern "C" fn(Handle) -> i32),
                current: symbol!("cuCtxGetCurrent", unsafe extern "C" fn(*mut Handle) -> i32),
                pop_current: symbol!(
                    "cuCtxPopCurrent_v2",
                    unsafe extern "C" fn(*mut Handle) -> i32
                ),
                set_current: symbol!("cuCtxSetCurrent", unsafe extern "C" fn(Handle) -> i32),
                alloc: symbol!(
                    "cuMemAlloc_v2",
                    unsafe extern "C" fn(*mut u64, usize) -> i32
                ),
                free: symbol!("cuMemFree_v2", unsafe extern "C" fn(u64) -> i32),
                htod: symbol!(
                    "cuMemcpyHtoD_v2",
                    unsafe extern "C" fn(u64, *const c_void, usize) -> i32
                ),
                dtoh: symbol!(
                    "cuMemcpyDtoH_v2",
                    unsafe extern "C" fn(*mut c_void, u64, usize) -> i32
                ),
                stream_create: symbol!(
                    "cuStreamCreate",
                    unsafe extern "C" fn(*mut Handle, u32) -> i32
                ),
                stream_destroy: symbol!("cuStreamDestroy_v2", unsafe extern "C" fn(Handle) -> i32),
                module_load: symbol!(
                    "cuModuleLoadData",
                    unsafe extern "C" fn(*mut Handle, *const c_void) -> i32
                ),
                module_unload: symbol!("cuModuleUnload", unsafe extern "C" fn(Handle) -> i32),
                function: symbol!(
                    "cuModuleGetFunction",
                    unsafe extern "C" fn(*mut Handle, Handle, *const c_char) -> i32
                ),
                event_create: symbol!(
                    "cuEventCreate",
                    unsafe extern "C" fn(*mut Handle, u32) -> i32
                ),
                event_record: symbol!("cuEventRecord", unsafe extern "C" fn(Handle, Handle) -> i32),
                event_query: symbol!("cuEventQuery", unsafe extern "C" fn(Handle) -> i32),
                event_wait: symbol!("cuEventSynchronize", unsafe extern "C" fn(Handle) -> i32),
                event_destroy: symbol!("cuEventDestroy_v2", unsafe extern "C" fn(Handle) -> i32),
                launch: symbol!(
                    "cuLaunchKernel",
                    unsafe extern "C" fn(
                        Handle,
                        u32,
                        u32,
                        u32,
                        u32,
                        u32,
                        u32,
                        u32,
                        Handle,
                        *mut *mut c_void,
                        *mut *mut c_void,
                    ) -> i32
                ),
                library,
            })
        }
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum RuntimeState {
        Active,
        Quarantined,
        Disposed,
    }
    #[derive(Clone, Debug)]
    pub struct RuntimeSnapshot {
        pub state: RuntimeState,
        pub driver_version: i32,
        pub compute_capability: (i32, i32),
        pub allocated_bytes: usize,
        pub buffers: usize,
        pub streams: usize,
        pub pending_jobs: usize,
        pub modules: usize,
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Buffer {
        owner: u64,
        id: u64,
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Stream {
        owner: u64,
        id: u64,
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Kernel {
        owner: u64,
        id: u64,
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct Job {
        owner: u64,
        id: u64,
    }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum FiniteDomain {
        CallerAssumedFinite,
    }
    #[derive(Clone, Debug)]
    pub struct Output {
        pub name: String,
        pub element: GpuType,
        pub bytes: Vec<u8>,
    }
    #[derive(Clone, Debug)]
    pub struct JobOutput {
        pub ptx_sha256: String,
        pub cubin_sha256: Option<String>,
        pub outputs: Vec<Output>,
        /// Set for a native collective/tile job (`ptx_sha256` then holds the program digest).
        pub collective: Option<CollectiveReport>,
    }
    #[derive(Clone, Debug)]
    pub struct BufferSnapshot {
        pub element: Option<GpuType>,
        pub length: usize,
        pub validity: bool,
        pub readers: usize,
        pub writer: bool,
    }
    /// Kernels of one sealed collective program, loaded on one device generation.
    #[derive(Clone, Debug)]
    pub struct CollectiveKernels {
        owner: u64,
        program_sha256: String,
        kernels: Vec<Kernel>,
    }
    /// Device and driver facts used for schedule selection and cache identity.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct DeviceIdentity {
        pub name: String,
        pub compute_capability: (i32, i32),
        pub driver_version: i32,
        pub multiprocessors: u32,
        pub max_threads_per_block: u32,
        pub max_shared_bytes_per_block: u32,
    }
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct CollectiveReport {
        pub program_sha256: String,
        pub cubin_sha256: Vec<String>,
        pub passes: usize,
    }
    struct Allocation {
        pointer: u64,
        bytes: usize,
        element: Option<GpuType>,
        valid: bool,
        /// Holds f32 bit patterns that may be NaN or infinity. Only bit-preserving
        /// collective programs, which fault on such elements, may consume it.
        raw_f32: bool,
        readers: usize,
        writer: Option<u64>,
    }
    enum ModuleImage {
        Ptx(CString),
        Cubin(std::sync::Arc<[u8]>),
    }
    impl ModuleImage {
        fn as_ptr(&self) -> *const c_void {
            match self {
                Self::Ptx(ptx) => ptx.as_ptr().cast(),
                Self::Cubin(cubin) => cubin.as_ptr().cast(),
            }
        }
    }
    struct Module {
        handle: Handle,
        function: Handle,
        artifact: NvptxArtifact,
        _image: ModuleImage,
        sha256: String,
        ptx_sha256: String,
        cubin_sha256: Option<String>,
    }
    struct Submission {
        event: Handle,
        stream: u64,
        kernel: u64,
        bindings: Vec<(u64, Access)>,
        fault: Option<u64>,
        length: u32,
        canceled: bool,
        quarantine: Option<CudaError>,
        /// Present for a native collective/tile program: its report, fault protocol and private
        /// allocations (scratch and the fault word), all owned until collection.
        collective: Option<CollectiveJob>,
    }
    struct CollectiveJob {
        program_sha256: String,
        cubin_sha256: Vec<String>,
        passes: usize,
        fault: Option<(FaultClass, u32)>,
        fault_buffer: u64,
        private: Vec<u64>,
    }
    pub struct CudaRuntime {
        api: Api,
        context: Handle,
        state: RuntimeState,
        driver_version: i32,
        capability: (i32, i32),
        device: i32,
        options: CudaOptions,
        owner: u64,
        next: u64,
        allocated: usize,
        /// Successful `cuMemAlloc_v2` and `cuMemFree_v2` calls: teardown must leave them equal.
        device_allocations: u64,
        device_frees: u64,
        buffers: BTreeMap<u64, Allocation>,
        streams: BTreeMap<u64, Handle>,
        modules: BTreeMap<u64, Module>,
        jobs: BTreeMap<u64, Submission>,
        _thread_bound: PhantomData<Rc<()>>,
    }
    impl CudaRuntime {
        /// # Safety
        /// `path` must name a trusted ABI-compatible CUDA Driver library. Loading it executes native code.
        /// Linux x86_64 supports explicit native-image and experimental PTX-JIT grants.
        pub unsafe fn load(path: &str, options: CudaOptions) -> Result<Self> {
            unsafe { Self::load_in_namespace(path, options, &OWNERS) }
        }
        unsafe fn load_in_namespace(
            path: &str,
            options: CudaOptions,
            owners: &OwnerNamespace,
        ) -> Result<Self> {
            options.validate()?;
            let owner = owners.reserve()?;
            let mut api = unsafe { Api::load(path) }?;
            checked(unsafe { (api.init)(0) }, "cuInit")?;
            let mut version = 0;
            checked(unsafe { (api.version)(&mut version) }, "cuDriverGetVersion")?;
            if version < options.minimum_driver_version {
                return Err(error(
                    ErrorKind::Unsupported,
                    "driver-profile",
                    "driver older than explicitly requested minimum",
                ));
            }
            let mut count = 0;
            checked(unsafe { (api.count)(&mut count) }, "cuDeviceGetCount")?;
            if options.device_ordinal >= count {
                return Err(error(
                    ErrorKind::Unavailable,
                    "device-profile",
                    "requested CUDA device unavailable",
                ));
            }
            let mut device = 0;
            checked(
                unsafe { (api.device)(&mut device, options.device_ordinal) },
                "cuDeviceGet",
            )?;
            let mut major = 0;
            let mut minor = 0;
            checked(
                unsafe { (api.attribute)(&mut major, 75, device) },
                "cuDeviceGetAttribute",
            )?;
            checked(
                unsafe { (api.attribute)(&mut minor, 76, device) },
                "cuDeviceGetAttribute",
            )?;
            let mut previous = ptr::null_mut();
            checked(unsafe { (api.current)(&mut previous) }, "cuCtxGetCurrent")?;
            // CU_CTX_SYNC_MEMOPS: owned host transfer bytes cannot outlive a nominally synchronous copy.
            let mut context = ptr::null_mut();
            checked(
                unsafe { (api.create)(&mut context, 0x80, device) },
                "cuCtxCreate_v2",
            )?;
            if context.is_null() {
                return Err(error(
                    ErrorKind::Invalid,
                    "cuCtxCreate_v2",
                    "driver returned null context",
                ));
            }
            let mut popped = ptr::null_mut();
            let restored = (|| {
                checked(
                    unsafe { (api.pop_current)(&mut popped) },
                    "cuCtxPopCurrent_v2",
                )?;
                if popped != context {
                    return Err(error(
                        ErrorKind::Invalid,
                        "cuCtxPopCurrent_v2",
                        "driver popped an unexpected context",
                    ));
                }
                let mut actual = ptr::null_mut();
                checked(unsafe { (api.current)(&mut actual) }, "cuCtxGetCurrent")?;
                if actual != previous {
                    return Err(error(
                        ErrorKind::Invalid,
                        "cuCtxPopCurrent_v2",
                        "ambient context was not restored",
                    ));
                }
                Ok(())
            })();
            if let Err(failure) = restored {
                if unsafe { (api.destroy)(context) } != 0 {
                    api.library.retain = true;
                }
                return Err(failure);
            }
            Ok(Self {
                api,
                context,
                state: RuntimeState::Active,
                driver_version: version,
                capability: (major, minor),
                device,
                options,
                owner,
                next: 1,
                allocated: 0,
                device_allocations: 0,
                device_frees: 0,
                buffers: BTreeMap::new(),
                streams: BTreeMap::new(),
                modules: BTreeMap::new(),
                jobs: BTreeMap::new(),
                _thread_bound: PhantomData,
            })
        }
        /// Device facts that schedule selection and the tuning cache bind to: the driver's
        /// device name plus attribute queries. The name symbol is resolved at call time so a
        /// driver (or test double) without it fails here, not at load.
        pub fn device_identity(&self) -> Result<DeviceIdentity> {
            self.active()?;
            let name = CString::new("cuDeviceGetName").unwrap();
            let address = unsafe { dlsym(self.api.library.handle, name.as_ptr()) };
            if address.is_null() {
                return Err(error(
                    ErrorKind::Unavailable,
                    "dlsym",
                    "missing CUDA symbol cuDeviceGetName",
                ));
            }
            let get_name = unsafe {
                std::mem::transmute::<Handle, unsafe extern "C" fn(*mut c_char, i32, i32) -> i32>(
                    address,
                )
            };
            let mut text = [0 as c_char; 256];
            checked(
                unsafe { get_name(text.as_mut_ptr(), text.len() as i32, self.device) },
                "cuDeviceGetName",
            )?;
            let text = unsafe { std::ffi::CStr::from_ptr(text.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            let attribute = |id| -> Result<u32> {
                let mut value = 0;
                checked(
                    unsafe { (self.api.attribute)(&mut value, id, self.device) },
                    "cuDeviceGetAttribute",
                )?;
                u32::try_from(value)
                    .map_err(|_| error(ErrorKind::Invalid, "cuDeviceGetAttribute", "negative"))
            };
            Ok(DeviceIdentity {
                name: text,
                compute_capability: self.capability,
                driver_version: self.driver_version,
                multiprocessors: attribute(16)?,
                max_threads_per_block: attribute(1)?,
                max_shared_bytes_per_block: attribute(8)?,
            })
        }
        pub fn snapshot(&self) -> RuntimeSnapshot {
            RuntimeSnapshot {
                state: self.state,
                driver_version: self.driver_version,
                compute_capability: self.capability,
                allocated_bytes: self.allocated,
                buffers: self.buffers.len(),
                streams: self.streams.len(),
                pending_jobs: self.jobs.len(),
                modules: self.modules.len(),
            }
        }
        /// Device allocations made and explicitly freed over the runtime's life. After `dispose` they are
        /// equal: teardown frees every allocation itself instead of leaving it to context destruction.
        pub fn device_ledger(&self) -> (u64, u64) {
            (self.device_allocations, self.device_frees)
        }
        fn quarantine(&mut self, failure: CudaError) {
            self.state = RuntimeState::Quarantined;
            for job in self.jobs.values_mut() {
                job.quarantine = Some(failure.clone());
                for (id, access) in &job.bindings {
                    if *access == Access::InOut {
                        self.buffers.get_mut(id).unwrap().valid = false;
                    }
                }
            }
        }
        fn active(&self) -> Result<()> {
            if self.state == RuntimeState::Active {
                Ok(())
            } else {
                Err(error(
                    ErrorKind::Quarantined,
                    "runtime",
                    "runtime is disposed or quarantined",
                ))
            }
        }
        fn in_context<T>(&mut self, action: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
            self.active()?;
            let mut previous = ptr::null_mut();
            if let Err(failure) = checked(
                unsafe { (self.api.current)(&mut previous) },
                "cuCtxGetCurrent",
            ) {
                self.quarantine(failure.clone());
                return Err(failure);
            }
            if let Err(failure) = checked(
                unsafe { (self.api.set_current)(self.context) },
                "cuCtxSetCurrent",
            ) {
                self.quarantine(failure.clone());
                return Err(failure);
            }
            let result = action(self);
            let restored = checked(
                unsafe { (self.api.set_current)(previous) },
                "cuCtxSetCurrent",
            );
            if let Err(failure) = &restored {
                self.quarantine(failure.clone());
            }
            if let Err(failure) = &result
                && failure.driver_code.is_some()
            {
                self.quarantine(failure.clone());
            }
            match result {
                Err(original) => Err(original),
                Ok(value) => restored.map(|()| value),
            }
        }
        fn id(&mut self) -> Result<u64> {
            let id = self.next;
            self.next = self.next.checked_add(1).ok_or_else(|| {
                error(ErrorKind::Budget, "identity", "resource identity exhausted")
            })?;
            Ok(id)
        }
        fn allocation(&self, buffer: Buffer) -> Result<&Allocation> {
            if buffer.owner != self.owner {
                return Err(error(
                    ErrorKind::Invalid,
                    "buffer",
                    "foreign device-generation buffer",
                ));
            }
            self.buffers
                .get(&buffer.id)
                .ok_or_else(|| error(ErrorKind::Invalid, "buffer", "stale or freed buffer"))
        }
        fn allocate(&mut self, bytes: usize, element: Option<GpuType>) -> Result<u64> {
            if self.buffers.len() >= self.options.max_buffers
                || bytes > self.options.budget_bytes.saturating_sub(self.allocated)
            {
                return Err(error(
                    ErrorKind::Budget,
                    "allocation",
                    "live allocation budget exhausted",
                ));
            }
            let id = self.id()?;
            let mut pointer = 0;
            if bytes != 0 {
                checked(
                    unsafe { (self.api.alloc)(&mut pointer, bytes) },
                    "cuMemAlloc_v2",
                )?;
                self.device_allocations += 1;
                let end = pointer.checked_add(bytes as u64);
                if pointer == 0
                    || end.is_none()
                    || self.buffers.values().any(|b| {
                        b.pointer != 0
                            && pointer < b.pointer + b.bytes as u64
                            && b.pointer < end.unwrap()
                    })
                {
                    // Never claim or free a pointer overlapping somebody else's allocation.
                    return Err(error(
                        ErrorKind::Invalid,
                        "allocation",
                        "driver returned null, overflowing or aliased physical allocation",
                    ));
                }
            }
            self.allocated += bytes;
            self.buffers.insert(
                id,
                Allocation {
                    pointer,
                    bytes,
                    element,
                    valid: false,
                    raw_f32: false,
                    readers: 0,
                    writer: None,
                },
            );
            Ok(id)
        }
        fn finite(element: GpuType, bytes: &[u8]) -> bool {
            element != GpuType::F32
                || bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|word| f32::from_le_bytes(*word).is_finite())
        }
        pub fn upload(&mut self, element: GpuType, bytes: &[u8]) -> Result<Buffer> {
            if !matches!(element, GpuType::F32 | GpuType::I32 | GpuType::U32) {
                return Err(error(
                    ErrorKind::Unsupported,
                    "upload",
                    "storage requires f32/i32/u32",
                ));
            }
            if !bytes.len().is_multiple_of(4) {
                return Err(error(
                    ErrorKind::Invalid,
                    "upload",
                    "typed storage byte length must be divisible by four",
                ));
            }
            if !Self::finite(element, bytes) {
                return Err(error(
                    ErrorKind::Numeric,
                    "upload",
                    "f32 upload must be finite",
                ));
            }
            self.upload_unchecked(element, bytes)
        }
        fn upload_unchecked(&mut self, element: GpuType, bytes: &[u8]) -> Result<Buffer> {
            self.in_context(|this| {
                let id = this.allocate(bytes.len(), Some(element))?;
                let pointer = this.buffers[&id].pointer;
                if !bytes.is_empty() {
                    checked(
                        unsafe { (this.api.htod)(pointer, bytes.as_ptr().cast(), bytes.len()) },
                        "cuMemcpyHtoD_v2",
                    )?;
                }
                this.buffers.get_mut(&id).unwrap().valid = true;
                Ok(Buffer {
                    owner: this.owner,
                    id,
                })
            })
        }
        /// Upload f32 storage without the finite check, for bit-preserving collective
        /// programs that fault on NaN/infinity. Elementwise kernels reject these buffers.
        pub fn upload_f32_bit_patterns(&mut self, bytes: &[u8]) -> Result<Buffer> {
            if !bytes.len().is_multiple_of(4) {
                return Err(error(
                    ErrorKind::Invalid,
                    "upload",
                    "typed storage byte length must be divisible by four",
                ));
            }
            let buffer = self.upload_unchecked(GpuType::F32, bytes)?;
            self.buffers.get_mut(&buffer.id).unwrap().raw_f32 = true;
            Ok(buffer)
        }
        pub fn inspect(&self, buffer: Buffer) -> Result<BufferSnapshot> {
            let b = self.allocation(buffer)?;
            Ok(BufferSnapshot {
                element: b.element,
                length: b.bytes / 4,
                validity: b.valid,
                readers: b.readers,
                writer: b.writer.is_some(),
            })
        }
        pub fn write(&mut self, buffer: Buffer, bytes: &[u8]) -> Result<()> {
            self.active()?;
            let b = self.allocation(buffer)?;
            if b.readers != 0 || b.writer.is_some() {
                return Err(error(
                    ErrorKind::Lease,
                    "write",
                    "buffer retained by outstanding submission",
                ));
            }
            if b.bytes != bytes.len() {
                return Err(error(
                    ErrorKind::Invalid,
                    "write",
                    "full typed reinitialization requires exact bytes",
                ));
            }
            if !Self::finite(
                b.element
                    .ok_or_else(|| error(ErrorKind::Invalid, "write", "private allocation"))?,
                bytes,
            ) {
                return Err(error(
                    ErrorKind::Numeric,
                    "write",
                    "f32 upload must be finite",
                ));
            }
            self.in_context(|this| {
                let pointer = this.buffers[&buffer.id].pointer;
                this.buffers.get_mut(&buffer.id).unwrap().valid = false;
                if !bytes.is_empty() {
                    checked(
                        unsafe { (this.api.htod)(pointer, bytes.as_ptr().cast(), bytes.len()) },
                        "cuMemcpyHtoD_v2",
                    )?;
                }
                this.buffers.get_mut(&buffer.id).unwrap().valid = true;
                Ok(())
            })
        }
        pub fn read(&mut self, buffer: Buffer) -> Result<Vec<u8>> {
            self.active()?;
            let b = self.allocation(buffer)?;
            if b.writer.is_some() {
                return Err(error(
                    ErrorKind::Lease,
                    "read",
                    "outstanding exclusive submission lease",
                ));
            }
            if !b.valid {
                return Err(error(
                    ErrorKind::Invalid,
                    "read",
                    "buffer output is invalid",
                ));
            }
            self.in_context(|this| {
                let b = &this.buffers[&buffer.id];
                let mut bytes = vec![0; b.bytes];
                if !bytes.is_empty() {
                    checked(
                        unsafe { (this.api.dtoh)(bytes.as_mut_ptr().cast(), b.pointer, b.bytes) },
                        "cuMemcpyDtoH_v2",
                    )?;
                }
                if !Self::finite(b.element.unwrap(), &bytes) {
                    this.buffers.get_mut(&buffer.id).unwrap().valid = false;
                    return Err(error(ErrorKind::Numeric, "read", "nonfinite f32 readback"));
                }
                Ok(bytes)
            })
        }
        pub fn free(&mut self, buffer: Buffer) -> Result<()> {
            self.active()?;
            let b = self.allocation(buffer)?;
            if b.writer.is_some() || b.readers != 0 {
                return Err(error(
                    ErrorKind::Lease,
                    "free",
                    "allocation retained by outstanding submission",
                ));
            }
            self.in_context(|this| {
                let b = &this.buffers[&buffer.id];
                if b.pointer != 0 {
                    checked(unsafe { (this.api.free)(b.pointer) }, "cuMemFree_v2")?;
                    this.device_frees += 1;
                }
                this.allocated -= b.bytes;
                this.buffers.remove(&buffer.id);
                Ok(())
            })
        }
        pub fn create_stream(&mut self) -> Result<Stream> {
            self.in_context(|this| {
                if this.streams.len() >= this.options.max_streams {
                    return Err(error(
                        ErrorKind::Budget,
                        "stream",
                        "stream budget exhausted",
                    ));
                }
                let id = this.id()?;
                let mut handle = ptr::null_mut();
                checked(
                    unsafe { (this.api.stream_create)(&mut handle, 1) },
                    "cuStreamCreate",
                )?;
                if handle.is_null() || this.streams.values().any(|s| *s == handle) {
                    return Err(error(
                        ErrorKind::Invalid,
                        "stream",
                        "driver returned null or duplicate stream",
                    ));
                }
                this.streams.insert(id, handle);
                Ok(Stream {
                    owner: this.owner,
                    id,
                })
            })
        }
        fn stream(&self, stream: Stream) -> Result<Handle> {
            if stream.owner != self.owner {
                return Err(error(
                    ErrorKind::Invalid,
                    "stream",
                    "foreign device-generation stream",
                ));
            }
            self.streams
                .get(&stream.id)
                .copied()
                .ok_or_else(|| error(ErrorKind::Invalid, "stream", "stale stream"))
        }
        pub fn destroy_stream(&mut self, stream: Stream) -> Result<()> {
            self.active()?;
            let handle = self.stream(stream)?;
            if self.jobs.values().any(|job| job.stream == stream.id) {
                return Err(error(
                    ErrorKind::Lease,
                    "stream",
                    "stream retained by outstanding submission",
                ));
            }
            self.in_context(|this| {
                checked(
                    unsafe { (this.api.stream_destroy)(handle) },
                    "cuStreamDestroy_v2",
                )?;
                this.streams.remove(&stream.id);
                Ok(())
            })
        }
        /// Load only the sealed result of the shared checked LLVM-to-PTX compiler path.
        /// The PTX JIT route and its conservative minimum driver are explicit options.
        pub fn load_kernel(&mut self, compiled: &CompiledPtxArtifact) -> Result<Kernel> {
            self.active()?;
            if !self.options.allow_driver_jit {
                return Err(error(
                    ErrorKind::Unsupported,
                    "module",
                    "PTX driver JIT is not granted",
                ));
            }
            let artifact = compiled.artifact();
            let target = artifact.architecture().compute_capability();
            if self.capability < (target.0 as i32, target.1 as i32) {
                return Err(error(
                    ErrorKind::Unsupported,
                    "architecture",
                    "requested base NVIDIA architecture exceeds device capability",
                ));
            }
            if compiled.ptx().len() > 1_048_576 {
                return Err(error(
                    ErrorKind::Budget,
                    "module",
                    "PTX byte budget exhausted",
                ));
            }
            self.load_module(
                artifact,
                || {
                    CString::new(compiled.ptx())
                        .map(ModuleImage::Ptx)
                        .map_err(|_| error(ErrorKind::Invalid, "module", "PTX contains NUL"))
                },
                compiled.ptx_sha256(),
                compiled.ptx_sha256(),
                None,
            )
        }
        /// Load native SASS only. A missing/incompatible cubin is never replaced by PTX.
        pub fn load_native_kernel(&mut self, compiled: &CompiledCubinArtifact) -> Result<Kernel> {
            self.active()?;
            if !self.options.allow_native_images {
                return Err(error(
                    ErrorKind::Unsupported,
                    "module",
                    "native CUDA images are not granted",
                ));
            }
            let target = compiled.artifact().architecture().compute_capability();
            if self.capability.0 != target.0 as i32 || self.capability.1 < target.1 as i32 {
                return Err(error(
                    ErrorKind::Unsupported,
                    "architecture",
                    "no compatible same-major native image; PTX fallback forbidden",
                ));
            }
            self.load_module(
                compiled.artifact(),
                || Ok(ModuleImage::Cubin(compiled.retained_cubin())),
                compiled.cubin_sha256(),
                compiled.ptx_sha256(),
                Some(compiled.cubin_sha256()),
            )
        }
        pub fn load_native_package(
            &mut self,
            package: &CudaImagePackage,
            expected: &NvptxArtifact,
        ) -> Result<Kernel> {
            self.active()?;
            if self.capability.0 < 0 || self.capability.1 < 0 {
                return Err(error(
                    ErrorKind::Invalid,
                    "architecture",
                    "invalid device capability",
                ));
            }
            let selected = package
                .select(
                    (self.capability.0 as u32, self.capability.1 as u32),
                    expected,
                )
                .map_err(|e| error(ErrorKind::Unsupported, "native-package", e.to_string()))?;
            self.load_native_kernel(selected)
        }
        /// Load every real cubin of one sealed collective program. There is no PTX
        /// fallback; each module is bound to the program's pinned image digest.
        pub fn load_native_collective(
            &mut self,
            program: &CompiledNativeProgram,
        ) -> Result<CollectiveKernels> {
            let kernels = program
                .images()
                .iter()
                .map(|image| self.load_native_kernel(image))
                .collect::<Result<Vec<_>>>()?;
            Ok(CollectiveKernels {
                owner: self.owner,
                program_sha256: program.sha256().into(),
                kernels,
            })
        }
        /// Run every pass of a sealed collective program in stream order and wait
        /// for completion: [`Self::submit_native_program`] followed by [`Self::wait`].
        pub fn run_native_collective(
            &mut self,
            stream: Stream,
            program: &CompiledNativeProgram,
            loaded: &CollectiveKernels,
            input: Buffer,
            output: Buffer,
        ) -> Result<CollectiveReport> {
            self.run_native_program(stream, program, loaded, &[input], output)
        }
        /// As [`Self::run_native_collective`] for programs with several read-only inputs
        /// (one per leading input resource, in declaration order). Inputs and the output must
        /// be distinct allocations.
        pub fn run_native_program(
            &mut self,
            stream: Stream,
            program: &CompiledNativeProgram,
            loaded: &CollectiveKernels,
            inputs: &[Buffer],
            output: Buffer,
        ) -> Result<CollectiveReport> {
            let job = self.submit_native_program(stream, program, loaded, inputs, output)?;
            self.wait(job)?.collective.ok_or_else(|| {
                error(
                    ErrorKind::Invalid,
                    "collective",
                    "completed collective job carries no report",
                )
            })
        }
        /// Asynchronous form of [`Self::run_native_program`] under the elementwise lease
        /// contract. Admission checks run before anything is allocated. A submitted job
        /// leases every input read-only and the output exclusively (marking it invalid) and
        /// owns its private scratch and fault word until [`Self::poll`] or [`Self::wait`]
        /// collects it; a forgotten job keeps all of that, and the stream, until collected or
        /// the runtime is disposed. A second job cannot touch the output (or write an input)
        /// while the first is outstanding, so ordering across streams is expressed only by
        /// collecting the first job. The output is valid again only when every pass and the
        /// private fault word are clean; a faulted, canceled or failed job leaves it invalid.
        pub fn submit_native_program(
            &mut self,
            stream: Stream,
            program: &CompiledNativeProgram,
            loaded: &CollectiveKernels,
            inputs: &[Buffer],
            output: Buffer,
        ) -> Result<Job> {
            self.active()?;
            let stream_handle = self.stream(stream)?;
            if loaded.owner != self.owner
                || loaded.program_sha256 != program.sha256()
                || loaded.kernels.len() != program.images().len()
            {
                return Err(error(
                    ErrorKind::Invalid,
                    "collective",
                    "kernels do not belong to this sealed program and device generation",
                ));
            }
            for kernel in &loaded.kernels {
                self.module(*kernel)?;
            }
            if self.jobs.len() >= self.options.max_jobs {
                return Err(error(
                    ErrorKind::Budget,
                    "submit",
                    "retained submission budget exhausted",
                ));
            }
            let plan = program.program();
            let all: Vec<Buffer> = inputs.iter().copied().chain([output]).collect();
            if inputs.len() != plan.inputs()
                || all
                    .iter()
                    .enumerate()
                    .any(|(i, buffer)| all[..i].contains(buffer))
            {
                return Err(error(
                    ErrorKind::Invalid,
                    "collective",
                    "input count mismatch or storage aliases between bindings",
                ));
            }
            for (buffer, resource, writable) in all
                .iter()
                .zip(plan.resources())
                .map(|(buffer, resource)| (*buffer, resource, buffer == &output))
            {
                let record = self.allocation(buffer)?;
                if record.writer.is_some() || writable && record.readers != 0 {
                    return Err(error(
                        ErrorKind::Lease,
                        "collective",
                        "incompatible persistent access lease",
                    ));
                }
                if record.element != Some(resource.element)
                    || !record.valid
                    || record.bytes != resource.elements as usize * 4
                {
                    return Err(error(
                        ErrorKind::Invalid,
                        "collective",
                        "typed initialized binding extent mismatch",
                    ));
                }
            }
            let id = self.id()?;
            for input in inputs {
                self.buffers.get_mut(&input.id).unwrap().readers += 1;
            }
            {
                let record = self.buffers.get_mut(&output.id).unwrap();
                record.writer = Some(id);
                record.valid = false;
            }
            let mut private = Vec::new();
            let outcome = self.in_context(|this| {
                this.launch_collective(
                    id,
                    stream,
                    stream_handle,
                    program,
                    loaded,
                    (inputs, output),
                    &mut private,
                )
            });
            let Err(failure) = outcome else {
                return Ok(Job {
                    owner: self.owner,
                    id,
                });
            };
            if let Some(job) = self.jobs.get_mut(&id) {
                // Work may be in flight or its state uncertain: keep every lease, private
                // allocation and the event until context teardown.
                job.quarantine = Some(failure.clone());
                return Err(failure);
            }
            // Nothing was launched: release what this call took. The output stays invalid.
            for input in inputs {
                self.buffers.get_mut(&input.id).unwrap().readers -= 1;
            }
            self.buffers.get_mut(&output.id).unwrap().writer = None;
            if self.state == RuntimeState::Active {
                let _ = self.in_context(|this| {
                    while let Some(&pid) = private.last() {
                        let record = &this.buffers[&pid];
                        if record.pointer != 0 {
                            checked(unsafe { (this.api.free)(record.pointer) }, "cuMemFree_v2")?;
                            this.device_frees += 1;
                        }
                        this.allocated -= record.bytes;
                        this.buffers.remove(&pid);
                        private.pop();
                    }
                    Ok(())
                });
            }
            Err(failure)
        }
        #[allow(clippy::too_many_arguments)]
        fn launch_collective(
            &mut self,
            id: u64,
            stream: Stream,
            stream_handle: Handle,
            program: &CompiledNativeProgram,
            loaded: &CollectiveKernels,
            (inputs, output): (&[Buffer], Buffer),
            private: &mut Vec<u64>,
        ) -> Result<()> {
            let plan = program.program();
            let mut pointers = Vec::new();
            let mut extents = Vec::new();
            for (index, resource) in plan.resources().iter().enumerate() {
                let pointer = match index {
                    i if i < inputs.len() => self.buffers[&inputs[i].id].pointer,
                    i if i == inputs.len() => self.buffers[&output.id].pointer,
                    _ => {
                        let id =
                            self.allocate(resource.elements as usize * 4, Some(resource.element))?;
                        private.push(id);
                        self.buffers.get_mut(&id).unwrap().valid = true;
                        self.buffers[&id].pointer
                    }
                };
                pointers.push(pointer);
                extents.push(u64::from(resource.elements));
            }
            let fault = self.allocate(4, None)?;
            private.push(fault);
            let fault_pointer = self.buffers[&fault].pointer;
            checked(
                unsafe { (self.api.htod)(fault_pointer, (&u32::MAX as *const u32).cast(), 4) },
                "cuMemcpyHtoD_v2",
            )?;
            let mut limit_x = 0;
            let mut limit_y = 0;
            checked(
                unsafe { (self.api.attribute)(&mut limit_x, 5, self.device) },
                "cuDeviceGetAttribute",
            )?;
            checked(
                unsafe { (self.api.attribute)(&mut limit_y, 6, self.device) },
                "cuDeviceGetAttribute",
            )?;
            if plan.passes().iter().any(|pass| {
                limit_x <= 0
                    || limit_y <= 0
                    || pass.grid[0] > limit_x as u32
                    || pass.grid[1] > limit_y as u32
            }) {
                return Err(error(
                    ErrorKind::Unsupported,
                    "schedule",
                    "grid exceeds actual device limits",
                ));
            }
            let mut event = ptr::null_mut();
            checked(
                unsafe { (self.api.event_create)(&mut event, 2) },
                "cuEventCreate",
            )?;
            if event.is_null() || self.jobs.values().any(|j| j.event == event) {
                self.state = RuntimeState::Quarantined;
                return Err(error(
                    ErrorKind::Invalid,
                    "event",
                    "driver returned null or duplicate event",
                ));
            }
            // From here the job owns the event, scratch and fault word: any later failure
            // retains all of it (the caller marks the record quarantined).
            let mut bindings: Vec<(u64, Access)> =
                inputs.iter().map(|b| (b.id, Access::Read)).collect();
            bindings.push((output.id, Access::InOut));
            self.jobs.insert(
                id,
                Submission {
                    event,
                    stream: stream.id,
                    kernel: loaded.kernels.first().map_or(0, |k| k.id),
                    bindings,
                    fault: None,
                    length: 0,
                    canceled: false,
                    quarantine: None,
                    collective: Some(CollectiveJob {
                        program_sha256: program.sha256().into(),
                        cubin_sha256: program
                            .images()
                            .iter()
                            .map(|image| image.cubin_sha256().to_owned())
                            .collect(),
                        passes: plan.passes().len(),
                        fault: plan.fault(),
                        fault_buffer: fault,
                        private: std::mem::take(private),
                    }),
                },
            );
            for pass in plan.passes() {
                let module = self.module(loaded.kernels[pass.kernel])?;
                let function = module.function;
                let artifact = &module.artifact;
                let mut values = Vec::<u64>::new();
                for parameter in artifact.parameters() {
                    values.push(match parameter.kind {
                        NvptxParameterKind::StoragePointer { binding } => {
                            pointers[pass.bindings[binding] as usize]
                        }
                        NvptxParameterKind::StorageLength { binding } => {
                            extents[pass.bindings[binding] as usize]
                        }
                        NvptxParameterKind::LogicalLength => u64::from(pass.logical_length),
                        NvptxParameterKind::FaultPointer => fault_pointer,
                        NvptxParameterKind::Scalar { parameter, .. } => {
                            match pass.scalars[parameter] {
                                Scalar::U32(v) => u64::from(v),
                                Scalar::I32(v) => u64::from(v as u32),
                                Scalar::Bool(v) => u64::from(v),
                                Scalar::F32(v) if v.is_finite() => u64::from(v.to_bits()),
                                Scalar::F32(_) => {
                                    return Err(error(
                                        ErrorKind::Numeric,
                                        "submit",
                                        "nonfinite scalar",
                                    ));
                                }
                            }
                        }
                    });
                }
                let block = artifact.workgroup_size();
                let mut arguments: Vec<*mut c_void> =
                    values.iter_mut().map(|v| (v as *mut u64).cast()).collect();
                checked(
                    unsafe {
                        (self.api.launch)(
                            function,
                            pass.grid[0],
                            pass.grid[1],
                            pass.grid[2],
                            block,
                            1,
                            1,
                            0,
                            stream_handle,
                            arguments.as_mut_ptr(),
                            ptr::null_mut(),
                        )
                    },
                    "cuLaunchKernel",
                )?;
            }
            checked(
                unsafe { (self.api.event_record)(event, stream_handle) },
                "cuEventRecord",
            )
        }
        fn finish_collective(&mut self, id: u64) -> Result<JobOutput> {
            let job = &self.jobs[&id];
            let collective = job.collective.as_ref().expect("collective job");
            let mut failure = None;
            if job.canceled {
                failure = Some(error(
                    ErrorKind::Canceled,
                    "job",
                    "cancellation collected after proven completion",
                ));
            } else {
                let mut key = u32::MAX;
                checked(
                    unsafe {
                        (self.api.dtoh)(
                            (&mut key as *mut u32).cast(),
                            self.buffers[&collective.fault_buffer].pointer,
                            4,
                        )
                    },
                    "cuMemcpyDtoH_v2",
                )?;
                if key != u32::MAX {
                    failure = Some(Self::collective_fault(collective.fault, key));
                }
            }
            let report = CollectiveReport {
                program_sha256: collective.program_sha256.clone(),
                cubin_sha256: collective.cubin_sha256.clone(),
                passes: collective.passes,
            };
            let event = job.event;
            // Completion alone does not license release if native cleanup fails.
            if !event.is_null() {
                checked(
                    unsafe { (self.api.event_destroy)(event) },
                    "cuEventDestroy_v2",
                )?;
                self.jobs.get_mut(&id).unwrap().event = ptr::null_mut();
            }
            while let Some(&pid) = self.jobs[&id].collective.as_ref().unwrap().private.last() {
                let record = &self.buffers[&pid];
                if record.pointer != 0 {
                    checked(unsafe { (self.api.free)(record.pointer) }, "cuMemFree_v2")?;
                    self.device_frees += 1;
                }
                self.allocated -= record.bytes;
                self.buffers.remove(&pid);
                self.jobs
                    .get_mut(&id)
                    .unwrap()
                    .collective
                    .as_mut()
                    .unwrap()
                    .private
                    .pop();
            }
            let job = self.jobs.remove(&id).unwrap();
            for (buffer, access) in job.bindings {
                let record = self.buffers.get_mut(&buffer).unwrap();
                if access == Access::Read {
                    record.readers -= 1;
                } else {
                    record.writer = None;
                    record.valid = failure.is_none();
                }
            }
            match failure {
                Some(failure) => Err(failure),
                None => Ok(JobOutput {
                    ptx_sha256: report.program_sha256.clone(),
                    cubin_sha256: None,
                    outputs: Vec::new(),
                    collective: Some(report),
                }),
            }
        }
        fn collective_fault(fault: Option<(FaultClass, u32)>, key: u32) -> CudaError {
            let Some((class, keys)) = fault else {
                return error(
                    ErrorKind::Invalid,
                    "fault-readback",
                    "fault word set by a program with no fault protocol",
                );
            };
            match class {
                FaultClass::IndexOutOfBounds if key < keys => error(
                    ErrorKind::Bounds,
                    "fault-readback",
                    format!("index fault at logical index {key}; every output invalid"),
                ),
                FaultClass::NonFinite if key < keys => error(
                    ErrorKind::Numeric,
                    "fault-readback",
                    format!(
                        "nonfinite source element at logical index {key}; every output invalid"
                    ),
                ),
                _ => error(
                    ErrorKind::Invalid,
                    "fault-readback",
                    format!("fault key {key} outside the logical key space"),
                ),
            }
        }
        fn load_module(
            &mut self,
            artifact: &NvptxArtifact,
            image: impl FnOnce() -> Result<ModuleImage>,
            sha256: &str,
            ptx_sha256: &str,
            cubin_sha256: Option<&str>,
        ) -> Result<Kernel> {
            if let Some((&id, _)) = self.modules.iter().find(|(_, m)| {
                m.sha256 == sha256
                    && m.cubin_sha256.as_deref() == cubin_sha256
                    && m.artifact.reflection() == artifact.reflection()
                    && m.artifact.same_contract(artifact)
            }) {
                return Ok(Kernel {
                    owner: self.owner,
                    id,
                });
            }
            if self.modules.len() >= self.options.max_modules {
                return Err(error(
                    ErrorKind::Budget,
                    "module",
                    "module budget exhausted",
                ));
            }
            let image = image()?;
            let entry = CString::new(artifact.entry_point())
                .map_err(|_| error(ErrorKind::Invalid, "module", "entry name contains NUL"))?;
            self.in_context(|this| {
                let mut max_threads = 0;
                let mut max_block = 0;
                checked(
                    unsafe { (this.api.attribute)(&mut max_threads, 1, this.device) },
                    "cuDeviceGetAttribute",
                )?;
                checked(
                    unsafe { (this.api.attribute)(&mut max_block, 2, this.device) },
                    "cuDeviceGetAttribute",
                )?;
                if max_threads <= 0
                    || max_block <= 0
                    || artifact.workgroup_size() > max_threads as u32
                    || artifact.workgroup_size() > max_block as u32
                {
                    return Err(error(
                        ErrorKind::Unsupported,
                        "schedule",
                        "kernel block exceeds actual device limits",
                    ));
                }
                let id = this.id()?;
                let mut handle = ptr::null_mut();
                checked(
                    unsafe { (this.api.module_load)(&mut handle, image.as_ptr()) },
                    "cuModuleLoadData",
                )?;
                if handle.is_null() || this.modules.values().any(|m| m.handle == handle) {
                    this.state = RuntimeState::Quarantined;
                    return Err(error(
                        ErrorKind::Invalid,
                        "module",
                        "driver returned null or duplicate module",
                    ));
                }
                this.modules.insert(
                    id,
                    Module {
                        handle,
                        function: ptr::null_mut(),
                        artifact: artifact.clone(),
                        _image: image,
                        sha256: sha256.into(),
                        ptx_sha256: ptx_sha256.into(),
                        cubin_sha256: cubin_sha256.map(str::to_owned),
                    },
                );
                let mut function = ptr::null_mut();
                if let Err(failure) = checked(
                    unsafe { (this.api.function)(&mut function, handle, entry.as_ptr()) },
                    "cuModuleGetFunction",
                ) {
                    // An unusable module is unloaded and forgotten, so neither the module
                    // budget nor a later load of the same artifact (which would find a module
                    // with no function) is poisoned. If even the unload fails, the module and
                    // the failure stay tracked and the runtime is quarantined.
                    match checked(
                        unsafe { (this.api.module_unload)(handle) },
                        "cuModuleUnload",
                    ) {
                        Ok(()) => {
                            this.modules.remove(&id);
                        }
                        Err(unload) => this.quarantine(unload),
                    }
                    return Err(failure);
                }
                if function.is_null() {
                    this.state = RuntimeState::Quarantined;
                    return Err(error(
                        ErrorKind::Invalid,
                        "module",
                        "driver returned null function",
                    ));
                }
                this.modules.get_mut(&id).unwrap().function = function;
                Ok(Kernel {
                    owner: this.owner,
                    id,
                })
            })
        }
        fn module(&self, kernel: Kernel) -> Result<&Module> {
            if kernel.owner != self.owner {
                return Err(error(
                    ErrorKind::Invalid,
                    "kernel",
                    "foreign device-generation module",
                ));
            }
            self.modules
                .get(&kernel.id)
                .ok_or_else(|| error(ErrorKind::Invalid, "kernel", "stale module"))
        }
        pub fn submit(
            &mut self,
            kernel: Kernel,
            stream: Stream,
            bindings: &[Buffer],
            scalars: &[Scalar],
            length: u32,
            domain: Option<FiniteDomain>,
        ) -> Result<Job> {
            self.active()?;
            let module = self.module(kernel)?;
            let stream_handle = self.stream(stream)?;
            let artifact = &module.artifact;
            if self.jobs.len() >= self.options.max_jobs {
                return Err(error(
                    ErrorKind::Budget,
                    "submit",
                    "retained submission budget exhausted",
                ));
            }
            if length > 1_048_576 {
                return Err(error(
                    ErrorKind::Budget,
                    "submit",
                    "logical length budget exhausted",
                ));
            }
            if artifact.requires_float_domain() && domain != Some(FiniteDomain::CallerAssumedFinite)
            {
                return Err(error(
                    ErrorKind::Numeric,
                    "submit",
                    "explicit unsafe caller-assumed finite intermediates domain required",
                ));
            }
            if bindings.len() != artifact.bindings().len() {
                return Err(error(
                    ErrorKind::Invalid,
                    "submit",
                    "binding count mismatch",
                ));
            }
            let scalar_parameters = artifact
                .parameters()
                .iter()
                .filter(|p| matches!(p.kind, NvptxParameterKind::Scalar { .. }))
                .count();
            if scalar_parameters != scalars.len() {
                return Err(error(ErrorKind::Invalid, "submit", "scalar count mismatch"));
            }
            let mut accesses = Vec::new();
            let mut physical = Vec::new();
            for (buffer, binding) in bindings.iter().zip(artifact.bindings()) {
                let record = self.allocation(*buffer)?;
                if record.writer.is_some() || binding.access == Access::InOut && record.readers != 0
                {
                    return Err(error(
                        ErrorKind::Lease,
                        "submit",
                        "incompatible persistent access lease",
                    ));
                }
                if record.raw_f32 {
                    return Err(error(
                        ErrorKind::Numeric,
                        "submit",
                        "raw f32 bit-pattern storage cannot feed an elementwise kernel",
                    ));
                }
                // An atomically bound buffer's extent is independent of the logical length.
                if record.element != Some(binding.element)
                    || !record.valid
                    || (!binding.atomic && record.bytes / 4 < (length as usize))
                {
                    return Err(error(
                        ErrorKind::Invalid,
                        "submit",
                        "typed initialized binding extent mismatch",
                    ));
                }
                if accesses.iter().any(|(id, _)| *id == buffer.id) {
                    return Err(error(
                        ErrorKind::Invalid,
                        "submit",
                        "data storage aliases are forbidden",
                    ));
                }
                accesses.push((buffer.id, binding.access));
                physical.push((record.pointer, (record.bytes / 4) as u64));
            }
            let mut values = Vec::<u64>::new();
            for parameter in artifact.parameters() {
                values.push(match parameter.kind {
                    NvptxParameterKind::StoragePointer { binding } => physical[binding].0,
                    NvptxParameterKind::StorageLength { binding } => physical[binding].1,
                    NvptxParameterKind::LogicalLength => u64::from(length),
                    NvptxParameterKind::FaultPointer => 0,
                    NvptxParameterKind::Scalar { parameter, ty } => {
                        let scalar = scalars[parameter];
                        if scalar.ty() != ty {
                            return Err(error(
                                ErrorKind::Invalid,
                                "submit",
                                "scalar type mismatch",
                            ));
                        }
                        u64::from(match scalar {
                            Scalar::F32(v) if v.is_finite() => v.to_bits(),
                            Scalar::F32(_) => {
                                return Err(error(
                                    ErrorKind::Numeric,
                                    "submit",
                                    "nonfinite scalar",
                                ));
                            }
                            Scalar::I32(v) => v as u32,
                            Scalar::U32(v) => v,
                            Scalar::Bool(v) => u32::from(v),
                        })
                    }
                });
            }
            let block = artifact.workgroup_size();
            let groups = length.div_ceil(block);
            let function = module.function;
            self.in_context(|this| {
                if length != 0 {
                    let mut grid_limit = 0;
                    checked(
                        unsafe { (this.api.attribute)(&mut grid_limit, 5, this.device) },
                        "cuDeviceGetAttribute",
                    )?;
                    if grid_limit <= 0 || groups > grid_limit as u32 {
                        return Err(error(
                            ErrorKind::Unsupported,
                            "schedule",
                            "grid exceeds actual device X limit",
                        ));
                    }
                    if this.buffers.len() >= this.options.max_buffers
                        || this.options.budget_bytes.saturating_sub(this.allocated) < 4
                    {
                        return Err(error(
                            ErrorKind::Budget,
                            "submit",
                            "private fault allocation budget exhausted",
                        ));
                    }
                }
                let id = this.id()?;
                if length == 0 {
                    this.jobs.insert(
                        id,
                        Submission {
                            event: ptr::null_mut(),
                            stream: stream.id,
                            kernel: kernel.id,
                            bindings: Vec::new(),
                            fault: None,
                            length,
                            canceled: false,
                            quarantine: None,
                            collective: None,
                        },
                    );
                    return Ok(Job {
                        owner: this.owner,
                        id,
                    });
                }
                let fault = this.allocate(4, None)?;
                let fault_pointer = this.buffers[&fault].pointer;
                checked(
                    unsafe { (this.api.htod)(fault_pointer, (&u32::MAX as *const u32).cast(), 4) },
                    "cuMemcpyHtoD_v2",
                )?;
                let mut event = ptr::null_mut();
                checked(
                    unsafe { (this.api.event_create)(&mut event, 2) },
                    "cuEventCreate",
                )?;
                if event.is_null() || this.jobs.values().any(|j| j.event == event) {
                    this.state = RuntimeState::Quarantined;
                    return Err(error(
                        ErrorKind::Invalid,
                        "event",
                        "driver returned null or duplicate event",
                    ));
                }
                for (buffer, access) in &accesses {
                    let record = this.buffers.get_mut(buffer).unwrap();
                    if *access == Access::Read {
                        record.readers += 1;
                    } else {
                        record.writer = Some(id);
                        record.valid = false;
                    }
                }
                this.jobs.insert(
                    id,
                    Submission {
                        event,
                        stream: stream.id,
                        kernel: kernel.id,
                        bindings: accesses,
                        fault: Some(fault),
                        length,
                        canceled: false,
                        quarantine: None,
                        collective: None,
                    },
                );
                *values.last_mut().unwrap() = fault_pointer;
                let mut pointers: Vec<*mut c_void> =
                    values.iter_mut().map(|v| (v as *mut u64).cast()).collect();
                checked(
                    unsafe {
                        (this.api.launch)(
                            function,
                            groups,
                            1,
                            1,
                            block,
                            1,
                            1,
                            0,
                            stream_handle,
                            pointers.as_mut_ptr(),
                            ptr::null_mut(),
                        )
                    },
                    "cuLaunchKernel",
                )?;
                checked(
                    unsafe { (this.api.event_record)(event, stream_handle) },
                    "cuEventRecord",
                )?;
                Ok(Job {
                    owner: this.owner,
                    id,
                })
            })
        }
        fn submission(&self, job: Job) -> Result<&Submission> {
            if job.owner != self.owner {
                return Err(error(
                    ErrorKind::Invalid,
                    "job",
                    "foreign device-generation job",
                ));
            }
            self.jobs.get(&job.id).ok_or_else(|| {
                error(
                    ErrorKind::Invalid,
                    "job",
                    "stale or already collected submission",
                )
            })
        }
        pub fn cancel(&mut self, job: Job) -> Result<()> {
            self.submission(job)?;
            self.jobs.get_mut(&job.id).unwrap().canceled = true;
            Ok(())
        }
        /// Polling a not-ready event preserves every access lease and allocation.
        pub fn poll(&mut self, job: Job) -> Result<Option<JobOutput>> {
            self.observe(job, false)
        }
        /// Native synchronization may block; no host timeout is advertised.
        pub fn wait(&mut self, job: Job) -> Result<JobOutput> {
            self.observe(job, true)?.ok_or_else(|| {
                error(
                    ErrorKind::Invalid,
                    "wait",
                    "driver did not establish completion",
                )
            })
        }
        fn observe(&mut self, job: Job, wait: bool) -> Result<Option<JobOutput>> {
            if let Some(failure) = &self.submission(job)?.quarantine {
                return Err(failure.clone());
            }
            self.in_context(|this| {
                let pending = this.submission(job)?;
                let event = pending.event;
                if !event.is_null() {
                    let code = unsafe {
                        if wait {
                            (this.api.event_wait)(event)
                        } else {
                            (this.api.event_query)(event)
                        }
                    };
                    if code == 600 && !wait {
                        return Ok(None);
                    }
                    checked(
                        code,
                        if wait {
                            "cuEventSynchronize"
                        } else {
                            "cuEventQuery"
                        },
                    )?;
                }
                this.finish(job.id).map(Some)
            })
        }
        fn finish(&mut self, id: u64) -> Result<JobOutput> {
            if self.jobs[&id].collective.is_some() {
                return self.finish_collective(id);
            }
            let job = &self.jobs[&id];
            let mut outputs = Vec::new();
            let mut failure = None;
            if job.canceled {
                failure = Some(error(
                    ErrorKind::Canceled,
                    "job",
                    "cancellation collected after proven completion",
                ));
            } else if let Some(fault) = job.fault {
                let mut lane = u32::MAX;
                checked(
                    unsafe {
                        (self.api.dtoh)(
                            (&mut lane as *mut u32).cast(),
                            self.buffers[&fault].pointer,
                            4,
                        )
                    },
                    "cuMemcpyDtoH_v2",
                )?;
                if lane != u32::MAX {
                    failure = Some(error(
                        if lane < job.length {
                            ErrorKind::Bounds
                        } else {
                            ErrorKind::Invalid
                        },
                        "fault-readback",
                        format!("bounds fault lane {lane}; every output invalid"),
                    ));
                }
            }
            let module = &self.modules[&job.kernel];
            if failure.is_none() {
                for (index, binding) in module.artifact.bindings().iter().enumerate() {
                    if binding.access == Access::InOut {
                        // Atomic bindings report the whole binding; a zero-length launch
                        // dispatches nothing and reports no bytes for any binding.
                        let size = if binding.atomic && job.length != 0 {
                            self.buffers[&job.bindings[index].0].bytes
                        } else {
                            job.length as usize * 4
                        };
                        let mut bytes = vec![0; size];
                        if job.length != 0 {
                            let pointer = self.buffers[&job.bindings[index].0].pointer;
                            checked(
                                unsafe {
                                    (self.api.dtoh)(bytes.as_mut_ptr().cast(), pointer, bytes.len())
                                },
                                "cuMemcpyDtoH_v2",
                            )?;
                        }
                        if !Self::finite(binding.element, &bytes) {
                            failure = Some(error(
                                ErrorKind::Numeric,
                                "readback",
                                "observed nonfinite output; finite intermediate domain remains caller assumed",
                            ));
                            break;
                        }
                        outputs.push(Output {
                            name: binding.name.clone(),
                            element: binding.element,
                            bytes,
                        });
                    }
                }
            }
            let ptx_sha256 = module.ptx_sha256.clone();
            let cubin_sha256 = module.cubin_sha256.clone();
            let event = job.event;
            let fault = job.fault;
            // Completion alone does not license release if native cleanup fails.
            if !event.is_null() {
                checked(
                    unsafe { (self.api.event_destroy)(event) },
                    "cuEventDestroy_v2",
                )?;
                self.jobs.get_mut(&id).unwrap().event = ptr::null_mut();
            }
            if let Some(fault) = fault {
                let record = &self.buffers[&fault];
                checked(unsafe { (self.api.free)(record.pointer) }, "cuMemFree_v2")?;
                self.device_frees += 1;
                self.allocated -= record.bytes;
                self.buffers.remove(&fault);
            }
            let job = self.jobs.remove(&id).unwrap();
            for (buffer, access) in job.bindings {
                let record = self.buffers.get_mut(&buffer).unwrap();
                if access == Access::Read {
                    record.readers -= 1;
                } else {
                    record.writer = None;
                    record.valid = failure.is_none();
                }
            }
            if let Some(failure) = failure {
                Err(failure)
            } else {
                Ok(JobOutput {
                    ptx_sha256,
                    cubin_sha256,
                    outputs,
                    collective: None,
                })
            }
        }
        /// Release every driver resource the runtime still holds, one by one: wait for outstanding job
        /// events (a forgotten job keeps its leases until teardown), destroy them, free every device
        /// allocation including private scratch and fault words, unload modules and destroy streams.
        /// Every step is attempted; the first driver failure is returned. Context destruction alone would
        /// reclaim these too, but then a leak checker could not tell a leak from a clean teardown.
        fn release_everything(&mut self, wait_for_jobs: bool) -> Result<()> {
            let mut previous = ptr::null_mut();
            checked(
                unsafe { (self.api.current)(&mut previous) },
                "cuCtxGetCurrent",
            )?;
            checked(
                unsafe { (self.api.set_current)(self.context) },
                "cuCtxSetCurrent",
            )?;
            let mut first: Option<CudaError> = None;
            let mut note = |step: Result<()>| {
                if let Err(failure) = step
                    && first.is_none()
                {
                    first = Some(failure);
                }
            };
            for job in self.jobs.values_mut() {
                if job.event.is_null() {
                    continue;
                }
                if wait_for_jobs {
                    note(checked(
                        unsafe { (self.api.event_wait)(job.event) },
                        "cuEventSynchronize",
                    ));
                }
                note(checked(
                    unsafe { (self.api.event_destroy)(job.event) },
                    "cuEventDestroy_v2",
                ));
                job.event = ptr::null_mut();
            }
            for record in self.buffers.values_mut() {
                if record.pointer == 0 {
                    continue;
                }
                let freed = checked(unsafe { (self.api.free)(record.pointer) }, "cuMemFree_v2");
                if freed.is_ok() {
                    self.device_frees += 1;
                    record.pointer = 0;
                }
                note(freed);
            }
            for module in self.modules.values() {
                note(checked(
                    unsafe { (self.api.module_unload)(module.handle) },
                    "cuModuleUnload",
                ));
            }
            for handle in self.streams.values() {
                note(checked(
                    unsafe { (self.api.stream_destroy)(*handle) },
                    "cuStreamDestroy_v2",
                ));
            }
            note(checked(
                unsafe { (self.api.set_current)(previous) },
                "cuCtxSetCurrent",
            ));
            first.map_or(Ok(()), Err)
        }
        /// Free every resource explicitly, then destroy the context. A failed release of a healthy
        /// runtime is reported after the context is gone; a quarantined runtime already reported its
        /// failure, so its best-effort release is not reported again.
        pub fn dispose(&mut self) -> Result<()> {
            if self.state == RuntimeState::Disposed {
                return Ok(());
            }
            let healthy = self.state == RuntimeState::Active;
            let released = self.release_everything(healthy);
            let result = checked(
                unsafe { (self.api.destroy)(self.context) },
                "cuCtxDestroy_v2",
            );
            if let Err(failure) = &result {
                self.quarantine(failure.clone());
            } else {
                self.context = ptr::null_mut();
                self.state = RuntimeState::Disposed;
                self.buffers.clear();
                self.streams.clear();
                self.modules.clear();
                self.jobs.clear();
                self.allocated = 0;
            }
            result.and(if healthy { released } else { Ok(()) })
        }
    }
    impl Drop for CudaRuntime {
        fn drop(&mut self) {
            if self.dispose().is_err() {
                self.api.library.retain = true;
            }
        }
    }

    #[cfg(test)]
    mod owner_namespace_tests {
        use super::*;

        #[test]
        fn exhaustion_precedes_even_dynamic_library_path_validation() {
            let owners = OwnerNamespace {
                next: AtomicU64::new(0),
            };
            // Api::load would reject the NUL path; owner exhaustion must happen before entering it.
            let failure = unsafe {
                CudaRuntime::load_in_namespace("\0", CudaOptions::experimental_ptx_jit(), &owners)
            }
            .err()
            .unwrap();
            assert_eq!(failure.kind, ErrorKind::Budget);
            assert_eq!(failure.operation, "owner-identity");
            assert_eq!(failure.driver_code, None);
            assert_eq!(owners.reserve().unwrap_err().kind, ErrorKind::Budget);
        }

        #[test]
        fn exhausted_namespace_never_enters_a_real_native_library_constructor() {
            use std::{
                os::unix::ffi::OsStrExt,
                process::Command,
                time::{SystemTime, UNIX_EPOCH},
            };
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let directory = std::env::temp_dir().join(format!(
                "khan-cuda-owner-exhaustion-{}-{nonce}",
                std::process::id()
            ));
            std::fs::create_dir(&directory).unwrap();
            let marker = directory.join("native-entered");
            let literal = marker
                .as_os_str()
                .as_bytes()
                .iter()
                .map(|byte| format!("\\x{byte:02x}"))
                .collect::<String>();
            let source = directory.join("constructor.c");
            let library = directory.join("constructor.so");
            std::fs::write(&source, format!("#include <stdio.h>\n__attribute__((constructor)) static void entered(void) {{ FILE *f=fopen(\"{literal}\",\"w\"); if(f){{fputs(\"entered\",f);fclose(f);}} }}\n")).unwrap();
            let compiled = Command::new("clang")
                .args(["-shared", "-fPIC", "-std=c11", "-Wall", "-Werror"])
                .arg(&source)
                .arg("-o")
                .arg(&library)
                .output()
                .unwrap();
            assert!(
                compiled.status.success(),
                "{}",
                String::from_utf8_lossy(&compiled.stderr)
            );
            let owners = OwnerNamespace {
                next: AtomicU64::new(0),
            };
            let failure = unsafe {
                CudaRuntime::load_in_namespace(
                    library.to_str().unwrap(),
                    CudaOptions::experimental_ptx_jit(),
                    &owners,
                )
            }
            .err()
            .unwrap();
            assert!(
                !marker.exists(),
                "exhaustion must precede dlopen and any native constructor"
            );
            assert_eq!(failure.kind, ErrorKind::Budget);
            assert_eq!(failure.operation, "owner-identity");
            std::fs::remove_dir_all(directory).unwrap();
        }
    }

    /// P004-T03: real Driver API failures (not mocks) and the exact state they leave. The
    /// invalid inputs are real: a garbage module image, a valid image under another kernel's
    /// entry name, an allocation the device cannot satisfy, tampered device pointers, stream,
    /// function and event handles. Each requires the actual device and the pinned llc/ptxas:
    /// `CUDA_DISABLE_PTX_JIT=1 cargo test -p khan --lib real_driver -- --ignored`.
    /// Event/stream/context *creation* failures cannot be provoked on a healthy device; the
    /// fake-driver tests in `tests/cuda.rs` and `tests/spec_gpu_backends.rs` cover those.
    #[cfg(test)]
    mod real_driver_failure_tests {
        use super::*;
        use crate::gpu::{self, GpuLimits, NvidiaArchitecture, NvptxOptions};
        use std::path::Path;

        fn source(name: &str) -> String {
            format!(
                "kernel {name}(in x Buffer<f32>, inout y Buffer<f32>){{y gpu.index 0f32 x gpu.index gpu.load dup 0f32 > select gpu.store}}"
            )
        }
        fn image(name: &str) -> crate::gpu::CompiledCubinArtifact {
            let kernel =
                gpu::compile(&source(name), &GpuLimits::default(), &Default::default()).unwrap();
            gpu::emit_nvptx(
                &kernel,
                &NvptxOptions {
                    architecture: NvidiaArchitecture::Sm120,
                },
            )
            .unwrap()
            .compile_ptx(Path::new("llc"))
            .unwrap()
            .compile_cubin(Path::new("ptxas"))
            .unwrap()
        }
        fn open() -> CudaRuntime {
            assert_eq!(std::env::var("CUDA_DISABLE_PTX_JIT").as_deref(), Ok("1"));
            unsafe { CudaRuntime::load("libcuda.so.1", CudaOptions::native_aot()) }.unwrap()
        }
        fn floats(values: &[f32]) -> Vec<u8> {
            values.iter().flat_map(|v| v.to_le_bytes()).collect()
        }
        /// (modules, buffers, streams, jobs, allocated bytes)
        fn counts(runtime: &CudaRuntime) -> (usize, usize, usize, usize, usize) {
            let s = runtime.snapshot();
            (
                s.modules,
                s.buffers,
                s.streams,
                s.pending_jobs,
                s.allocated_bytes,
            )
        }
        fn run_relu(runtime: &mut CudaRuntime, kernel: Kernel, stream: Stream) {
            let x = runtime
                .upload(GpuType::F32, &floats(&[-1.0, 2.0, -3.0, 4.0]))
                .unwrap();
            let y = runtime.upload(GpuType::F32, &floats(&[9.0; 4])).unwrap();
            let job = runtime
                .submit(
                    kernel,
                    stream,
                    &[x, y],
                    &[],
                    4,
                    Some(FiniteDomain::CallerAssumedFinite),
                )
                .unwrap();
            runtime.wait(job).unwrap();
            assert_eq!(runtime.read(y).unwrap(), floats(&[0.0, 2.0, 0.0, 4.0]));
            runtime.free(x).unwrap();
            runtime.free(y).unwrap();
        }

        /// The runtime's contract for a real driver failure inside a context: it is quarantined,
        /// every retained resource stays tracked (exact counts), nothing further is accepted,
        /// and teardown releases everything.
        fn assert_quarantined_and_dispose(
            runtime: &mut CudaRuntime,
            retained: (usize, usize, usize, usize, usize),
        ) {
            assert_quarantined_and_dispose_losing(runtime, retained, 0);
        }
        /// `lost`: allocations whose recorded pointer the test itself corrupted, so teardown cannot
        /// name them and the context destruction reclaims them.
        fn assert_quarantined_and_dispose_losing(
            runtime: &mut CudaRuntime,
            retained: (usize, usize, usize, usize, usize),
            lost: u64,
        ) {
            assert_eq!(runtime.snapshot().state, RuntimeState::Quarantined);
            assert_eq!(
                counts(runtime),
                retained,
                "a failure retains exactly what the driver kept"
            );
            assert_eq!(
                runtime
                    .upload(GpuType::F32, &floats(&[1.0]))
                    .unwrap_err()
                    .kind,
                ErrorKind::Quarantined
            );
            assert_eq!(
                runtime.create_stream().unwrap_err().kind,
                ErrorKind::Quarantined
            );
            runtime.dispose().unwrap();
            assert_eq!(counts(runtime), (0, 0, 0, 0, 0));
            assert_eq!(runtime.snapshot().state, RuntimeState::Disposed);
            let (allocations, frees) = runtime.device_ledger();
            assert_eq!(
                allocations,
                frees + lost,
                "teardown must free every device allocation it can name"
            );
        }

        #[test]
        #[ignore = "requires an sm_120 NVIDIA GPU, llc, ptxas and CUDA_DISABLE_PTX_JIT=1"]
        fn real_driver_module_image_and_symbol_failures_quarantine_with_exact_module_counts() {
            let good = image("relu_a");
            let other = image("relu_b");
            // Garbage module image: the driver rejects it at cuModuleLoadData; nothing is tracked.
            let mut runtime = open();
            runtime.create_stream().unwrap();
            let failure = runtime
                .load_module(
                    good.artifact(),
                    || {
                        Ok(ModuleImage::Cubin(std::sync::Arc::from(
                            vec![7u8; 64].into_boxed_slice(),
                        )))
                    },
                    "garbage-sha",
                    "garbage-ptx",
                    Some("garbage-cubin"),
                )
                .unwrap_err();
            assert_eq!(
                (failure.kind, failure.operation),
                (ErrorKind::Driver, "cuModuleLoadData")
            );
            assert!(
                failure.driver_code.is_some_and(|code| code != 0),
                "{failure:?}"
            );
            assert_quarantined_and_dispose(&mut runtime, (0, 0, 1, 0, 0));
            // A valid image under another kernel's entry name: the driver rejects the symbol. The
            // module that loaded but has no usable function is unloaded and forgotten, so the
            // retained count is exact (zero modules), not one unusable module.
            let mut runtime = open();
            runtime.create_stream().unwrap();
            let cubin = good.cubin().to_vec();
            let failure = runtime
                .load_module(
                    other.artifact(),
                    || {
                        Ok(ModuleImage::Cubin(std::sync::Arc::from(
                            cubin.into_boxed_slice(),
                        )))
                    },
                    "swapped-sha",
                    "swapped-ptx",
                    Some("swapped-cubin"),
                )
                .unwrap_err();
            assert_eq!(
                (failure.kind, failure.operation),
                (ErrorKind::Driver, "cuModuleGetFunction")
            );
            assert!(
                failure.driver_code.is_some_and(|code| code != 0),
                "{failure:?}"
            );
            assert_quarantined_and_dispose(&mut runtime, (0, 0, 1, 0, 0));
            // A healthy runtime still loads and runs both real kernels (the control).
            let mut runtime = open();
            let stream = runtime.create_stream().unwrap();
            let first = runtime.load_native_kernel(&good).unwrap();
            let second = runtime.load_native_kernel(&other).unwrap();
            run_relu(&mut runtime, first, stream);
            run_relu(&mut runtime, second, stream);
            assert_eq!(runtime.snapshot().state, RuntimeState::Active);
            runtime.destroy_stream(stream).unwrap();
            runtime.dispose().unwrap();
        }

        #[test]
        #[ignore = "requires an sm_120 NVIDIA GPU, llc, ptxas and CUDA_DISABLE_PTX_JIT=1"]
        fn real_driver_allocation_failure_quarantines_and_retains_exactly() {
            // Allocation: a request the device cannot satisfy (the budget is widened so the
            // runtime's own limit does not pre-empt the driver).
            let mut runtime = open();
            runtime.create_stream().unwrap();
            runtime.options.budget_bytes = usize::MAX / 2;
            let failure = runtime
                .in_context(|this| this.allocate(1usize << 50, None))
                .unwrap_err();
            assert_eq!(
                (failure.kind, failure.operation),
                (ErrorKind::Driver, "cuMemAlloc_v2")
            );
            assert_eq!(
                failure.driver_code,
                Some(2),
                "CUDA_ERROR_OUT_OF_MEMORY: {failure:?}"
            );
            assert_quarantined_and_dispose(&mut runtime, (0, 0, 1, 0, 0));
        }
        #[test]
        #[ignore = "requires an sm_120 NVIDIA GPU, llc, ptxas and CUDA_DISABLE_PTX_JIT=1"]
        fn real_driver_free_failure_quarantines_and_retains_the_allocation() {
            // Free: a real cuMemFree_v2 failure keeps the allocation counted.
            let mut runtime = open();
            runtime.create_stream().unwrap();
            let buffer = runtime.upload(GpuType::F32, &floats(&[1.0, 2.0])).unwrap();
            runtime.buffers.get_mut(&buffer.id).unwrap().pointer = 0x10;
            let failure = runtime.free(buffer).unwrap_err();
            assert_eq!(
                (failure.kind, failure.operation),
                (ErrorKind::Driver, "cuMemFree_v2")
            );
            assert_quarantined_and_dispose_losing(&mut runtime, (0, 1, 1, 0, 8), 1);
        }

        #[test]
        #[ignore = "requires an sm_120 NVIDIA GPU, llc, ptxas and CUDA_DISABLE_PTX_JIT=1"]
        fn real_driver_launch_failure_retains_leases_fault_word_and_the_job_until_teardown() {
            let domain = Some(FiniteDomain::CallerAssumedFinite);
            // Launch failure: a null function handle fails the real cuLaunchKernel after the job
            // took its leases, fault word and event. Everything is retained and quarantined.
            let mut runtime = open();
            let stream = runtime.create_stream().unwrap();
            let kernel = runtime.load_native_kernel(&image("relu_c")).unwrap();
            let x = runtime
                .upload(GpuType::F32, &floats(&[-1.0, 2.0, -3.0, 4.0]))
                .unwrap();
            let y = runtime.upload(GpuType::F32, &floats(&[9.0; 4])).unwrap();
            assert_eq!(counts(&runtime), (1, 2, 1, 0, 32));
            runtime.modules.get_mut(&kernel.id).unwrap().function = ptr::null_mut();
            let failure = runtime
                .submit(kernel, stream, &[x, y], &[], 4, domain)
                .unwrap_err();
            assert_eq!(
                (failure.kind, failure.operation),
                (ErrorKind::Driver, "cuLaunchKernel")
            );
            assert!(failure.driver_code.is_some_and(|code| code != 0));
            assert_eq!(runtime.inspect(x).unwrap().readers, 1);
            let output = runtime.inspect(y).unwrap();
            assert!(
                output.writer && !output.validity,
                "the exclusive lease is held and the output invalid"
            );
            assert_eq!(runtime.free(y).unwrap_err().kind, ErrorKind::Quarantined);
            assert_eq!(
                runtime.destroy_stream(stream).unwrap_err().kind,
                ErrorKind::Quarantined
            );
            assert_quarantined_and_dispose(&mut runtime, (1, 3, 1, 1, 36));
        }

        #[test]
        #[ignore = "requires an sm_120 NVIDIA GPU, llc, ptxas and CUDA_DISABLE_PTX_JIT=1"]
        fn real_driver_native_program_launch_failure_retains_the_scratch_fault_word_and_leases() {
            use crate::{
                gpu::LaunchLimits, gpu_collective_dag as dag, gpu_collective_source as source,
                gpu_native_collective as native,
            };
            let mut runtime = open();
            let stream = runtime.create_stream().unwrap();
            let mut limits = source::Limits::default();
            limits.host.max_work = 1_000_000_000;
            let checked = source::compile(
                include_str!("../tests/fixtures/collective-scan.kh"),
                5000,
                &limits,
            )
            .unwrap();
            let program = native::from_collective(
                &checked,
                NvidiaArchitecture::Sm120,
                &LaunchLimits::default(),
                &dag::Limits::default(),
            )
            .unwrap();
            let compiled = program
                .compile(Path::new("llc"), Path::new("ptxas"))
                .unwrap();
            let kernels = runtime.load_native_collective(&compiled).unwrap();
            let bytes = |n: usize| vec![0u8; n * 4];
            let a = runtime.upload(GpuType::U32, &bytes(5000)).unwrap();
            let c = runtime.upload(GpuType::U32, &bytes(5000)).unwrap();
            let small = runtime.upload(GpuType::U32, &bytes(10)).unwrap();
            let base = counts(&runtime);
            let private = program.resources().len() - 2 + 1;
            // A refusal before launch (wrong output size) allocates nothing and keeps the runtime active.
            assert_eq!(
                runtime
                    .submit_native_program(stream, &compiled, &kernels, &[a], small)
                    .unwrap_err()
                    .kind,
                ErrorKind::Invalid
            );
            assert_eq!(counts(&runtime), base);
            assert_eq!(runtime.snapshot().state, RuntimeState::Active);
            runtime.free(small).unwrap();
            let base = counts(&runtime);
            // A launch failure in the last pass leaves the job, its scratch and fault word retained.
            let last = program.passes().last().unwrap().kernel;
            let id = kernels.kernels[last].id;
            runtime.modules.get_mut(&id).unwrap().function = ptr::null_mut();
            let failure = runtime
                .submit_native_program(stream, &compiled, &kernels, &[a], c)
                .unwrap_err();
            assert_eq!(
                (failure.kind, failure.operation),
                (ErrorKind::Driver, "cuLaunchKernel")
            );
            assert_eq!(runtime.free(c).unwrap_err().kind, ErrorKind::Quarantined);
            assert!(runtime.inspect(c).unwrap().writer && !runtime.inspect(c).unwrap().validity);
            let retained = (
                base.0,
                base.1 + private,
                base.2,
                1,
                base.4 + private_bytes(&program),
            );
            assert_quarantined_and_dispose(&mut runtime, retained);
        }
        fn private_bytes(program: &crate::gpu_native_collective::NativeProgram) -> usize {
            program.resources()[2..]
                .iter()
                .map(|r| r.elements as usize * 4)
                .sum::<usize>()
                + 4
        }
    }
}
#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
pub use platform::*;

#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
pub struct CudaRuntime;
#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
impl CudaRuntime {
    /// # Safety
    /// Native library loading is unsupported on this host and no library is entered.
    pub unsafe fn load(_path: &str, _options: CudaOptions) -> Result<Self> {
        Err(error(
            ErrorKind::Unsupported,
            "platform",
            "CUDA adapter supports Linux x86_64 only",
        ))
    }
}
