//! Private P001-T06 comparison consumer, not a compiler architecture decision.
//! MLIR handles and LLVM Core functions come from exact mlir-sys 230.0.2.
//! LLVM verification, printing and fatal handlers use their standard C APIs.
//! Printing runs in this dedicated Linux process under a temporary file quota.
//! A native fatal write exits nonzero after inode-checked partial cleanup; it
//! never resumes potentially failed LLVM state or unwinds through C frames.
#![deny(unsafe_op_in_unsafe_fn)]

use mlir_sys::*;
use std::cell::{Cell, UnsafeCell};
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::marker::PhantomData;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::{AtomicPtr, Ordering};

const MAX_BYTES: usize = 64 * 1024 * 1024;
const PIPELINE: &str = "builtin.module(convert-math-to-llvm,convert-arith-to-llvm,convert-cf-to-llvm,convert-func-to-llvm,reconcile-unrealized-casts)";
const GPU_INPUT: &str = r#"module {
  gpu.module @bootstrap_gpu [#nvvm.target<O = 2, triple = "nvptx64-nvidia-cuda", chip = "sm_80", features = "+ptx70">] {
    llvm.func @bootstrap_kernel() attributes {nvvm.kernel} {
      llvm.return
    }
  }
}
"#;
const IRDL_INPUT: &str = r#"module {
  irdl.dialect @bootstrap_probe {
    irdl.operation @word {
      %word = irdl.is i32
      irdl.results(value: %word)
    }
  }
}
"#;

mod llvm_analysis {
    use super::{LLVMModuleRef, c_char, c_int, c_uint};
    // llvm-c/Analysis.h: LLVMReturnStatusAction is 2, LLVMBool is int.
    // Every non-null OutMessage must be released with LLVMDisposeMessage.
    unsafe extern "C" {
        pub fn LLVMVerifyModule(
            module: LLVMModuleRef,
            action: c_uint,
            message: *mut *mut c_char,
        ) -> c_int;
    }
}

mod llvm_errors {
    use super::c_char;
    // Exact llvm-c/ErrorHandling.h C ABI; no C++ adapter is linked.
    unsafe extern "C" {
        pub fn LLVMInstallFatalErrorHandler(handler: Option<unsafe extern "C" fn(*const c_char)>);
        pub fn LLVMResetFatalErrorHandler();
    }
}

struct PrintCleanup {
    path: *const c_char,
    device: u64,
    inode: u64,
}
static PRINT_CLEANUP: AtomicPtr<PrintCleanup> = AtomicPtr::new(ptr::null_mut());

fn fatal_write(bytes: &[u8]) {
    let mut written = 0;
    while written < bytes.len() {
        let count =
            unsafe { libc::write(2, bytes[written..].as_ptr().cast(), bytes.len() - written) };
        if count <= 0 {
            break;
        }
        written += count as usize;
    }
}

unsafe extern "C" fn print_fatal(reason: *const c_char) {
    // This callback allocates nothing, takes no Rust/native locks, and never
    // returns to LLVM after a fatal stream failure.
    fatal_write(b"bootstrap-rust: LLVM fatal print failure: ");
    if !reason.is_null() {
        let mut length = 0;
        while length < 65_536 && unsafe { *reason.add(length) } != 0 {
            length += 1;
        }
        fatal_write(unsafe { std::slice::from_raw_parts(reason.cast::<u8>(), length) });
    }
    fatal_write(b"\n");
    let cleanup = PRINT_CLEANUP.load(Ordering::Acquire);
    if !cleanup.is_null() {
        let cleanup = unsafe { &*cleanup };
        let mut metadata = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe { libc::lstat(cleanup.path, metadata.as_mut_ptr()) } == 0 {
            let metadata = unsafe { metadata.assume_init() };
            if metadata.st_dev == cleanup.device && metadata.st_ino == cleanup.inode {
                if unsafe { libc::unlink(cleanup.path) } != 0 {
                    fatal_write(b"bootstrap-rust: owned partial cleanup failed\n");
                }
            } else {
                fatal_write(b"bootstrap-rust: replacement output preserved during fatal cleanup\n");
            }
        }
    }
    unsafe { libc::_exit(74) }
}

