//! Explicit Linux x86_64 AMD HIP 7.1 consumer. No HIP library is linked.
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
pub struct HipError {
    pub kind: ErrorKind,
    pub operation: &'static str,
    pub driver_code: Option<i32>,
    pub detail: String,
}
impl fmt::Display for HipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: {} (driver {:?})",
            self.operation, self.detail, self.driver_code
        )
    }
}
impl std::error::Error for HipError {}
pub type Result<T, E = HipError> = std::result::Result<T, E>;
fn error(kind: ErrorKind, operation: &'static str, detail: impl Into<String>) -> HipError {
    HipError {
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
        Err(HipError {
            kind: ErrorKind::Driver,
            operation,
            driver_code: Some(code),
            detail: "original HIP runtime result".into(),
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
                    "HIP owner namespace exhausted permanently",
                )
            })
    }
}
static OWNERS: OwnerNamespace = OwnerNamespace {
    next: AtomicU64::new(1),
};

#[cfg(test)]
mod owner_identity_tests {
    use super::*;
    use std::{collections::BTreeSet, sync::Arc, thread};

    #[test]
    fn concurrent_terminal_owner_reservations_never_reuse_generation_identity() {
        let owners = Arc::new(OwnerNamespace {
            next: AtomicU64::new(u64::MAX - 31),
        });
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let owners = Arc::clone(&owners);
                thread::spawn(move || (0..8).map(|_| owners.reserve()).collect::<Vec<_>>())
            })
            .collect();
        let observations: Vec<_> = workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect();
        let identities: BTreeSet<_> = observations
            .iter()
            .filter_map(|result| result.as_ref().ok().copied())
            .collect();
        assert_eq!(identities, (u64::MAX - 31..=u64::MAX).collect());
        assert_eq!(
            observations.iter().filter(|result| result.is_ok()).count(),
            32
        );
        for _ in 0..8 {
            let failure = owners.reserve().unwrap_err();
            assert_eq!(failure.kind, ErrorKind::Budget);
            assert_eq!(failure.operation, "owner-identity");
            assert_eq!(failure.driver_code, None);
        }
    }
}

#[derive(Clone, Debug)]
pub struct HipOptions {
    pub allow_code_object_loading: bool,
    pub device_ordinal: i32,
    pub minimum_runtime_version: i32,
    pub budget_bytes: usize,
    pub max_buffers: usize,
    pub max_streams: usize,
    pub max_jobs: usize,
    pub max_modules: usize,
}
impl HipOptions {
    pub fn experimental_code_object() -> Self {
        Self {
            allow_code_object_loading: true,
            device_ordinal: 0,
            minimum_runtime_version: 70_100_000,
            budget_bytes: 16 * 1024 * 1024,
            max_buffers: 4096,
            max_streams: 8,
            max_jobs: 32,
            max_modules: 32,
        }
    }
    fn validate(&self) -> Result<()> {
        if !self.allow_code_object_loading {
            return Err(error(
                ErrorKind::Unsupported,
                "options",
                "HIP code-object loading must be explicitly enabled",
            ));
        }
        if self.device_ordinal < 0
            || !(70_100_000..70_200_000).contains(&self.minimum_runtime_version)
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
                "invalid bounded experimental HIP 7.1 profile",
            ));
        }
        Ok(())
    }
}

pub const ABI_VERSION: &str = "elementwise-hip-1";