fn string_ref(bytes: &[u8]) -> MlirStringRef {
    MlirStringRef {
        data: bytes.as_ptr().cast(),
        length: bytes.len(),
    }
}

fn succeeded(result: MlirLogicalResult) -> bool {
    // Bindgen does not emit Support.h's static inline helpers. Its generated
    // field preserves the exact int8_t ABI: the upstream helper tests != 0.
    result.value != 0
}

#[derive(Default)]
struct Buffer {
    bytes: Vec<u8>,
    overflow: bool,
}

unsafe extern "C" fn collect_string(chunk: MlirStringRef, data: *mut c_void) {
    unsafe {
        let buffer = &mut *data.cast::<Buffer>();
        if buffer.overflow {
            return;
        }
        if chunk.length > MAX_BYTES.saturating_sub(buffer.bytes.len()) {
            buffer.overflow = true;
            return;
        }
        if chunk.length != 0 {
            buffer
                .bytes
                .extend_from_slice(std::slice::from_raw_parts(chunk.data.cast(), chunk.length));
        }
    }
}

#[derive(Default)]
struct Diagnostics {
    count: usize,
    bytes: usize,
    overflow: bool,
    write_failed: bool,
}

unsafe extern "C" fn diagnostic_chunk(chunk: MlirStringRef, data: *mut c_void) {
    unsafe {
        let state = &mut *data.cast::<Diagnostics>();
        if state.overflow || state.write_failed {
            return;
        }
        if chunk.length > MAX_BYTES.saturating_sub(state.bytes) {
            state.overflow = true;
            return;
        }
        if chunk.length != 0 {
            state.bytes += chunk.length;
            state.write_failed = std::io::stderr()
                .write_all(std::slice::from_raw_parts(chunk.data.cast(), chunk.length))
                .is_err();
        }
    }
}

unsafe extern "C" fn handle_diagnostic(
    diagnostic: MlirDiagnostic,
    data: *mut c_void,
) -> MlirLogicalResult {
    unsafe {
        let state = &mut *data.cast::<Diagnostics>();
        state.count = state.count.saturating_add(1);
        mlirDiagnosticPrint(diagnostic, Some(diagnostic_chunk), data);
        diagnostic_chunk(string_ref(b"\n"), data);
        // The diagnostic is borrowed only for this call. No handle is retained.
        MlirLogicalResult { value: 1 }
    }
}

struct Context {
    raw: MlirContext,
    handler: MlirDiagnosticHandlerID,
    diagnostics: Box<UnsafeCell<Diagnostics>>,
}

impl Context {
    fn new() -> Result<Self, String> {
        unsafe {
            let raw = mlirContextCreate();
            if raw.ptr.is_null() {
                return Err("MLIR context creation failed".into());
            }
            // External callbacks below use Rc/Cell and never run concurrently.
            mlirContextEnableMultithreading(raw, false);
            let diagnostics = Box::new(UnsafeCell::new(Diagnostics::default()));
            let handler = mlirContextAttachDiagnosticHandler(
                raw,
                Some(handle_diagnostic),
                diagnostics.get().cast(),
                None,
            );
            let registry = mlirDialectRegistryCreate();
            if registry.ptr.is_null() {
                mlirContextDetachDiagnosticHandler(raw, handler);
                mlirContextDestroy(raw);
                return Err("MLIR dialect registry creation failed".into());
            }
            mlirRegisterAllDialects(registry);
            mlirContextAppendDialectRegistry(raw, registry);
            // Append copies registry contents; context does not take ownership.
            mlirDialectRegistryDestroy(registry);
            mlirRegisterAllLLVMTranslations(raw);
            mlirRegisterAllPasses();
            Ok(Self {
                raw,
                handler,
                diagnostics,
            })
        }
    }

    fn check_diagnostics(&self) -> Result<(), String> {
        let diagnostics = unsafe { &*self.diagnostics.get() };
        if diagnostics.overflow {
            return Err("MLIR diagnostics exceed 64 MiB".into());
        }
        if diagnostics.write_failed {
            return Err("writing real MLIR diagnostics to stderr failed".into());
        }
        Ok(())
    }