#[cfg(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
))]
mod platform {
    use super::*;
    use crate::{
        amdgpu::{
            AmdArchitecture, AmdArtifact, AmdCodeObjectPackage, AmdParameterKind,
            CompiledAmdArtifact, corpus::CompiledAmdProgram,
        },
        gpu::{Access, GpuType, Scalar},
        gpu_native_collective::FaultClass,
    };
    use std::{
        collections::BTreeMap,
        ffi::{CStr, CString, c_char, c_void},
        fs::{File, Metadata},
        io::Read,
        marker::PhantomData,
        os::unix::fs::MetadataExt,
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
        identity_file: Option<File>,
    }
    impl Drop for Library {
        fn drop(&mut self) {
            if self.retain {
                // Keep the inode reference beneath uncertain live native code.
                std::mem::forget(self.identity_file.take());
            } else {
                unsafe {
                    dlclose(self.handle);
                }
            }
        }
    }
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct HipLibraryIdentity {
        pub path: String,
        pub resolved_path: String,
        pub sha256: String,
        pub device: u64,
        pub inode: u64,
    }
    const MAX_LIBRARY_BYTES: u64 = 256 * 1024 * 1024;
    const MAX_MAPS_BYTES: u64 = 8 * 1024 * 1024;
    fn file_stamp(metadata: &Metadata) -> (u64, u64, u64, i64, i64, i64, i64) {
        (
            metadata.dev(),
            metadata.ino(),
            metadata.len(),
            metadata.mtime(),
            metadata.mtime_nsec(),
            metadata.ctime(),
            metadata.ctime_nsec(),
        )
    }
    fn identity_io(failure: std::io::Error) -> HipError {
        error(
            ErrorKind::Unavailable,
            "library-identity",
            failure.to_string(),
        )
    }
    fn verify_mapped_inode(address: usize, metadata: &Metadata) -> Result<()> {
        let maps = File::open("/proc/self/maps").map_err(identity_io)?;
        let mut bytes = Vec::new();
        maps.take(MAX_MAPS_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(identity_io)?;
        if bytes.len() as u64 > MAX_MAPS_BYTES {
            return Err(error(
                ErrorKind::Budget,
                "library-identity",
                "process map identity budget exhausted",
            ));
        }
        // Only ASCII map identity fields are parsed; unrelated non-UTF-8 pathnames are irrelevant.
        let text = String::from_utf8_lossy(&bytes);
        for line in text.lines() {
            let mut fields = line.split_whitespace();
            let Some(range) = fields.next() else { continue };
            let Some((start, end)) = range.split_once('-') else {
                continue;
            };
            let (Ok(start), Ok(end)) = (
                usize::from_str_radix(start, 16),
                usize::from_str_radix(end, 16),
            ) else {
                continue;
            };
            if address < start || address >= end {
                continue;
            }
            let permission = fields.next().unwrap_or("");
            let _offset = fields.next();
            let device = fields.next().and_then(|value| value.split_once(':'));
            let inode = fields.next().and_then(|value| value.parse::<u64>().ok());
            let Some((major, minor)) = device else {
                return Err(error(
                    ErrorKind::Invalid,
                    "library-identity",
                    "mapped runtime device identity missing",
                ));
            };
            let (Ok(major), Ok(minor)) = (
                u64::from_str_radix(major, 16),
                u64::from_str_radix(minor, 16),
            ) else {
                return Err(error(
                    ErrorKind::Invalid,
                    "library-identity",
                    "mapped runtime device identity malformed",
                ));
            };
            // Linux dev_t encoding used by MetadataExt::dev and /proc/self/maps.
            let device = ((major & 0xfff) << 8)
                | (minor & 0xff)
                | ((major & !0xfff) << 32)
                | ((minor & !0xff) << 12);
            if device != metadata.dev() && inode == Some(metadata.ino()) {
                // Filesystems such as Btrfs can expose different map and
                // stat devices. Only a kernel reference to the mapping can
                // establish the full identity; inode or pathname equality
                // alone cannot distinguish subvolumes or replaced files.
                let mapped = std::fs::metadata(format!("/proc/self/map_files/{range}"))
                    .map_err(|failure| error(
                        ErrorKind::Unsupported,
                        "library-identity",
                        format!("kernel mapping identity unavailable for differing device IDs: {failure}"),
                    ))?;
                if mapped.dev() != metadata.dev() || mapped.ino() != metadata.ino() {
                    return Err(error(
                        ErrorKind::Invalid,
                        "library-identity",
                        "mapped HIP runtime file differs from retained identity file",
                    ));
                }
            }
            if !permission.contains('x') || inode != Some(metadata.ino()) {
                return Err(error(
                    ErrorKind::Invalid,
                    "library-identity",
                    "mapped HIP runtime inode differs from retained identity file",
                ));
            }
            return Ok(());
        }
        Err(error(
            ErrorKind::Unavailable,
            "library-identity",
            "HIP entry point has no verifiable executable file mapping",
        ))
    }
    fn loader_error() -> String {
        let pointer = unsafe { dlerror() };
        if pointer.is_null() {
            "dynamic HIP loader unavailable".into()
        } else {
            unsafe { CStr::from_ptr(pointer) }
                .to_string_lossy()
                .into_owned()
        }
    }
    // Exact R0600 device-properties layout from pinned HIP 7.1.1 header.
    #[repr(C)]
    #[allow(non_snake_case)]
    struct DeviceProperties {
        name: [c_char; 256],
        uuid: [c_char; 16],
        luid: [c_char; 8],
        luidDeviceNodeMask: u32,
        totalGlobalMem: usize,
        sharedMemPerBlock: usize,
        regsPerBlock: i32,
        warpSize: i32,
        memPitch: usize,
        maxThreadsPerBlock: i32,
        maxThreadsDim: [i32; 3],
        maxGridSize: [i32; 3],
        clockRate: i32,
        totalConstMem: usize,
        major: i32,
        minor: i32,
        textureAlignment: usize,
        texturePitchAlignment: usize,
        deviceOverlap: i32,
        multiProcessorCount: i32,
        kernelExecTimeoutEnabled: i32,
        integrated: i32,
        canMapHostMemory: i32,
        computeMode: i32,
        maxTexture1D: i32,
        maxTexture1DMipmap: i32,
        maxTexture1DLinear: i32,
        maxTexture2D: [i32; 2],
        maxTexture2DMipmap: [i32; 2],
        maxTexture2DLinear: [i32; 3],
        maxTexture2DGather: [i32; 2],
        maxTexture3D: [i32; 3],
        maxTexture3DAlt: [i32; 3],
        maxTextureCubemap: i32,
        maxTexture1DLayered: [i32; 2],
        maxTexture2DLayered: [i32; 3],
        maxTextureCubemapLayered: [i32; 2],
        maxSurface1D: i32,
        maxSurface2D: [i32; 2],
        maxSurface3D: [i32; 3],
        maxSurface1DLayered: [i32; 2],
        maxSurface2DLayered: [i32; 3],
        maxSurfaceCubemap: i32,
        maxSurfaceCubemapLayered: [i32; 2],
        surfaceAlignment: usize,
        concurrentKernels: i32,
        ECCEnabled: i32,
        pciBusID: i32,
        pciDeviceID: i32,
        pciDomainID: i32,
        tccDriver: i32,
        asyncEngineCount: i32,
        unifiedAddressing: i32,
        memoryClockRate: i32,
        memoryBusWidth: i32,
        l2CacheSize: i32,
        persistingL2CacheMaxSize: i32,
        maxThreadsPerMultiProcessor: i32,
        streamPrioritiesSupported: i32,
        globalL1CacheSupported: i32,
        localL1CacheSupported: i32,
        sharedMemPerMultiprocessor: usize,
        regsPerMultiprocessor: i32,
        managedMemory: i32,
        isMultiGpuBoard: i32,
        multiGpuBoardGroupID: i32,
        hostNativeAtomicSupported: i32,
        singleToDoublePrecisionPerfRatio: i32,
        pageableMemoryAccess: i32,
        concurrentManagedAccess: i32,
        computePreemptionSupported: i32,
        canUseHostPointerForRegisteredMem: i32,
        cooperativeLaunch: i32,
        cooperativeMultiDeviceLaunch: i32,
        sharedMemPerBlockOptin: usize,
        pageableMemoryAccessUsesHostPageTables: i32,
        directManagedMemAccessFromHost: i32,
        maxBlocksPerMultiProcessor: i32,
        accessPolicyMaxWindowSize: i32,
        reservedSharedMemPerBlock: usize,
        hostRegisterSupported: i32,
        sparseHipArraySupported: i32,
        hostRegisterReadOnlySupported: i32,
        timelineSemaphoreInteropSupported: i32,
        memoryPoolsSupported: i32,
        gpuDirectRDMASupported: i32,
        gpuDirectRDMAFlushWritesOptions: u32,
        gpuDirectRDMAWritesOrdering: i32,
        memoryPoolSupportedHandleTypes: u32,
        deferredMappingHipArraySupported: i32,
        ipcEventSupported: i32,
        clusterLaunch: i32,
        unifiedFunctionPointers: i32,
        reserved: [i32; 63],
        hipReserved: [i32; 32],
        gcnArchName: [c_char; 256],
        maxSharedMemoryPerMultiProcessor: usize,
        clockInstructionRate: i32,
        arch: u32,
        hdpMemFlushCntl: *mut u32,
        hdpRegFlushCntl: *mut u32,
        cooperativeMultiDeviceUnmatchedFunc: i32,
        cooperativeMultiDeviceUnmatchedGridDim: i32,
        cooperativeMultiDeviceUnmatchedBlockDim: i32,
        cooperativeMultiDeviceUnmatchedSharedMem: i32,
        isLargeBar: i32,
        asicRevision: i32,
    }

    // Pinned AMD HIP ABI: hipDeviceptr_t is void*, not CUDA's unsigned 64-bit integer.
    struct Api {
        library: Library,
        identity: HipLibraryIdentity,
        init: unsafe extern "C" fn(u32) -> i32,
        version: unsafe extern "C" fn(*mut i32) -> i32,
        count: unsafe extern "C" fn(*mut i32) -> i32,
        properties: unsafe extern "C" fn(*mut DeviceProperties, i32) -> i32,
        get_device: unsafe extern "C" fn(*mut i32) -> i32,
        set_device: unsafe extern "C" fn(i32) -> i32,
        alloc: unsafe extern "C" fn(*mut Handle, usize) -> i32,
        free: unsafe extern "C" fn(Handle) -> i32,
        htod: unsafe extern "C" fn(Handle, *const c_void, usize) -> i32,
        dtoh: unsafe extern "C" fn(*mut c_void, Handle, usize) -> i32,
        stream_create: unsafe extern "C" fn(*mut Handle, u32) -> i32,
        stream_destroy: unsafe extern "C" fn(Handle) -> i32,
        stream_wait: unsafe extern "C" fn(Handle) -> i32,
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
                .map_err(|_| error(ErrorKind::Invalid, "dlopen", "runtime path contains NUL"))?;
            if !path.contains('/') {
                return Err(error(
                    ErrorKind::Invalid,
                    "library-identity",
                    "explicit filesystem path required; SONAME search is not an identity binding",
                ));
            }
            let mut identity_file = File::open(path).map_err(identity_io)?;
            let before = identity_file.metadata().map_err(identity_io)?;
            if !before.is_file() || before.len() == 0 || before.len() > MAX_LIBRARY_BYTES {
                return Err(error(
                    ErrorKind::Budget,
                    "library-identity",
                    "runtime must be a nonempty regular file within the library byte budget",
                ));
            }
            let resolved = std::fs::canonicalize(path).map_err(identity_io)?;
            if file_stamp(&std::fs::metadata(&resolved).map_err(identity_io)?)
                != file_stamp(&before)
            {
                return Err(error(
                    ErrorKind::Invalid,
                    "library-identity",
                    "runtime path changed during descriptor capture",
                ));
            }
            let mut bytes = Vec::with_capacity(before.len() as usize);
            (&mut identity_file)
                .take(MAX_LIBRARY_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(identity_io)?;
            if bytes.len() as u64 != before.len()
                || file_stamp(&identity_file.metadata().map_err(identity_io)?)
                    != file_stamp(&before)
            {
                return Err(error(
                    ErrorKind::Invalid,
                    "library-identity",
                    "runtime file changed during hashing",
                ));
            }
            let sha256 = crate::digest::sha256_hex(&bytes);
            drop(bytes);
            let handle = unsafe { dlopen(name.as_ptr(), 2) };
            if handle.is_null() {
                return Err(error(ErrorKind::Unavailable, "dlopen", loader_error()));
            }
            let library = Library {
                handle,
                retain: false,
                identity_file: Some(identity_file),
            };
            macro_rules! symbol {
                ($name:literal, $ty:ty) => {{
                    let name = CString::new($name).unwrap();
                    let address = unsafe { dlsym(handle, name.as_ptr()) };
                    if address.is_null() {
                        return Err(error(
                            ErrorKind::Unavailable,
                            "dlsym",
                            concat!("missing HIP symbol ", $name),
                        ));
                    }
                    unsafe { std::mem::transmute::<Handle, $ty>(address) }
                }};
            }
            let init = symbol!("hipInit", unsafe extern "C" fn(u32) -> i32);
            verify_mapped_inode(init as *const c_void as usize, &before)?;
            if file_stamp(
                &library
                    .identity_file
                    .as_ref()
                    .unwrap()
                    .metadata()
                    .map_err(identity_io)?,
            ) != file_stamp(&before)
            {
                return Err(error(
                    ErrorKind::Invalid,
                    "library-identity",
                    "runtime file changed during native loading",
                ));
            }
            let identity = HipLibraryIdentity {
                path: path.into(),
                resolved_path: resolved
                    .to_str()
                    .ok_or_else(|| {
                        error(
                            ErrorKind::Invalid,
                            "library-identity",
                            "resolved path is not UTF-8",
                        )
                    })?
                    .into(),
                sha256,
                device: before.dev(),
                inode: before.ino(),
            };
            Ok(Self {
                library,
                identity,
                init,
                version: symbol!(
                    "hipRuntimeGetVersion",
                    unsafe extern "C" fn(*mut i32) -> i32
                ),
                count: symbol!("hipGetDeviceCount", unsafe extern "C" fn(*mut i32) -> i32),
                properties: symbol!(
                    "hipGetDevicePropertiesR0600",
                    unsafe extern "C" fn(*mut DeviceProperties, i32) -> i32
                ),
                get_device: symbol!("hipGetDevice", unsafe extern "C" fn(*mut i32) -> i32),
                set_device: symbol!("hipSetDevice", unsafe extern "C" fn(i32) -> i32),
                alloc: symbol!("hipMalloc", unsafe extern "C" fn(*mut Handle, usize) -> i32),
                free: symbol!("hipFree", unsafe extern "C" fn(Handle) -> i32),
                htod: symbol!(
                    "hipMemcpyHtoD",
                    unsafe extern "C" fn(Handle, *const c_void, usize) -> i32
                ),
                dtoh: symbol!(
                    "hipMemcpyDtoH",
                    unsafe extern "C" fn(*mut c_void, Handle, usize) -> i32
                ),
                stream_create: symbol!(
                    "hipStreamCreateWithFlags",
                    unsafe extern "C" fn(*mut Handle, u32) -> i32
                ),
                stream_destroy: symbol!("hipStreamDestroy", unsafe extern "C" fn(Handle) -> i32),
                stream_wait: symbol!("hipStreamSynchronize", unsafe extern "C" fn(Handle) -> i32),
                module_load: symbol!(
                    "hipModuleLoadData",
                    unsafe extern "C" fn(*mut Handle, *const c_void) -> i32
                ),
                module_unload: symbol!("hipModuleUnload", unsafe extern "C" fn(Handle) -> i32),
                function: symbol!(
                    "hipModuleGetFunction",
                    unsafe extern "C" fn(*mut Handle, Handle, *const c_char) -> i32
                ),
                event_create: symbol!(
                    "hipEventCreateWithFlags",
                    unsafe extern "C" fn(*mut Handle, u32) -> i32
                ),
                event_record: symbol!(
                    "hipEventRecord",
                    unsafe extern "C" fn(Handle, Handle) -> i32
                ),
                event_query: symbol!("hipEventQuery", unsafe extern "C" fn(Handle) -> i32),
                event_wait: symbol!("hipEventSynchronize", unsafe extern "C" fn(Handle) -> i32),
                event_destroy: symbol!("hipEventDestroy", unsafe extern "C" fn(Handle) -> i32),
                launch: symbol!(
                    "hipModuleLaunchKernel",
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
            })
        }
    }
    fn compatible_target(architecture: AmdArchitecture, actual: &str) -> bool {
        let mut parts = actual.split(':');
        if parts.next() != Some(architecture.name()) {
            return false;
        }
        let mut xnack = None;
        let mut sramecc = None;
        for feature in parts {
            match feature {
                "xnack-" if xnack.is_none() => xnack = Some(false),
                "xnack+" if xnack.is_none() => xnack = Some(true),
                "sramecc-" if sramecc.is_none() => sramecc = Some(false),
                "sramecc+" if sramecc.is_none() => sramecc = Some(true),
                _ => return false,
            }
        }
        architecture != AmdArchitecture::Gfx900 || xnack == Some(false)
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
        pub runtime_version: i32,
        pub device_target: String,
        pub library: HipLibraryIdentity,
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
        pub code_object_sha256: String,
        pub artifact_certificate: serde_json::Value,
        pub outputs: Vec<Output>,
        /// Present only for a completed sealed multi-pass program job.
        pub program: Option<ProgramReport>,
    }
    /// What a completed program job proves: which sealed program and code objects ran, and
    /// that the private fault word was read back clean. It carries no output bytes.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct ProgramReport {
        pub program_sha256: String,
        pub code_object_sha256: Vec<String>,
        pub passes: usize,
    }
    /// Modules of one sealed program, bound to one runtime generation and program digest.
    #[derive(Clone, Debug)]
    pub struct ProgramKernels {
        owner: u64,
        program_sha256: String,
        kernels: Vec<Kernel>,
    }
    impl ProgramKernels {
        /// The loaded module of each pass kernel, in sealed program order.
        pub fn kernels(&self) -> &[Kernel] {
            &self.kernels
        }
    }
    #[derive(Clone, Debug)]
    pub struct BufferSnapshot {
        pub element: Option<GpuType>,
        pub length: usize,
        pub validity: bool,
        pub readers: usize,
        pub writer: bool,
    }
    struct Allocation {
        pointer: Handle,
        bytes: usize,
        element: Option<GpuType>,
        valid: bool,
        readers: usize,
        writer: Option<u64>,
    }
    struct Module {
        handle: Handle,
        function: Handle,
        artifact: AmdArtifact,
        certificate: serde_json::Value,
        _code_object: Vec<u8>,
        sha256: String,
    }
    /// Resources a multi-pass program job owns until it is collected.
    struct ProgramJob {
        program_sha256: String,
        code_object_sha256: Vec<String>,
        kernels: Vec<u64>,
        passes: usize,
        fault: Option<(FaultClass, u32)>,
        fault_buffer: u64,
        /// Scratch and fault allocations, in allocation order.
        private: Vec<u64>,
    }
    struct Submission {
        event: Handle,
        stream: u64,
        kernel: u64,
        bindings: Vec<(u64, Access)>,
        fault: Option<u64>,
        length: u32,
        canceled: bool,
        quarantine: Option<HipError>,
        program: Option<ProgramJob>,
    }
    /// Serialize sealed parameters into 8-byte aligned argument words, rejecting any
    /// reflected layout that is not an in-range, aligned 4- or 8-byte field.
    fn pack_arguments(
        artifact: &AmdArtifact,
        mut value: impl FnMut(&AmdParameterKind) -> Result<u64>,
    ) -> Result<Vec<u64>> {
        let mut words = vec![0u64; artifact.parameter_bytes().div_ceil(8)];
        let bytes = unsafe {
            std::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), words.len() * 8)
        };
        for parameter in artifact.parameters() {
            let value = value(&parameter.kind)?;
            let end = parameter
                .offset
                .checked_add(parameter.size)
                .ok_or_else(|| {
                    error(
                        ErrorKind::Invalid,
                        "parameters",
                        "reflected parameter range overflows",
                    )
                })?;
            if !matches!(parameter.size, 4 | 8)
                || parameter.alignment == 0
                || parameter.alignment > 8
                || parameter.offset % parameter.alignment != 0
                || end > bytes.len()
            {
                return Err(error(
                    ErrorKind::Invalid,
                    "parameters",
                    "invalid sealed parameter layout",
                ));
            }
            bytes[parameter.offset..end].copy_from_slice(&value.to_le_bytes()[..parameter.size]);
        }
        Ok(words)
    }
    fn scalar_word(scalar: Scalar, ty: GpuType) -> Result<u64> {
        if scalar.ty() != ty {
            return Err(error(ErrorKind::Invalid, "submit", "scalar type mismatch"));
        }
        Ok(u64::from(match scalar {
            Scalar::F32(v) if v.is_finite() => v.to_bits(),
            Scalar::F32(_) => {
                return Err(error(ErrorKind::Numeric, "submit", "nonfinite scalar"));
            }
            Scalar::I32(v) => v as u32,
            Scalar::U32(v) => v,
            Scalar::Bool(v) => u32::from(v),
        }))
    }
    pub struct HipRuntime {
        api: Api,
        state: RuntimeState,
        runtime_version: i32,
        target: String,
        properties: DeviceProperties,
        device: i32,
        options: HipOptions,
        owner: u64,
        next: u64,
        allocated: usize,
        buffers: BTreeMap<u64, Allocation>,
        streams: BTreeMap<u64, Handle>,
        modules: BTreeMap<u64, Module>,
        jobs: BTreeMap<u64, Submission>,
        _thread_bound: PhantomData<Rc<()>>,
    }
    impl HipRuntime {
        /// # Safety
        /// The explicitly selected library must be a trusted AMD HIP 7.1 ABI-compatible runtime.
        /// Loading it executes native code. No device sandbox or hardware qualification is implied.
        /// `path` must be an explicit filesystem path. Loaded library inodes must not be modified
        /// in place; atomic pathname replacement is detected without attributing replacement bytes.
        pub unsafe fn load(path: &str, options: HipOptions) -> Result<Self> {
            options.validate()?;
            let owner = OWNERS.reserve()?;
            let api = unsafe { Api::load(path) }?;
            let init = unsafe { (api.init)(0) };
            if init == 100 {
                return Err(HipError {
                    kind: ErrorKind::Unavailable,
                    operation: "hipInit",
                    driver_code: Some(init),
                    detail: "AMD HIP device unavailable".into(),
                });
            }
            checked(init, "hipInit")?;
            let mut version = 0;
            checked(
                unsafe { (api.version)(&mut version) },
                "hipRuntimeGetVersion",
            )?;
            if version < options.minimum_runtime_version || version / 100_000 != 701 {
                return Err(error(
                    ErrorKind::Unsupported,
                    "runtime-profile",
                    "runtime must match explicit HIP 7.1 ABI profile and minimum version",
                ));
            }
            let mut count = 0;
            let code = unsafe { (api.count)(&mut count) };
            if code == 100 || code == 0 && options.device_ordinal >= count {
                return Err(HipError {
                    kind: ErrorKind::Unavailable,
                    operation: "hipGetDeviceCount",
                    driver_code: (code != 0).then_some(code),
                    detail: "requested AMD HIP device unavailable".into(),
                });
            }
            checked(code, "hipGetDeviceCount")?;
            let mut properties: DeviceProperties = unsafe { std::mem::zeroed() };
            checked(
                unsafe { (api.properties)(&mut properties, options.device_ordinal) },
                "hipGetDevicePropertiesR0600",
            )?;
            let terminated = properties
                .gcnArchName
                .iter()
                .position(|c| *c == 0)
                .ok_or_else(|| {
                    error(
                        ErrorKind::Invalid,
                        "device-target",
                        "unterminated AMD architecture name",
                    )
                })?;
            let bytes: Vec<u8> = properties.gcnArchName[..terminated]
                .iter()
                .map(|c| *c as u8)
                .collect();
            let target = String::from_utf8(bytes).map_err(|_| {
                error(
                    ErrorKind::Invalid,
                    "device-target",
                    "architecture name is not UTF-8",
                )
            })?;
            if !AmdArchitecture::ALL
                .iter()
                .any(|a| compatible_target(*a, &target))
            {
                return Err(error(
                    ErrorKind::Unsupported,
                    "device-target",
                    format!("unsupported actual AMD target {target}"),
                ));
            }
            let device = options.device_ordinal;
            Ok(Self {
                api,
                state: RuntimeState::Active,
                runtime_version: version,
                target,
                properties,
                device,
                options,
                owner,
                next: 1,
                allocated: 0,
                buffers: BTreeMap::new(),
                streams: BTreeMap::new(),
                modules: BTreeMap::new(),
                jobs: BTreeMap::new(),
                _thread_bound: PhantomData,
            })
        }
        pub fn snapshot(&self) -> RuntimeSnapshot {
            RuntimeSnapshot {
                state: self.state,
                runtime_version: self.runtime_version,
                device_target: self.target.clone(),
                library: self.api.identity.clone(),
                allocated_bytes: self.allocated,
                buffers: self.buffers.len(),
                streams: self.streams.len(),
                pending_jobs: self.jobs.len(),
                modules: self.modules.len(),
            }
        }
        fn quarantine(&mut self, failure: HipError) {
            self.state = RuntimeState::Quarantined;
            for job in self.jobs.values_mut() {
                job.quarantine = Some(failure.clone());
                for (id, access) in &job.bindings {
                    if *access == Access::InOut
                        && let Some(buffer) = self.buffers.get_mut(id)
                    {
                        buffer.valid = false;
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
        fn on_device<T>(&mut self, action: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
            self.active()?;
            self.bind_device(action)
        }
        fn bind_device<T>(&mut self, action: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
            let mut previous = 0;
            if let Err(failure) = checked(
                unsafe { (self.api.get_device)(&mut previous) },
                "hipGetDevice",
            ) {
                self.quarantine(failure.clone());
                return Err(failure);
            }
            if let Err(failure) = checked(
                unsafe { (self.api.set_device)(self.device) },
                "hipSetDevice",
            ) {
                let _ = unsafe { (self.api.set_device)(previous) };
                self.quarantine(failure.clone());
                return Err(failure);
            }
            let result = action(self);
            let restored = checked(unsafe { (self.api.set_device)(previous) }, "hipSetDevice");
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
            let mut pointer = ptr::null_mut();
            if bytes != 0 {
                checked(
                    unsafe { (self.api.alloc)(&mut pointer, bytes) },
                    "hipMalloc",
                )?;
                let address = pointer as usize;
                let end = address.checked_add(bytes);
                if pointer.is_null()
                    || !address.is_multiple_of(4)
                    || end.is_none()
                    || self.buffers.values().any(|b| {
                        !b.pointer.is_null()
                            && address < b.pointer as usize + b.bytes
                            && (b.pointer as usize) < end.unwrap()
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
            self.on_device(|this| {
                let id = this.allocate(bytes.len(), Some(element))?;
                let pointer = this.buffers[&id].pointer;
                if !bytes.is_empty() {
                    checked(
                        unsafe { (this.api.htod)(pointer, bytes.as_ptr().cast(), bytes.len()) },
                        "hipMemcpyHtoD",
                    )?;
                }
                this.buffers.get_mut(&id).unwrap().valid = true;
                Ok(Buffer {
                    owner: this.owner,
                    id,
                })
            })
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
            self.on_device(|this| {
                let pointer = this.buffers[&buffer.id].pointer;
                this.buffers.get_mut(&buffer.id).unwrap().valid = false;
                if !bytes.is_empty() {
                    checked(
                        unsafe { (this.api.htod)(pointer, bytes.as_ptr().cast(), bytes.len()) },
                        "hipMemcpyHtoD",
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
            self.on_device(|this| {
                let b = &this.buffers[&buffer.id];
                let mut bytes = vec![0; b.bytes];
                if !bytes.is_empty() {
                    checked(
                        unsafe { (this.api.dtoh)(bytes.as_mut_ptr().cast(), b.pointer, b.bytes) },
                        "hipMemcpyDtoH",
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
            self.on_device(|this| {
                let b = &this.buffers[&buffer.id];
                if !b.pointer.is_null() {
                    checked(unsafe { (this.api.free)(b.pointer) }, "hipFree")?;
                }
                this.allocated -= b.bytes;
                this.buffers.remove(&buffer.id);
                Ok(())
            })
        }
        pub fn create_stream(&mut self) -> Result<Stream> {
            self.on_device(|this| {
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
                    "hipStreamCreateWithFlags",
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
            self.on_device(|this| {
                checked(
                    unsafe { (this.api.stream_destroy)(handle) },
                    "hipStreamDestroy",
                )?;
                this.streams.remove(&stream.id);
                Ok(())
            })
        }
        /// Select the exact observed device member of a sealed ahead-of-time package.
        /// Contract and membership failures never enter HIP module loading or compile code.
        pub fn load_package(
            &mut self,
            package: &AmdCodeObjectPackage,
            expected: &AmdArtifact,
        ) -> Result<Kernel> {
            self.active()?;
            let architecture = AmdArchitecture::parse(
                self.target.split(':').next().unwrap_or_default(),
            )
            .map_err(|diagnostic| {
                error(
                    ErrorKind::Unsupported,
                    "architecture",
                    diagnostic.to_string(),
                )
            })?;
            let compiled = package
                .select(architecture, expected)
                .map_err(|diagnostic| {
                    let kind = if package
                        .images()
                        .iter()
                        .any(|image| image.artifact().architecture() == architecture)
                    {
                        ErrorKind::Invalid
                    } else {
                        ErrorKind::Unsupported
                    };
                    error(kind, "package", diagnostic.to_string())
                })?;
            // Preserve final feature checks, cache identity and certificate retention.
            self.load_kernel(compiled)
        }
        /// Load only the sealed result of the shared checked AMDGPU compiler path.
        /// The HIP code-object route and bounded runtime profile are explicit options.
        pub fn load_kernel(&mut self, compiled: &CompiledAmdArtifact) -> Result<Kernel> {
            self.active()?;
            let artifact = compiled.artifact();
            if !compatible_target(artifact.architecture(), &self.target) {
                return Err(error(
                    ErrorKind::Unsupported,
                    "architecture",
                    "code object target is not compatible with actual AMD device target",
                ));
            }
            if compiled.code_object().len() > 1_048_576 {
                return Err(error(
                    ErrorKind::Budget,
                    "module",
                    "code-object byte budget exhausted",
                ));
            }
            let certificate = compiled.certificate();
            if let Some((&id, _)) = self.modules.iter().find(|(_, m)| {
                m.sha256 == compiled.code_object_sha256()
                    && m.artifact.reflection() == artifact.reflection()
                    && m.certificate == certificate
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
            let code_object = compiled.code_object().to_vec();
            let entry = CString::new(artifact.entry_point())
                .map_err(|_| error(ErrorKind::Invalid, "module", "entry name contains NUL"))?;
            self.on_device(|this| {
                let max_threads = this.properties.maxThreadsPerBlock;
                let max_block = this.properties.maxThreadsDim[0];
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
                    unsafe { (this.api.module_load)(&mut handle, code_object.as_ptr().cast()) },
                    "hipModuleLoadData",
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
                        _code_object: code_object,
                        sha256: compiled.code_object_sha256().into(),
                        certificate,
                    },
                );
                let mut function = ptr::null_mut();
                if let Err(failure) = checked(
                    unsafe { (this.api.function)(&mut function, handle, entry.as_ptr()) },
                    "hipModuleGetFunction",
                ) {
                    // An unusable module is unloaded and forgotten, so neither the module
                    // budget nor a later load of the same code object (which would find a
                    // module with no function) is poisoned. If the unload also fails, the
                    // module and both failures stay tracked under quarantine.
                    match checked(
                        unsafe { (this.api.module_unload)(handle) },
                        "hipModuleUnload",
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
                .filter(|p| matches!(p.kind, AmdParameterKind::Scalar { .. }))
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
                if record.element != Some(binding.element)
                    || !record.valid
                    || record.bytes / 4 < (length as usize)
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
                physical.push((record.pointer as usize as u64, (record.bytes / 4) as u64));
            }
            let mut argument_words = pack_arguments(artifact, |kind| {
                Ok(match *kind {
                    AmdParameterKind::StoragePointer { binding } => physical[binding].0,
                    AmdParameterKind::StorageLength { binding } => physical[binding].1,
                    AmdParameterKind::LogicalLength => u64::from(length),
                    AmdParameterKind::FaultPointer => 0,
                    AmdParameterKind::Scalar { parameter, ty } => {
                        scalar_word(scalars[parameter], ty)?
                    }
                })
            })?;
            let descriptors = artifact.parameters().to_vec();
            let block = artifact.workgroup_size();
            let groups = length.div_ceil(block);
            let function = module.function;
            self.on_device(|this| {
                if length != 0 {
                    let grid_limit = this.properties.maxGridSize[0];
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
                            program: None,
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
                    "hipMemcpyHtoD",
                )?;
                let mut event = ptr::null_mut();
                checked(
                    unsafe { (this.api.event_create)(&mut event, 2) },
                    "hipEventCreateWithFlags",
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
                        program: None,
                    },
                );
                let base = argument_words.as_mut_ptr().cast::<u8>();
                let mut pointers = Vec::with_capacity(descriptors.len());
                for parameter in &descriptors {
                    let address = unsafe { base.add(parameter.offset) };
                    if parameter.kind == AmdParameterKind::FaultPointer {
                        unsafe {
                            ptr::copy_nonoverlapping(
                                (fault_pointer as usize as u64).to_le_bytes().as_ptr(),
                                address,
                                8,
                            );
                        }
                    }
                    pointers.push(address.cast::<c_void>());
                }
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
                    "hipModuleLaunchKernel",
                )?;
                checked(
                    unsafe { (this.api.event_record)(event, stream_handle) },
                    "hipEventRecord",
                )?;
                Ok(Job {
                    owner: this.owner,
                    id,
                })
            })
        }
        /// Load every real code object of one sealed AMDGPU program. There is no run-time
        /// compilation and no cross-target substitution: each module passes the elementwise
        /// target, feature and device-limit checks.
        pub fn load_program(&mut self, program: &CompiledAmdProgram) -> Result<ProgramKernels> {
            self.active()?;
            let mut kernels = Vec::with_capacity(program.images().len());
            for image in program.images() {
                kernels.push(self.load_kernel(image)?);
            }
            Ok(ProgramKernels {
                owner: self.owner,
                program_sha256: program.sha256().into(),
                kernels,
            })
        }
        /// Run every pass of a sealed program in stream order and wait for completion:
        /// [`Self::submit_program`] followed by [`Self::wait`].
        pub fn run_program(
            &mut self,
            stream: Stream,
            program: &CompiledAmdProgram,
            loaded: &ProgramKernels,
            inputs: &[Buffer],
            output: Buffer,
        ) -> Result<ProgramReport> {
            let job = self.submit_program(stream, program, loaded, inputs, output)?;
            self.wait(job)?.program.ok_or_else(|| {
                error(
                    ErrorKind::Invalid,
                    "program",
                    "completed program job carries no report",
                )
            })
        }
        /// Asynchronous multi-pass submission under the elementwise lease contract, the same
        /// contract as the CUDA native-program route. Admission checks run before anything is
        /// allocated. A submitted job leases every input read-only and the output exclusively
        /// (marking it invalid) and owns its private scratch and fault word until
        /// [`Self::poll`] or [`Self::wait`] collects it; a forgotten job keeps all of that, and
        /// the stream, until collected or the runtime is disposed. The output is valid again
        /// only when every pass and the private fault word are clean. A faulted, canceled or
        /// failed job leaves it invalid. This is fake-driver and protocol evidence only until
        /// an AMD device executes a program.
        pub fn submit_program(
            &mut self,
            stream: Stream,
            program: &CompiledAmdProgram,
            loaded: &ProgramKernels,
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
                    "program",
                    "kernels do not belong to this sealed program and device generation",
                ));
            }
            for (kernel, image) in loaded.kernels.iter().zip(program.images()) {
                if self.module(*kernel)?.sha256 != image.code_object_sha256() {
                    return Err(error(
                        ErrorKind::Invalid,
                        "program",
                        "loaded module differs from the sealed program code object",
                    ));
                }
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
                    "program",
                    "input count mismatch or storage aliases between bindings",
                ));
            }
            for (buffer, resource) in all.iter().zip(plan.resources()) {
                let record = self.allocation(*buffer)?;
                if record.writer.is_some() || *buffer == output && record.readers != 0 {
                    return Err(error(
                        ErrorKind::Lease,
                        "program",
                        "incompatible persistent access lease",
                    ));
                }
                if record.element != Some(resource.element)
                    || !record.valid
                    || record.bytes != resource.elements as usize * 4
                {
                    return Err(error(
                        ErrorKind::Invalid,
                        "program",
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
            let outcome = self.on_device(|this| {
                this.launch_program(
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
                // allocation and the event until runtime teardown.
                job.quarantine = Some(failure.clone());
                return Err(failure);
            }
            // Nothing was launched: release what this call took. The output stays invalid.
            for input in inputs {
                self.buffers.get_mut(&input.id).unwrap().readers -= 1;
            }
            self.buffers.get_mut(&output.id).unwrap().writer = None;
            if self.state == RuntimeState::Active {
                let _ = self.bind_device(|this| {
                    while let Some(&pid) = private.last() {
                        let record = &this.buffers[&pid];
                        if !record.pointer.is_null() {
                            checked(unsafe { (this.api.free)(record.pointer) }, "hipFree")?;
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
        fn launch_program(
            &mut self,
            id: u64,
            stream: Stream,
            stream_handle: Handle,
            program: &CompiledAmdProgram,
            loaded: &ProgramKernels,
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
                pointers.push(pointer as usize as u64);
                extents.push(u64::from(resource.elements));
            }
            let fault = self.allocate(4, None)?;
            private.push(fault);
            let fault_pointer = self.buffers[&fault].pointer;
            checked(
                unsafe { (self.api.htod)(fault_pointer, (&u32::MAX as *const u32).cast(), 4) },
                "hipMemcpyHtoD",
            )?;
            let limits = self.properties.maxGridSize;
            if limits.iter().any(|limit| *limit <= 0)
                || plan.passes().iter().any(|pass| {
                    pass.grid
                        .iter()
                        .zip(limits)
                        .any(|(extent, limit)| *extent > limit as u32)
                })
            {
                return Err(error(
                    ErrorKind::Unsupported,
                    "schedule",
                    "grid exceeds actual device limits",
                ));
            }
            // Build and validate every pass's arguments before any native object exists, so a
            // malformed sealed layout or scalar never leaves a half-launched job.
            let mut blocks = Vec::with_capacity(plan.passes().len());
            for pass in plan.passes() {
                let module = self.module(loaded.kernels[pass.kernel])?;
                let words = pack_arguments(&module.artifact, |kind| {
                    Ok(match *kind {
                        AmdParameterKind::StoragePointer { binding } => {
                            pointers[pass.bindings[binding] as usize]
                        }
                        AmdParameterKind::StorageLength { binding } => {
                            extents[pass.bindings[binding] as usize]
                        }
                        AmdParameterKind::LogicalLength => u64::from(pass.logical_length),
                        AmdParameterKind::FaultPointer => fault_pointer as usize as u64,
                        AmdParameterKind::Scalar { parameter, ty } => {
                            scalar_word(pass.scalars[parameter], ty)?
                        }
                    })
                })?;
                blocks.push((module.function, module.artifact.workgroup_size(), words));
            }
            let mut event = ptr::null_mut();
            checked(
                unsafe { (self.api.event_create)(&mut event, 2) },
                "hipEventCreateWithFlags",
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
                    program: Some(ProgramJob {
                        program_sha256: program.sha256().into(),
                        code_object_sha256: program
                            .images()
                            .iter()
                            .map(|image| image.code_object_sha256().to_owned())
                            .collect(),
                        kernels: loaded.kernels.iter().map(|k| k.id).collect(),
                        passes: plan.passes().len(),
                        fault: plan.fault(),
                        fault_buffer: fault,
                        private: std::mem::take(private),
                    }),
                },
            );
            for (pass, (function, block, words)) in plan.passes().iter().zip(&mut blocks) {
                let base = words.as_mut_ptr().cast::<u8>();
                let module = self.module(loaded.kernels[pass.kernel])?;
                let mut arguments: Vec<*mut c_void> = module
                    .artifact
                    .parameters()
                    .iter()
                    .map(|parameter| unsafe { base.add(parameter.offset) }.cast::<c_void>())
                    .collect();
                checked(
                    unsafe {
                        (self.api.launch)(
                            *function,
                            pass.grid[0],
                            pass.grid[1],
                            pass.grid[2],
                            *block,
                            1,
                            1,
                            0,
                            stream_handle,
                            arguments.as_mut_ptr(),
                            ptr::null_mut(),
                        )
                    },
                    "hipModuleLaunchKernel",
                )?;
            }
            checked(
                unsafe { (self.api.event_record)(event, stream_handle) },
                "hipEventRecord",
            )
        }
        fn finish_program(&mut self, id: u64) -> Result<JobOutput> {
            let job = &self.jobs[&id];
            let program = job.program.as_ref().expect("program job");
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
                            self.buffers[&program.fault_buffer].pointer,
                            4,
                        )
                    },
                    "hipMemcpyDtoH",
                )?;
                if key != u32::MAX {
                    failure = Some(Self::program_fault(program.fault, key));
                }
            }
            let report = ProgramReport {
                program_sha256: program.program_sha256.clone(),
                code_object_sha256: program.code_object_sha256.clone(),
                passes: program.passes,
            };
            let event = job.event;
            // Completion alone does not license release if native cleanup fails.
            if !event.is_null() {
                checked(
                    unsafe { (self.api.event_destroy)(event) },
                    "hipEventDestroy",
                )?;
                self.jobs.get_mut(&id).unwrap().event = ptr::null_mut();
            }
            while let Some(&pid) = self.jobs[&id].program.as_ref().unwrap().private.last() {
                let record = &self.buffers[&pid];
                if !record.pointer.is_null() {
                    checked(unsafe { (self.api.free)(record.pointer) }, "hipFree")?;
                }
                self.allocated -= record.bytes;
                self.buffers.remove(&pid);
                self.jobs
                    .get_mut(&id)
                    .unwrap()
                    .program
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
                    code_object_sha256: report.program_sha256.clone(),
                    artifact_certificate: serde_json::Value::Null,
                    outputs: Vec::new(),
                    program: Some(report),
                }),
            }
        }
        fn program_fault(fault: Option<(FaultClass, u32)>, key: u32) -> HipError {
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
            self.on_device(|this| {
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
                            "hipEventSynchronize"
                        } else {
                            "hipEventQuery"
                        },
                    )?;
                }
                this.finish(job.id).map(Some)
            })
        }
        fn finish(&mut self, id: u64) -> Result<JobOutput> {
            if self.jobs[&id].program.is_some() {
                return self.finish_program(id);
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
                    "hipMemcpyDtoH",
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
                        let mut bytes = vec![0; job.length as usize * 4];
                        if job.length != 0 {
                            let pointer = self.buffers[&job.bindings[index].0].pointer;
                            checked(
                                unsafe {
                                    (self.api.dtoh)(bytes.as_mut_ptr().cast(), pointer, bytes.len())
                                },
                                "hipMemcpyDtoH",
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
            let sha256 = module.sha256.clone();
            let artifact_certificate = module.certificate.clone();
            let event = job.event;
            let fault = job.fault;
            // Completion alone does not license release if native cleanup fails.
            if !event.is_null() {
                checked(
                    unsafe { (self.api.event_destroy)(event) },
                    "hipEventDestroy",
                )?;
                self.jobs.get_mut(&id).unwrap().event = ptr::null_mut();
            }
            if let Some(fault) = fault {
                let record = &self.buffers[&fault];
                checked(unsafe { (self.api.free)(record.pointer) }, "hipFree")?;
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
                    code_object_sha256: sha256,
                    artifact_certificate,
                    outputs,
                    program: None,
                })
            }
        }
        pub fn unload_kernel(&mut self, kernel: Kernel) -> Result<()> {
            self.active()?;
            let handle = self.module(kernel)?.handle;
            if self.jobs.values().any(|job| {
                job.kernel == kernel.id
                    || job
                        .program
                        .as_ref()
                        .is_some_and(|program| program.kernels.contains(&kernel.id))
            }) {
                return Err(error(
                    ErrorKind::Lease,
                    "module",
                    "module retained by outstanding submission",
                ));
            }
            self.on_device(|this| {
                checked(
                    unsafe { (this.api.module_unload)(handle) },
                    "hipModuleUnload",
                )?;
                this.modules.remove(&kernel.id);
                Ok(())
            })
        }
        /// Discard jobs only after every owned stream has proven completion.
        /// HIP primary contexts are borrowed: context destruction or global reset is never used.
        pub fn dispose(&mut self) -> Result<()> {
            if self.state == RuntimeState::Disposed {
                return Ok(());
            }
            self.bind_device(|this| {
                for stream in this.streams.values() {
                    checked(
                        unsafe { (this.api.stream_wait)(*stream) },
                        "hipStreamSynchronize",
                    )?;
                }
                for job in this.jobs.values_mut() {
                    if !job.event.is_null() {
                        checked(
                            unsafe { (this.api.event_destroy)(job.event) },
                            "hipEventDestroy",
                        )?;
                        job.event = ptr::null_mut();
                    }
                }
                while let Some((&id, record)) = this.buffers.first_key_value() {
                    if !record.pointer.is_null() {
                        checked(unsafe { (this.api.free)(record.pointer) }, "hipFree")?;
                    }
                    this.allocated -= record.bytes;
                    this.buffers.remove(&id);
                }
                while let Some((&id, module)) = this.modules.first_key_value() {
                    checked(
                        unsafe { (this.api.module_unload)(module.handle) },
                        "hipModuleUnload",
                    )?;
                    this.modules.remove(&id);
                }
                while let Some((&id, stream)) = this.streams.first_key_value() {
                    checked(
                        unsafe { (this.api.stream_destroy)(*stream) },
                        "hipStreamDestroy",
                    )?;
                    this.streams.remove(&id);
                }
                this.jobs.clear();
                Ok(())
            })?;
            self.state = RuntimeState::Disposed;
            Ok(())
        }
    }
    impl Drop for HipRuntime {
        fn drop(&mut self) {
            if self.dispose().is_err() {
                self.api.library.retain = true;
                // Preserve host code-object backing and authority records beneath uncertain native work.
                // Deliberate bounded retention lasts until process exit, not an invented cleanup success.
                std::mem::forget(std::mem::take(&mut self.modules));
                std::mem::forget(std::mem::take(&mut self.buffers));
                std::mem::forget(std::mem::take(&mut self.streams));
                std::mem::forget(std::mem::take(&mut self.jobs));
            }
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
pub struct HipRuntime;
#[cfg(not(all(
    target_os = "linux",
    target_arch = "x86_64",
    target_pointer_width = "64"
)))]
impl HipRuntime {
    /// # Safety
    /// This platform is unsupported; no native library is entered.
    pub unsafe fn load(_path: &str, _options: HipOptions) -> Result<Self> {
        Err(error(
            ErrorKind::Unsupported,
            "platform",
            "HIP adapter supports Linux x86_64 only",
        ))
    }
}