    fn diagnostic_count(&self) -> usize {
        unsafe { (*self.diagnostics.get()).count }
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        unsafe {
            mlirContextDetachDiagnosticHandler(self.raw, self.handler);
            mlirContextDestroy(self.raw);
        }
    }
}

struct Module<'context> {
    raw: MlirModule,
    _context: PhantomData<&'context Context>,
}

impl<'context> Module<'context> {
    fn parse(context: &'context Context, input: &[u8]) -> Result<Self, String> {
        let raw = unsafe { mlirModuleCreateParse(context.raw, string_ref(input)) };
        if raw.ptr.is_null() {
            return Err("MLIR parsing failed (see diagnostics)".into());
        }
        let module = Self {
            raw,
            _context: PhantomData,
        };
        context.check_diagnostics()?;
        module.verify()?;
        Ok(module)
    }

    fn operation(&self) -> MlirOperation {
        unsafe { mlirModuleGetOperation(self.raw) }
    }

    fn verify(&self) -> Result<(), String> {
        if unsafe { mlirOperationVerify(self.operation()) } {
            Ok(())
        } else {
            Err("MLIR verification failed (see diagnostics)".into())
        }
    }

    fn print(&self) -> Result<Vec<u8>, String> {
        let mut buffer = Buffer::default();
        unsafe {
            mlirOperationPrint(
                self.operation(),
                Some(collect_string),
                (&mut buffer as *mut Buffer).cast(),
            );
        }
        if buffer.overflow {
            return Err("MLIR output exceeds 64 MiB".into());
        }
        Ok(buffer.bytes)
    }
}

impl Drop for Module<'_> {
    fn drop(&mut self) {
        unsafe {
            mlirModuleDestroy(self.raw);
        }
    }
}

struct PassManager<'context> {
    raw: MlirPassManager,
    _context: PhantomData<&'context Context>,
}

impl<'context> PassManager<'context> {
    fn new(context: &'context Context) -> Result<Self, String> {
        let raw = unsafe { mlirPassManagerCreate(context.raw) };
        if raw.ptr.is_null() {
            return Err("MLIR pass manager creation failed".into());
        }
        unsafe {
            mlirPassManagerEnableVerifier(raw, true);
        }
        Ok(Self {
            raw,
            _context: PhantomData,
        })
    }

    fn pipeline(context: &'context Context, pipeline: &str) -> Result<Self, String> {
        let manager = Self::new(context)?;
        let mut errors = Buffer::default();
        let result = unsafe {
            mlirParsePassPipeline(
                mlirPassManagerGetAsOpPassManager(manager.raw),
                string_ref(pipeline.as_bytes()),
                Some(collect_string),
                (&mut errors as *mut Buffer).cast(),
            )
        };
        if errors.overflow {
            return Err("pass pipeline diagnostics exceed 64 MiB".into());
        }
        if !succeeded(result) {
            return Err(format!(
                "MLIR pipeline parsing failed: {}",
                String::from_utf8_lossy(&errors.bytes)
            ));
        }
        Ok(manager)
    }

    fn run(&self, module: &Module<'_>) -> Result<(), String> {
        if succeeded(unsafe { mlirPassManagerRunOnOp(self.raw, module.operation()) }) {
            Ok(())
        } else {
            Err("MLIR pass execution failed (see diagnostics)".into())
        }
    }
}

impl Drop for PassManager<'_> {
    fn drop(&mut self) {
        unsafe {
            mlirPassManagerDestroy(self.raw);
        }
    }
}

struct LLVMModule {
    module: LLVMModuleRef,
    context: LLVMContextRef,
}

struct LLVMMessage(*mut c_char);
impl Drop for LLVMMessage {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                LLVMDisposeMessage(self.0);
            }
        }
    }
}

impl LLVMModule {
    fn translate(module: &Module<'_>) -> Result<Self, String> {
        unsafe {
            let context = LLVMContextCreate();
            if context.is_null() {
                return Err("LLVM context creation failed".into());
            }
            let translated = mlirTranslateModuleToLLVMIR(module.operation(), context);
            if translated.is_null() {
                LLVMContextDispose(context);
                return Err("MLIR translation to LLVM IR failed (see diagnostics)".into());
            }
            Ok(Self {
                module: translated,
                context,
            })
        }
    }

    fn verify(&self) -> Result<(), String> {
        let mut raw_message = ptr::null_mut();
        let failed = unsafe { llvm_analysis::LLVMVerifyModule(self.module, 2, &mut raw_message) };
        let message = LLVMMessage(raw_message);
        if failed == 0 {
            return Ok(());
        }
        let detail = if message.0.is_null() {
            "no verifier message".into()
        } else {
            unsafe { CStr::from_ptr(message.0).to_string_lossy().into_owned() }
        };
        Err(format!("LLVM verification failed: {detail}"))
    }

    fn write_bounded(&self, file: &File, cap: u64, path: &Path) -> Result<(), String> {
        let name =
            CString::new(path.as_os_str().as_bytes()).map_err(|_| "output path contains NUL")?;
        let descriptor = CString::new(format!("/proc/self/fd/{}", file.as_raw_fd())).unwrap();
        let metadata = file
            .metadata()
            .map_err(|e| format!("inspect print output: {e}"))?;
        let mut cleanup = PrintCleanup {
            path: name.as_ptr(),
            device: metadata.dev(),
            inode: metadata.ino(),
        };
        let mut inherited = std::mem::MaybeUninit::<libc::rlimit>::uninit();
        if unsafe { libc::getrlimit(libc::RLIMIT_FSIZE, inherited.as_mut_ptr()) } != 0 {
            return Err(format!(
                "inspect print file quota: {}",
                std::io::Error::last_os_error()
            ));
        }
        let inherited = unsafe { inherited.assume_init() };
        let limited = libc::rlimit {
            rlim_cur: cap.min(inherited.rlim_cur),
            rlim_max: inherited.rlim_max,
        };
        let mut ignore: libc::sigaction = unsafe { std::mem::zeroed() };
        ignore.sa_sigaction = libc::SIG_IGN;
        unsafe { libc::sigemptyset(&mut ignore.sa_mask) };
        let mut old_signal = std::mem::MaybeUninit::<libc::sigaction>::uninit();
        if unsafe { libc::sigaction(libc::SIGXFSZ, &ignore, old_signal.as_mut_ptr()) } != 0 {
            return Err(format!(
                "set print signal policy: {}",
                std::io::Error::last_os_error()
            ));
        }
        let old_signal = unsafe { old_signal.assume_init() };
        if unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &limited) } != 0 {
            let failure = std::io::Error::last_os_error();
            if unsafe { libc::sigaction(libc::SIGXFSZ, &old_signal, ptr::null_mut()) } != 0 {
                return Err(format!(
                    "set print quota: {failure}; signal restoration failed"
                ));
            }
            return Err(format!("set print quota: {failure}"));
        }
        PRINT_CLEANUP.store(&mut cleanup, Ordering::Release);
        let mut raw_message = ptr::null_mut();
        let failed = unsafe {
            llvm_errors::LLVMInstallFatalErrorHandler(Some(print_fatal));
            let result = LLVMPrintModuleToFile(self.module, descriptor.as_ptr(), &mut raw_message);
            llvm_errors::LLVMResetFatalErrorHandler();
            result
        };
        PRINT_CLEANUP.store(ptr::null_mut(), Ordering::Release);
        // Restore both policies before formatting errors, syncing or any other
        // Rust operation. The inherited hard limit is never raised.
        let limit_restored = unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &inherited) } == 0;
        let signal_restored =
            unsafe { libc::sigaction(libc::SIGXFSZ, &old_signal, ptr::null_mut()) } == 0;
        let message = LLVMMessage(raw_message);
        if !limit_restored || !signal_restored {
            return Err("native print signal/file-quota restoration failed".into());
        }
        if failed != 0 {
            let detail = if message.0.is_null() {
                "no native message".into()
            } else {
                unsafe { CStr::from_ptr(message.0).to_string_lossy().into_owned() }
            };
            return Err(format!("LLVM C API printing failed: {detail}"));
        }
        Ok(())
    }
}

impl Drop for LLVMModule {
    fn drop(&mut self) {
        unsafe {
            LLVMDisposeModule(self.module);
            LLVMContextDispose(self.context);
        }
    }
}

fn read_input(path: &Path) -> Result<Vec<u8>, String> {
    // O_NONBLOCK prevents FIFO open from hanging before descriptor validation.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("open input {}: {e}", path.display()))?;
    let metadata = file.metadata().map_err(|e| format!("inspect input: {e}"))?;
    if !metadata.is_file() {
        return Err("input must be a regular file".into());
    }
    if metadata.len() > MAX_BYTES as u64 {
        return Err("MLIR input exceeds 64 MiB".into());
    }
    let mut input = Vec::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut input)
        .map_err(|e| format!("read input: {e}"))?;
    if input.len() > MAX_BYTES {
        return Err("MLIR input exceeds 64 MiB".into());
    }
    Ok(input)
}

fn output_limit() -> Result<u64, String> {
    let mut inherited = std::mem::MaybeUninit::<libc::rlimit>::uninit();
    if unsafe { libc::getrlimit(libc::RLIMIT_FSIZE, inherited.as_mut_ptr()) } != 0 {
        return Err(format!(
            "inspect inherited file-size limit: {}",
            std::io::Error::last_os_error()
        ));
    }
    // Never change inherited limits or SIGXFSZ disposition. Staying within the
    // inherited soft limit also prevents a kernel-generated SIGXFSZ on write.
    let inherited = unsafe { inherited.assume_init() };
    Ok((MAX_BYTES as u64).min(inherited.rlim_cur))
}

fn write_artifact(
    path: &Path,
    emit: impl FnOnce(&mut File, u64) -> Result<(), String>,
) -> Result<(), String> {
    let cap = output_limit()?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| format!("create new output {}: {e}", path.display()))?;
    let owned = file.metadata().map_err(|e| format!(
        "inspect newly created output {}: {e}; ownership could not be verified for safe cleanup",
        path.display(),
    ))?;
    let result = (|| {
        if !owned.is_file() {
            return Err("output must be a regular file".into());
        }
        emit(&mut file, cap)?;
        let length = file
            .metadata()
            .map_err(|e| format!("inspect output size: {e}"))?
            .len();
        if length == 0 {
            return Err("refusing an empty output artifact".into());
        }
        if length > cap {
            return Err("output exceeded its enforced file-size limit".into());
        }
        file.sync_all()
            .map_err(|e| format!("sync output {}: {e}", path.display()))
    })();
    if let Err(error) = result {
        // Never unlink an existing file, symlink, or replacement at this path.
        // Output directories must remain under the operator's exclusive control:
        // Linux has no atomic unlink-if-inode-matches operation.
        return match std::fs::symlink_metadata(path) {
            Ok(current) if current.dev() == owned.dev() && current.ino() == owned.ino() => {
                match std::fs::remove_file(path) {
                    Ok(()) => Err(error),
                    Err(cleanup) => Err(format!(
                        "{error}; remove owned partial output {}: {cleanup}",
                        path.display()
                    )),
                }
            }
            Ok(_) => Err(format!(
                "{error}; output path changed; replacement preserved"
            )),
            Err(missing) if missing.kind() == std::io::ErrorKind::NotFound => Err(error),
            Err(cleanup) => Err(format!(
                "{error}; inspect owned partial output for cleanup: {cleanup}"
            )),
        };
    }
    Ok(())
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Err("refusing an empty output artifact".into());
    }
    if bytes.len() > MAX_BYTES {
        return Err("output exceeds 64 MiB".into());
    }
    write_artifact(path, |file, cap| {
        if bytes.len() as u64 > cap {
            return Err(format!("output exceeds effective {cap}-byte limit: EFBIG"));
        }
        file.write_all(bytes)
            .map_err(|e| format!("write output {}: {e}", path.display()))
    })
}

fn translate(input: &Path, output: &Path) -> Result<(), String> {
    let bytes = read_input(input)?;
    let context = Context::new()?;
    let module = Module::parse(&context, &bytes)?;
    let manager = PassManager::pipeline(&context, PIPELINE)?;
    manager.run(&module)?;
    module.verify()?;
    let llvm = LLVMModule::translate(&module)?;
    llvm.verify()?;
    context.check_diagnostics()?;
    write_artifact(output, |file, cap| llvm.write_bounded(file, cap, output))
}

#[derive(Default)]
struct Counters {
    constructs: Cell<usize>,
    initializes: Cell<usize>,
    clones: Cell<usize>,
    runs: Cell<usize>,
    destructs: Cell<usize>,
}

struct ExternalState {
    counters: Rc<Counters>,
    fail: bool,
}

unsafe extern "C" fn external_construct(data: *mut c_void) {
    unsafe {
        let counters = &(*data.cast::<ExternalState>()).counters;
        counters.constructs.set(counters.constructs.get() + 1);
    }
}

unsafe extern "C" fn external_destruct(data: *mut c_void) {
    unsafe {
        let state = Box::from_raw(data.cast::<ExternalState>());
        state
            .counters
            .destructs
            .set(state.counters.destructs.get() + 1);
    }
}

unsafe extern "C" fn external_initialize(_: MlirContext, data: *mut c_void) -> MlirLogicalResult {
    unsafe {
        let counters = &(*data.cast::<ExternalState>()).counters;
        counters.initializes.set(counters.initializes.get() + 1);
        MlirLogicalResult { value: 1 }
    }
}

unsafe extern "C" fn external_clone(data: *mut c_void) -> *mut c_void {
    unsafe {
        let state = &*data.cast::<ExternalState>();
        state.counters.clones.set(state.counters.clones.get() + 1);
        Box::into_raw(Box::new(ExternalState {
            counters: Rc::clone(&state.counters),
            fail: state.fail,
        }))
        .cast()
    }
}

unsafe extern "C" fn external_run(
    operation: MlirOperation,
    pass: MlirExternalPass,
    data: *mut c_void,
) {
    unsafe {
        let state = &*data.cast::<ExternalState>();
        state.counters.runs.set(state.counters.runs.get() + 1);
        if state.fail {
            mlirEmitError(
                mlirOperationGetLocation(operation),
                c"intentional external-pass failure probe".as_ptr(),
            );
            mlirExternalPassSignalFailure(pass);
        } else {
            mlirOperationSetAttributeByName(
                operation,
                string_ref(b"bootstrap.external_pass_ran"),
                mlirUnitAttrGet(mlirOperationGetContext(operation)),
            );
        }
    }
}

struct TypeIDs(MlirTypeIDAllocator);
impl Drop for TypeIDs {
    fn drop(&mut self) {
        unsafe {
            mlirTypeIDAllocatorDestroy(self.0);
        }
    }
}

fn external_case(
    context: &Context,
    module: &Module<'_>,
    ids: &TypeIDs,
    fail: bool,
) -> Result<Rc<Counters>, String> {
    let manager = PassManager::new(context)?;
    let counters = Rc::new(Counters::default());
    let state = Box::into_raw(Box::new(ExternalState {
        counters: Rc::clone(&counters),
        fail,
    }));
    let callbacks = MlirExternalPassCallbacks {
        construct: Some(external_construct),
        destruct: Some(external_destruct),
        initialize: Some(external_initialize),
        clone: Some(external_clone),
        run: Some(external_run),
    };
    let pass = unsafe {
        mlirCreateExternalPass(
            mlirTypeIDAllocatorAllocateTypeID(ids.0),
            string_ref(b"Bootstrap Rust external pass"),
            string_ref(b"bootstrap-external"),
            string_ref(b"Private C callback feasibility probe"),
            string_ref(b"builtin.module"),
            0,
            ptr::null_mut(),
            callbacks,
            state.cast(),
        )
    };
    if pass.ptr.is_null() {
        unsafe {
            drop(Box::from_raw(state));
        }
        return Err("external pass creation failed".into());
    }
    // PassManager owns the pass; destruct owns each Box, including cloned state.
    unsafe {
        mlirPassManagerAddOwnedPass(manager.raw, pass);
    }
    let result = manager.run(module);
    drop(manager);
    context.check_diagnostics()?;
    if result.is_err() != fail {
        return Err("external pass returned an unexpected success/failure result".into());
    }
    if counters.constructs.get() == 0
        || counters.initializes.get() == 0
        || counters.runs.get() != 1
        || counters.destructs.get() != counters.constructs.get()
    {
        return Err("external pass callback lifecycle did not meet the probe contract".into());
    }
    Ok(counters)
}

fn probe_external(output: &Path) -> Result<(), String> {
    let context = Context::new()?;
    let module = Module::parse(&context, b"module {}")?;
    let ids = TypeIDs(unsafe { mlirTypeIDAllocatorCreate() });
    if ids.0.ptr.is_null() {
        return Err("external pass TypeID allocator creation failed".into());
    }
    let success = external_case(&context, &module, &ids, false)?;
    if unsafe {
        mlirOperationGetAttributeByName(
            module.operation(),
            string_ref(b"bootstrap.external_pass_ran"),
        )
    }
    .ptr
    .is_null()
    {
        return Err("external run callback did not mutate the real module".into());
    }
    let diagnostics_before = context.diagnostic_count();
    let failure = external_case(&context, &module, &ids, true)?;
    if context.diagnostic_count() == diagnostics_before {
        return Err("external failure produced no diagnostic".into());
    }
    module.verify()?;
    write_new(output, &module.print()?)?;
    writeln!(std::io::stdout(),
        "external-pass: success_runs={} failure_runs={} constructs={} clones={} destructs={}; intentional failure rejected",
        success.runs.get(), failure.runs.get(), success.constructs.get() + failure.constructs.get(),
        success.clones.get() + failure.clones.get(), success.destructs.get() + failure.destructs.get())
        .map_err(|e| format!("write probe result: {e}"))
}

struct OwnedOperation<'context>(MlirOperation, PhantomData<&'context Context>);
impl Drop for OwnedOperation<'_> {
    fn drop(&mut self) {
        unsafe {
            mlirOperationDestroy(self.0);
        }
    }
}

fn irdl_operation<'context>(
    context: &'context Context,
    ty: &[u8],
) -> Result<OwnedOperation<'context>, String> {
    unsafe {
        let result_type = mlirTypeParseGet(context.raw, string_ref(ty));
        if result_type.ptr.is_null() {
            return Err("IRDL probe type parsing failed".into());
        }
        let mut state = mlirOperationStateGet(
            string_ref(b"bootstrap_probe.word"),
            mlirLocationUnknownGet(context.raw),
        );
        mlirOperationStateAddResults(&mut state, 1, &result_type);
        let operation = mlirOperationCreate(&mut state);
        if operation.ptr.is_null() {
            return Err("IRDL probe operation construction failed".into());
        }
        Ok(OwnedOperation(operation, PhantomData))
    }
}

fn probe_irdl(output: &Path) -> Result<(), String> {
    let context = Context::new()?;
    let definitions = Module::parse(&context, IRDL_INPUT.as_bytes())?;
    if !succeeded(unsafe { mlirLoadIRDLDialects(definitions.raw) }) {
        return Err("IRDL dialect loading failed (see diagnostics)".into());
    }
    if !unsafe {
        mlirContextIsRegisteredOperation(context.raw, string_ref(b"bootstrap_probe.word"))
    } {
        return Err("IRDL operation was not registered in the real context".into());
    }
    let valid = irdl_operation(&context, b"i32")?;
    if !unsafe { mlirOperationVerify(valid.0) } {
        return Err("IRDL rejected the valid i32 operation".into());
    }
    let invalid = irdl_operation(&context, b"i64")?;
    let diagnostics_before = context.diagnostic_count();
    if unsafe { mlirOperationVerify(invalid.0) } {
        return Err("IRDL accepted the invalid i64 operation".into());
    }
    if context.diagnostic_count() == diagnostics_before {
        return Err("IRDL rejection produced no diagnostic".into());
    }
    context.check_diagnostics()?;
    write_new(output, &definitions.print()?)?;
    writeln!(
        std::io::stdout(),
        "irdl: dialect registered; i32 accepted; i64 rejected with real verifier diagnostic"
    )
    .map_err(|e| format!("write probe result: {e}"))
}

fn probe_gpu(output: &Path, toolkit: &Path) -> Result<(), String> {
    // The toolkit is the pinned CUDA installation the runner verified; it is spliced into the
    // pipeline text, so only plain absolute paths are accepted.
    let toolkit = toolkit
        .to_str()
        .filter(|text| {
            text.starts_with('/')
                && text
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/._+-".contains(&b))
        })
        .ok_or("GPU toolkit must be a plain absolute path ([A-Za-z0-9/._+-])")?;
    if !Path::new(toolkit).join("bin/ptxas").is_file() {
        return Err(format!("GPU toolkit {toolkit} has no bin/ptxas"));
    }
    let context = Context::new()?;
    let module = Module::parse(&context, GPU_INPUT.as_bytes())?;
    // No C API in this SDK exposes registerNVVMTargetInterfaceExternalModels.
    // Attempt the actual serializer anyway: absent target-interface support
    // must be an observed pass/verification failure, never a fabricated binary.
    let pipeline =
        format!("builtin.module(gpu-module-to-binary{{format=binary toolkit={toolkit}}})");
    let manager = PassManager::pipeline(&context, &pipeline)?;
    manager.run(&module)?;
    module.verify()?;
    let mut operation = unsafe { mlirBlockGetFirstOperation(mlirModuleGetBody(module.raw)) };
    let mut object = None;
    while !operation.ptr.is_null() {
        unsafe {
            if mlirStringRefEqual(
                mlirIdentifierStr(mlirOperationGetName(operation)),
                string_ref(b"gpu.binary"),
            ) {
                if object.is_some() {
                    return Err("GPU probe produced multiple binaries".into());
                }
                let objects = mlirOperationGetAttributeByName(operation, string_ref(b"objects"));
                if objects.ptr.is_null()
                    || !mlirAttributeIsAArray(objects)
                    || mlirArrayAttrGetNumElements(objects) != 1
                {
                    return Err("GPU binary must contain exactly one real object".into());
                }
                let attribute = mlirArrayAttrGetElement(objects, 0);
                if !mlirAttributeIsAGPUObjectAttr(attribute)
                    || mlirGPUObjectAttrGetFormat(attribute) != 3
                {
                    return Err("GPU object is not native binary format (GPU CompilationTarget::Binary = 3)".into());
                }
                object = Some(mlirGPUObjectAttrGetObject(attribute));
            }
            operation = mlirOperationGetNextInBlock(operation);
        }
    }
    let object = object.ok_or("gpu-module-to-binary produced no real gpu.binary object")?;
    if object.length < 4 || object.length > MAX_BYTES || object.data.is_null() {
        return Err("GPU object is empty, malformed, or exceeds 64 MiB".into());
    }
    let bytes = unsafe { std::slice::from_raw_parts(object.data.cast::<u8>(), object.length) };
    if !bytes.starts_with(b"\x7fELF") {
        return Err("GPU native object is not an ELF cubin; no PTX fallback permitted".into());
    }
    context.check_diagnostics()?;
    write_new(output, bytes)?;
    writeln!(
        std::io::stdout(),
        "gpu: native ELF cubin; {} bytes; sm_80/+ptx70/nvptx64-nvidia-cuda; toolkit={toolkit}",
        bytes.len()
    )
    .map_err(|e| format!("write probe result: {e}"))
}

fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [mode, output] if mode == "--probe-external-pass" => probe_external(Path::new(output)),
        [mode, output] if mode == "--probe-irdl" => probe_irdl(Path::new(output)),
        [mode, output, toolkit] if mode == "--probe-gpu" => probe_gpu(Path::new(output), Path::new(toolkit)),
        [input, output] if !input.to_string_lossy().starts_with("--") => translate(Path::new(input), Path::new(output)),
        _ => Err("usage: bootstrap-rust INPUT.mlir OUTPUT.ll | --probe-external-pass OUTPUT.mlir | --probe-irdl OUTPUT.mlir | --probe-gpu OUTPUT.cubin CUDA_TOOLKIT".into()),
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "bootstrap-rust: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
