//! Local Linux x86-64 ORC experiment for finite, pure `() -> i64` leaves.
//! This is not the planned recoverable/fuel-accounted JIT or a guest sandbox.
//! Admission uses the actual immutable source/KIR certificate. No LLVM text,
//! library path, host symbol address or native code address is public input/output.
//! A single pinned LLVM DSO remains loaded until process exit, and its target
//! registry is initialized once before any adapter engine can be created.
//! Candidate IR is installed in a bare dylib with exact-symbol search confined
//! to that dylib; LLVM's default main-dylib process imports are not inherited.
use crate::kir::{BinaryOp, InstructionKind, Terminator, UnaryOp};
use crate::{CheckedProgram, Diagnostic, Span, ast::Type};
use std::cell::{Cell, RefCell};
use std::ffi::{CString, c_char, c_void};
use std::io::Write;
use std::rc::Rc;

#[path = "jit_execution.rs"]
mod execution;
pub use execution::{
    IncrementalStats, NativeFunction, NativeGeneration, NativeRunError, NativeRunResult, ScalarJit,
};

pub const LOCAL_LLVM_VERSION: &str = "23.1.7";
pub const LOCAL_LLVM_SHA256: &str =
    "e793fae57b07f99bd707c62c2f18375ae7c63e5812411612615c778b894e26d7";
/// Location of the pinned shared library below the SDK prefix named by `KHAN_MLIR_PREFIX`.
const LIBRARY_RELATIVE_PATH: &str = "lib/libLLVM.so.23.1";
/// Environment variable selecting the pinned private LLVM SDK prefix.
const SDK_PREFIX_ENV: &str = "KHAN_MLIR_PREFIX";
const MAX_GENERATIONS: usize = 8;
const MAX_FUNCTIONS: usize = 32;
const MAX_INSTRUCTIONS: usize = 512;
const MAX_NAME_BYTES: usize = 128;
const MAX_SOURCE_NODES: usize = 1024;
const MAX_IR_BYTES: usize = 1_048_576;
const MAX_DIAGNOSTIC_BYTES: usize = 4096;
const MAX_SESSION_DIAGNOSTICS: usize = 8;
const MAX_PENDING_DIAGNOSTICS: usize = 32;
const MAX_CACHED_OBJECT_BYTES: usize = 32 * 1024 * 1024;
type Handle = *mut c_void;
type ErrorRef = Handle;
type CheckedCall = unsafe extern "C" fn(Handle, *const u64, *mut u64) -> i32;
fn report(message: impl std::fmt::Display) {
    // Diagnostic sinks must not panic inside destructors or extern C callbacks.
    let _write_result = writeln!(std::io::stderr().lock(), "{message}");
}
fn error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new("J001", message, Span::default())
}

/// A loader's quota counts retained and quarantined generations, not physical
/// executable bytes or a process-global limit. Independent loaders have separate quotas.
pub struct LeafJit {
    api: Rc<Api>,
    accounting: Rc<Accounting>,
}
struct Accounting {
    live: Cell<usize>,
    diagnostics: RefCell<Vec<Diagnostic>>,
    diagnostic_overflow: Cell<bool>,
    terminal_diagnostics: RefCell<Vec<Diagnostic>>,
    terminal_overflow: Cell<bool>,
    quarantined_reporters: RefCell<Vec<std::sync::Arc<std::sync::Mutex<ReporterState>>>>,
}
impl Accounting {
    fn record_terminal(&self, diagnostic: Diagnostic) {
        self.record(diagnostic.clone());
        let mut pending = self.terminal_diagnostics.borrow_mut();
        if pending.len() < MAX_PENDING_DIAGNOSTICS - 1 {
            pending.push(diagnostic);
        } else if !self.terminal_overflow.replace(true) {
            pending.push(error(
                "terminal native diagnostics exhausted; further failures omitted",
            ));
        }
    }
    fn record(&self, diagnostic: Diagnostic) {
        let mut diagnostics = self.diagnostics.borrow_mut();
        if diagnostics.len() < MAX_PENDING_DIAGNOSTICS - 1 {
            diagnostics.push(diagnostic);
        } else if !self.diagnostic_overflow.replace(true) {
            diagnostics.push(error(
                "pending native diagnostics exhausted; further errors omitted",
            ));
        }
    }
}
impl LeafJit {
    pub fn load_pinned_local_llvm() -> Result<Self, Diagnostic> {
        Ok(Self {
            api: Rc::new(Api::load()?),
            accounting: Rc::new(Accounting {
                live: Cell::new(0),
                diagnostics: RefCell::new(Vec::new()),
                diagnostic_overflow: Cell::new(false),
                terminal_diagnostics: RefCell::new(Vec::new()),
                terminal_overflow: Cell::new(false),
                quarantined_reporters: RefCell::new(Vec::with_capacity(MAX_GENERATIONS)),
            }),
        })
    }
    pub fn live_generations(&self) -> usize {
        self.accounting.live.get()
    }
    /// Native compiler/session/cleanup errors remain observable, including late
    /// reporter errors from quarantined engines. Explicit `PureI64Leaf::close`
    /// also returns its cleanup error. Each pending queue is bounded.
    pub fn take_cleanup_diagnostics(&self) -> Vec<Diagnostic> {
        for state in self.accounting.quarantined_reporters.borrow().iter() {
            for diagnostic in drain_reporter(state) {
                self.accounting.record_terminal(diagnostic);
            }
        }
        let diagnostics = std::mem::take(&mut *self.accounting.diagnostics.borrow_mut());
        self.accounting.diagnostic_overflow.set(false);
        diagnostics
    }
    fn take_terminal_diagnostics(&self) -> Vec<Diagnostic> {
        for state in self.accounting.quarantined_reporters.borrow().iter() {
            for diagnostic in drain_reporter(state) {
                self.accounting.record_terminal(diagnostic);
            }
        }
        self.accounting.terminal_overflow.set(false);
        std::mem::take(&mut *self.accounting.terminal_diagnostics.borrow_mut())
    }
    pub fn compile_pure_i64_leaf(
        &self,
        program: &CheckedProgram,
        entry: &str,
    ) -> Result<PureI64Leaf, Diagnostic> {
        admit(program, entry)?;
        if self.live_generations() >= MAX_GENERATIONS {
            return Err(error("retained ORC generation limit exhausted"));
        }
        // Admission already bounded all function names, blocks, instructions,
        // SSA values and signatures before the emitter clones or formats them.
        // 512 * 1024 + 32 * 4096 + declaration overhead fits MAX_IR_BYTES.
        let ir = crate::native::emit_llvm(program, None)?;
        if ir.len() > MAX_IR_BYTES {
            return Err(error("ORC logical LLVM byte allowance exhausted"));
        }
        let symbol = crate::native::symbol(entry);
        let generation =
            Generation::create(self.api.clone(), self.accounting.clone(), &ir, &symbol[1..])?;
        Ok(PureI64Leaf {
            generation: Some(Rc::new(generation)),
        })
    }
}

fn admit(program: &CheckedProgram, entry: &str) -> Result<(), Diagnostic> {
    crate::native::reject_cpu_checked(program)?;
    if program.profile().is_data()
        || program
            .program()
            .types
            .types
            .iter()
            .any(|ty| !matches!(ty, crate::type_context::TypeDefinition::Primitive(_)))
    {
        return Err(error(
            "pure leaf ORC does not yet admit nominal data descriptors",
        ));
    }
    if program.jit_leaf_module_origin {
        return Err(error(
            "ORC pure leaf experiment requires standalone source; package origin is unsupported",
        ));
    }
    if entry.len() > MAX_NAME_BYTES {
        return Err(error("ORC entry name allowance exhausted"));
    }
    // Generated generic instances and imported/compiler-created names cannot be
    // promoted to source entries merely because they appear in physical KIR.
    let original = program
        .program()
        .functions
        .iter()
        .find(|f| f.name == entry)
        .ok_or_else(|| error("ORC entry is not a checked source declaration"))?;
    if original.signature_origin != crate::ast::SignatureOrigin::Explicit {
        return Err(error(
            "ORC entry requires an explicit original source signature",
        ));
    }
    let signature = program
        .signatures()
        .get(entry)
        .ok_or_else(|| error("missing checked ORC entry signature"))?;
    if !signature.inputs.is_empty()
        || signature.outputs != [crate::ast::InterfaceSort::Data(Type::I64)]
    {
        return Err(error("pure leaf ORC entry requires exactly () -> i64"));
    }
    if program.profile().is_experimental() && !program.typed_ir.export_eligible(entry) {
        return Err(error("ORC entry is not an eligible source export"));
    }
    let source_functions = &program.program().functions;
    if source_functions.len() > MAX_FUNCTIONS {
        return Err(error("ORC source function allowance exhausted"));
    }
    let mut source_nodes = 0usize;
    for function in source_functions {
        source_nodes = source_nodes
            .checked_add(function.body.len())
            .ok_or_else(|| error("ORC source node allowance exhausted"))?;
        if source_nodes > MAX_SOURCE_NODES
            || function.name.len() > MAX_NAME_BYTES
            || function.params.len() > 16
            || function
                .params
                .iter()
                .any(|parameter| parameter.name.len() > MAX_NAME_BYTES)
        {
            return Err(error("ORC source metadata allowance exhausted"));
        }
        // Flat source prevents omitted control/effect nodes from hiding huge
        // source-related certificates behind a small emitted KIR body.
        for node in &function.body {
            let allowed = match &node.kind {
                crate::ast::NodeKind::Push(crate::ast::Literal::I64(_)) => true,
                crate::ast::NodeKind::Word(word) => matches!(
                    word.as_str(),
                    "+" | "-"
                        | "*"
                        | "&"
                        | "|"
                        | "^"
                        | "neg"
                        | "dup"
                        | "swap"
                        | "over"
                        | "rot"
                        | "drop"
                ),
                _ => false,
            };
            if !allowed {
                return Err(Diagnostic::new(
                    "J001",
                    "ORC pure leaf experiment rejects this source operation",
                    node.span,
                ));
            }
        }
    }
    let functions = &program.typed_ir.program().functions;
    if functions.is_empty() || functions.len() > MAX_FUNCTIONS {
        return Err(error("ORC function allowance exhausted"));
    }
    let mut instructions = 0usize;
    for function in functions {
        if function.name.len() > MAX_NAME_BYTES
            || function.blocks.len() != 1
            || function.inputs.len() > 16
            || function.outputs.len() > 16
            || function
                .inputs
                .iter()
                .chain(&function.outputs)
                .any(|t| t.data() != Some(Type::I64))
            || !function.source_names.is_empty()
        {
            // Named SSA metadata is rejected rather than cloning an unbounded
            // ancillary map in the scalar native emitter.
            return Err(error(
                "ORC pure leaf experiment rejects function shape or source-name metadata",
            ));
        }
        let block = &function.blocks[0];
        if block.parameters.len() > 16
            || block
                .parameters
                .iter()
                .any(|v| v.ty.data() != Some(Type::I64))
        {
            return Err(error("ORC pure leaf experiment rejects block parameters"));
        }
        instructions = instructions
            .checked_add(block.instructions.len())
            .ok_or_else(|| error("ORC instruction allowance exhausted"))?;
        if instructions > MAX_INSTRUCTIONS {
            return Err(error("ORC instruction allowance exhausted"));
        }
        for instruction in &block.instructions {
            let allowed = match &instruction.kind {
                InstructionKind::Cpu(_) => {
                    return Err(Diagnostic::new(
                        "J001",
                        "CPU operations have no admitted pure leaf ORC contract",
                        instruction.span,
                    ));
                }
                InstructionKind::SharedNew { .. }
                | InstructionKind::SharedRetain { .. }
                | InstructionKind::SharedDowngrade { .. }
                | InstructionKind::SharedUpgrade { .. }
                | InstructionKind::SharedUnwrap { .. }
                | InstructionKind::WeakEmpty { .. }
                | InstructionKind::WeakRetain { .. }
                | InstructionKind::SharedPayloadBorrow { .. }
                | InstructionKind::VariantPayloadBorrow { .. }
                | InstructionKind::SharedDrop { .. } => {
                    return Err(Diagnostic::new(
                        "J001",
                        "shared binding primitives have no admitted ORC execution contract",
                        instruction.span,
                    ));
                }
                InstructionKind::Constant {
                    output,
                    value: crate::ast::Literal::I64(_),
                } => output.ty.data() == Some(Type::I64),
                InstructionKind::Binary {
                    output,
                    op,
                    left,
                    right,
                } => {
                    output.ty.data() == Some(Type::I64)
                        && left.ty.data() == Some(Type::I64)
                        && right.ty.data() == Some(Type::I64)
                        && matches!(
                            op,
                            BinaryOp::Add
                                | BinaryOp::Sub
                                | BinaryOp::Mul
                                | BinaryOp::BitAnd
                                | BinaryOp::BitOr
                                | BinaryOp::BitXor
                        )
                }
                InstructionKind::Unary {
                    output,
                    op: UnaryOp::Neg,
                    input,
                } => output.ty.data() == Some(Type::I64) && input.ty.data() == Some(Type::I64),
                _ => false,
            };
            if !allowed {
                return Err(Diagnostic::new(
                    "J001",
                    "ORC pure leaf experiment rejects this instruction before execution",
                    instruction.span,
                ));
            }
        }
        if matches!(
            &block.terminator,
            Terminator::CpuInvoke { .. } | Terminator::CpuFailure { .. }
        ) {
            return Err(error(
                "CPU failure edges have no admitted pure leaf ORC contract",
            ));
        }
        if !matches!(&block.terminator, Terminator::Return(values) if values.len() <= 16 && values.iter().all(|v| v.ty.data() == Some(Type::I64)))
        {
            return Err(error(
                "ORC pure leaf experiment rejects control flow and traps",
            ));
        }
    }
    // Foreign declarations can exist without a KIR body. Deny them explicitly.
    if program
        .program()
        .functions
        .iter()
        .any(|f| f.kind == crate::ast::FunctionKind::ExternC)
    {
        return Err(error(
            "ORC pure leaf experiment rejects foreign declarations",
        ));
    }
    Ok(())
}

/// A cloned handle owns its immutable engine, tracker and LLVM library. Handles
/// are thread-bound (`Rc`); native addresses never escape. Closing one shared
/// handle is rejected until all other safe handles have been released.
#[derive(Clone)]
pub struct PureI64Leaf {
    generation: Option<Rc<Generation>>,
}
impl PureI64Leaf {
    pub fn call(&self) -> Result<i64, Diagnostic> {
        let generation = self
            .generation
            .as_ref()
            .ok_or_else(|| error("ORC leaf handle is closed"))?;
        if generation.jit.is_null() {
            return Err(error("ORC generation is unavailable after cleanup"));
        }
        // Exact Linux x86-64 ABI established by the checked ()->i64 signature.
        // Every admitted operation is finite and cannot reach a runtime callback.
        Ok(unsafe { (generation.call)() })
    }
    pub fn close(&mut self) -> Result<(), Diagnostic> {
        let Some(generation) = self.generation.as_ref() else {
            return Ok(());
        };
        if Rc::strong_count(generation) != 1 {
            return Err(error(
                "ORC generation is retained by another callable handle",
            ));
        }
        // Detach before native cleanup or any diagnostic sink. A caught host
        // panic during cleanup must never leave a callable after an unload attempt.
        let owned = self
            .generation
            .take()
            .expect("checked above without intervening mutation");
        let mut generation = match Rc::try_unwrap(owned) {
            Ok(generation) => generation,
            Err(retained) => {
                self.generation = Some(retained);
                return Err(error(
                    "ORC generation is retained by another callable handle",
                ));
            }
        };
        generation.cleanup()
    }
}

struct Library {
    handle: Handle,
    owned: bool,
}
impl Drop for Library {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        if self.owned && unsafe { libc::dlclose(self.handle) } != 0 {
            report("J001: LLVM dynamic library cleanup failed");
        }
    }
}
#[cfg(target_os = "linux")]
fn required_symbol(handle: Handle, name: &'static [u8]) -> Result<Handle, Diagnostic> {
    if name.len() > MAX_NAME_BYTES {
        return Err(error("LLVM API symbol name allowance exhausted"));
    }
    let name = std::ffi::CStr::from_bytes_with_nul(name)
        .map_err(|_| error("invalid LLVM API symbol name"))?;
    let address = unsafe { libc::dlsym(handle, name.as_ptr()) };
    if address.is_null() {
        return Err(error(format!(
            "missing pinned LLVM symbol {}",
            name.to_string_lossy()
        )));
    }
    Ok(address)
}
struct Api {
    _library: Library,
    build_identity: [u8; 32],
    context_create: unsafe extern "C" fn() -> Handle,
    context_dispose: unsafe extern "C" fn(Handle),
    buffer_create: unsafe extern "C" fn(*const c_char, usize, *const c_char) -> Handle,
    buffer_dispose: unsafe extern "C" fn(Handle),
    buffer_start: unsafe extern "C" fn(Handle) -> *const c_char,
    buffer_size: unsafe extern "C" fn(Handle) -> usize,
    parse: unsafe extern "C" fn(Handle, Handle, *mut Handle, *mut *mut c_char) -> i32,
    module_dispose: unsafe extern "C" fn(Handle),
    message_dispose: unsafe extern "C" fn(*mut c_char),
    verify: unsafe extern "C" fn(Handle, i32, *mut *mut c_char) -> i32,
    target: unsafe extern "C" fn(Handle, *const c_char),
    layout: unsafe extern "C" fn(Handle, *const c_char),
    safe_context: unsafe extern "C" fn(Handle) -> Handle,
    safe_context_dispose: unsafe extern "C" fn(Handle),
    safe_module: unsafe extern "C" fn(Handle, Handle) -> Handle,
    create: unsafe extern "C" fn(*mut Handle, Handle) -> ErrorRef,
    dispose: unsafe extern "C" fn(Handle) -> ErrorRef,
    session: unsafe extern "C" fn(Handle) -> Handle,
    bare_dylib: unsafe extern "C" fn(Handle, *const c_char) -> Handle,
    intern: unsafe extern "C" fn(Handle, *const c_char) -> Handle,
    lookup_session: unsafe extern "C" fn(
        Handle,
        i32,
        *mut SearchElement,
        usize,
        *mut LookupElement,
        usize,
        LookupCallback,
        Handle,
    ),
    tracker: unsafe extern "C" fn(Handle) -> Handle,
    tracker_remove: unsafe extern "C" fn(Handle) -> ErrorRef,
    tracker_release: unsafe extern "C" fn(Handle),
    add: unsafe extern "C" fn(Handle, Handle, Handle) -> ErrorRef,
    add_object: unsafe extern "C" fn(Handle, Handle, Handle) -> ErrorRef,
    object_transform_layer: unsafe extern "C" fn(Handle) -> Handle,
    set_object_transform: unsafe extern "C" fn(Handle, ObjectTransformCallback, Handle),
    create_string_error: unsafe extern "C" fn(*const c_char) -> ErrorRef,
    host_cpu: unsafe extern "C" fn() -> *mut c_char,
    host_features: unsafe extern "C" fn() -> *mut c_char,
    triple: unsafe extern "C" fn(Handle) -> *const c_char,
    data_layout: unsafe extern "C" fn(Handle) -> *const c_char,
    error_message: unsafe extern "C" fn(ErrorRef) -> *mut c_char,
    error_dispose: unsafe extern "C" fn(*mut c_char),
    error_consume: unsafe extern "C" fn(ErrorRef),
    set_error_reporter: unsafe extern "C" fn(Handle, SessionErrorCallback, Handle),
    absolute_symbols: unsafe extern "C" fn(*mut SymbolPair, usize) -> Handle,
    define: unsafe extern "C" fn(Handle, Handle) -> ErrorRef,
    dispose_unit: unsafe extern "C" fn(Handle),
}
impl Api {
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    fn load() -> Result<Self, Diagnostic> {
        Err(error("local ORC experiment requires Linux x86-64"))
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn load() -> Result<Self, Diagnostic> {
        static LOAD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        static PROCESS_LIBRARY: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let _load_guard = LOAD_LOCK
            .lock()
            .map_err(|_| error("LLVM loader initialization lock poisoned"))?;
        let build_identity = process_build_identity()?;
        use sha2::{Digest, Sha256};
        use std::io::Read;
        use std::os::fd::AsRawFd;
        let library_path = pinned_library_path()?;
        let mut file = std::fs::File::open(&library_path)
            .map_err(|e| error(format!("pinned LLVM library unavailable: {e}")))?;
        if file
            .metadata()
            .map_err(|e| error(format!("LLVM metadata: {e}")))?
            .len()
            > 1_073_741_824
        {
            return Err(error("LLVM library file allowance exhausted"));
        }
        let mut hasher = Sha256::new();
        let mut buffer = [0u8; 65_536];
        let mut bytes = 0usize;
        loop {
            let count = file
                .read(&mut buffer)
                .map_err(|e| error(format!("LLVM identity read: {e}")))?;
            if count == 0 {
                break;
            }
            bytes = bytes
                .checked_add(count)
                .ok_or_else(|| error("LLVM file allowance exhausted"))?;
            if bytes > 1_073_741_824 {
                return Err(error("LLVM file allowance exhausted"));
            }
            hasher.update(&buffer[..count]);
        }
        let digest = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        check_identity(&digest, (23, 1, 7))?;
        // Pin the loaded inode, avoiding a pathname replacement between hash and
        // dlopen. Trusted operator mutation of that inode is outside this boundary.
        let path = CString::new(format!("/proc/self/fd/{}", file.as_raw_fd())).unwrap();
        let fresh = PROCESS_LIBRARY.get().is_none();
        let handle = if let Some(handle) = PROCESS_LIBRARY.get() {
            *handle as Handle
        } else {
            unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) }
        };
        if handle.is_null() {
            return Err(error("pinned LLVM dynamic load failed"));
        }
        let library = Library {
            handle,
            owned: fresh,
        };
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {{
                let address = required_symbol(handle, concat!($name, "\0").as_bytes())?;
                unsafe { std::mem::transmute::<Handle, $ty>(address) }
            }};
        }
        let version = symbol!(
            "LLVMGetVersion",
            unsafe extern "C" fn(*mut u32, *mut u32, *mut u32)
        );
        let (mut major, mut minor, mut patch) = (0, 0, 0);
        unsafe {
            version(&mut major, &mut minor, &mut patch);
        }
        check_identity(&digest, (major, minor, patch))?;
        // NativeTarget is an inline header convenience; use its exact exported
        // x86 initialization functions rather than expecting an inline symbol.
        let target_info = symbol!("LLVMInitializeX86TargetInfo", unsafe extern "C" fn());
        let target = symbol!("LLVMInitializeX86Target", unsafe extern "C" fn());
        let mc = symbol!("LLVMInitializeX86TargetMC", unsafe extern "C" fn());
        let printer = symbol!("LLVMInitializeX86AsmPrinter", unsafe extern "C" fn());
        if fresh {
            unsafe {
                target_info();
                target();
                mc();
                printer();
            }
        }
        let mut api = Self {
            _library: library,
            build_identity,
            absolute_symbols: symbol!(
                "LLVMOrcAbsoluteSymbols",
                unsafe extern "C" fn(*mut SymbolPair, usize) -> Handle
            ),
            define: symbol!(
                "LLVMOrcJITDylibDefine",
                unsafe extern "C" fn(Handle, Handle) -> ErrorRef
            ),
            dispose_unit: symbol!(
                "LLVMOrcDisposeMaterializationUnit",
                unsafe extern "C" fn(Handle)
            ),
            context_create: symbol!("LLVMContextCreate", unsafe extern "C" fn() -> Handle),
            context_dispose: symbol!("LLVMContextDispose", unsafe extern "C" fn(Handle)),
            buffer_create: symbol!(
                "LLVMCreateMemoryBufferWithMemoryRangeCopy",
                unsafe extern "C" fn(*const c_char, usize, *const c_char) -> Handle
            ),
            buffer_dispose: symbol!("LLVMDisposeMemoryBuffer", unsafe extern "C" fn(Handle)),
            buffer_start: symbol!(
                "LLVMGetBufferStart",
                unsafe extern "C" fn(Handle) -> *const c_char
            ),
            buffer_size: symbol!("LLVMGetBufferSize", unsafe extern "C" fn(Handle) -> usize),
            parse: symbol!(
                "LLVMParseIRInContext2",
                unsafe extern "C" fn(Handle, Handle, *mut Handle, *mut *mut c_char) -> i32
            ),
            module_dispose: symbol!("LLVMDisposeModule", unsafe extern "C" fn(Handle)),
            message_dispose: symbol!("LLVMDisposeMessage", unsafe extern "C" fn(*mut c_char)),
            verify: symbol!(
                "LLVMVerifyModule",
                unsafe extern "C" fn(Handle, i32, *mut *mut c_char) -> i32
            ),
            target: symbol!("LLVMSetTarget", unsafe extern "C" fn(Handle, *const c_char)),
            layout: symbol!(
                "LLVMSetDataLayout",
                unsafe extern "C" fn(Handle, *const c_char)
            ),
            safe_context: symbol!(
                "LLVMOrcCreateNewThreadSafeContextFromLLVMContext",
                unsafe extern "C" fn(Handle) -> Handle
            ),
            safe_context_dispose: symbol!(
                "LLVMOrcDisposeThreadSafeContext",
                unsafe extern "C" fn(Handle)
            ),
            safe_module: symbol!(
                "LLVMOrcCreateNewThreadSafeModule",
                unsafe extern "C" fn(Handle, Handle) -> Handle
            ),
            create: symbol!(
                "LLVMOrcCreateLLJIT",
                unsafe extern "C" fn(*mut Handle, Handle) -> ErrorRef
            ),
            dispose: symbol!(
                "LLVMOrcDisposeLLJIT",
                unsafe extern "C" fn(Handle) -> ErrorRef
            ),
            session: symbol!(
                "LLVMOrcLLJITGetExecutionSession",
                unsafe extern "C" fn(Handle) -> Handle
            ),
            bare_dylib: symbol!(
                "LLVMOrcExecutionSessionCreateBareJITDylib",
                unsafe extern "C" fn(Handle, *const c_char) -> Handle
            ),
            intern: symbol!(
                "LLVMOrcLLJITMangleAndIntern",
                unsafe extern "C" fn(Handle, *const c_char) -> Handle
            ),
            lookup_session: symbol!(
                "LLVMOrcExecutionSessionLookup",
                unsafe extern "C" fn(
                    Handle,
                    i32,
                    *mut SearchElement,
                    usize,
                    *mut LookupElement,
                    usize,
                    LookupCallback,
                    Handle,
                )
            ),
            tracker: symbol!(
                "LLVMOrcJITDylibCreateResourceTracker",
                unsafe extern "C" fn(Handle) -> Handle
            ),
            tracker_remove: symbol!(
                "LLVMOrcResourceTrackerRemove",
                unsafe extern "C" fn(Handle) -> ErrorRef
            ),
            tracker_release: symbol!(
                "LLVMOrcReleaseResourceTracker",
                unsafe extern "C" fn(Handle)
            ),
            add: symbol!(
                "LLVMOrcLLJITAddLLVMIRModuleWithRT",
                unsafe extern "C" fn(Handle, Handle, Handle) -> ErrorRef
            ),
            add_object: symbol!(
                "LLVMOrcLLJITAddObjectFileWithRT",
                unsafe extern "C" fn(Handle, Handle, Handle) -> ErrorRef
            ),
            object_transform_layer: symbol!(
                "LLVMOrcLLJITGetObjTransformLayer",
                unsafe extern "C" fn(Handle) -> Handle
            ),
            set_object_transform: symbol!(
                "LLVMOrcObjectTransformLayerSetTransform",
                unsafe extern "C" fn(Handle, ObjectTransformCallback, Handle)
            ),
            create_string_error: symbol!(
                "LLVMCreateStringError",
                unsafe extern "C" fn(*const c_char) -> ErrorRef
            ),
            host_cpu: symbol!("LLVMGetHostCPUName", unsafe extern "C" fn() -> *mut c_char),
            host_features: symbol!(
                "LLVMGetHostCPUFeatures",
                unsafe extern "C" fn() -> *mut c_char
            ),
            triple: symbol!(
                "LLVMOrcLLJITGetTripleString",
                unsafe extern "C" fn(Handle) -> *const c_char
            ),
            data_layout: symbol!(
                "LLVMOrcLLJITGetDataLayoutStr",
                unsafe extern "C" fn(Handle) -> *const c_char
            ),
            error_message: symbol!(
                "LLVMGetErrorMessage",
                unsafe extern "C" fn(ErrorRef) -> *mut c_char
            ),
            error_dispose: symbol!("LLVMDisposeErrorMessage", unsafe extern "C" fn(*mut c_char)),
            error_consume: symbol!("LLVMConsumeError", unsafe extern "C" fn(ErrorRef)),
            set_error_reporter: symbol!(
                "LLVMOrcExecutionSessionSetErrorReporter",
                unsafe extern "C" fn(Handle, SessionErrorCallback, Handle)
            ),
        };
        if fresh {
            PROCESS_LIBRARY
                .set(handle as usize)
                .map_err(|_| error("LLVM process anchor already initialized"))?;
            api._library.owned = false;
        }
        Ok(api)
    }
    fn compatibility_bytes(&self) -> Vec<u8> {
        // Private in-memory capability, never a persistent artifact identity.
        // This loader uses LLVM's implicit host target/CPU feature policy.
        let mut bytes = self.persistent_compatibility_bytes();
        bytes.extend_from_slice(&(self as *const Self as usize as u64).to_le_bytes());
        for symbol in crate::jit_runtime::symbols() {
            bytes.extend_from_slice(&(symbol.address as u64).to_le_bytes());
        }
        bytes
    }
    fn persistent_compatibility_bytes(&self) -> Vec<u8> {
        // Runtime addresses and loader capability pointers cannot identify a
        // cross-process artifact. Exact compiler build inputs and ABI do.
        static SOURCE_IDENTITY: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let source_identity = SOURCE_IDENTITY.get_or_init(|| {
            let mut identity = Vec::new();
            // Embedded build inputs, rather than mutable files read at runtime.
            for (path, source) in [
                ("src/native.rs", &include_bytes!("native.rs")[..]),
                (
                    "src/native_shared.rs",
                    &include_bytes!("native_shared.rs")[..],
                ),
                (
                    "src/native_shared_checked.rs",
                    &include_bytes!("native_shared_checked.rs")[..],
                ),
                (
                    "src/native_shared_glue.rs",
                    &include_bytes!("native_shared_glue.rs")[..],
                ),
                (
                    "src/native_shared_layout.rs",
                    &include_bytes!("native_shared_layout.rs")[..],
                ),
                (
                    "src/native_shared_values.rs",
                    &include_bytes!("native_shared_values.rs")[..],
                ),
                (
                    "src/native_shared_instructions.rs",
                    &include_bytes!("native_shared_instructions.rs")[..],
                ),
                (
                    "src/source_regions.rs",
                    &include_bytes!("source_regions.rs")[..],
                ),
                (
                    "src/jit_metadata.rs",
                    &include_bytes!("jit_metadata.rs")[..],
                ),
                (
                    "src/jit_incremental.rs",
                    &include_bytes!("jit_incremental.rs")[..],
                ),
                ("src/jit_runtime.rs", &include_bytes!("jit_runtime.rs")[..]),
                (
                    "src/jit_shared_runtime.rs",
                    &include_bytes!("jit_shared_runtime.rs")[..],
                ),
                (
                    "src/jit_execution.rs",
                    &include_bytes!("jit_execution.rs")[..],
                ),
                ("src/jit.rs", &include_bytes!("jit.rs")[..]),
                (
                    "runtime/scalar_text.rs",
                    &include_bytes!("../runtime/scalar_text.rs")[..],
                ),
                (
                    "runtime/buffer_heap.rs",
                    &include_bytes!("../runtime/buffer_heap.rs")[..],
                ),
                (
                    "runtime/octet_heap.rs",
                    &include_bytes!("../runtime/octet_heap.rs")[..],
                ),
                (
                    "runtime/octet_views.rs",
                    &include_bytes!("../runtime/octet_views.rs")[..],
                ),
                (
                    "runtime/returned_views.rs",
                    &include_bytes!("../runtime/returned_views.rs")[..],
                ),
                (
                    "runtime/shared_native.rs",
                    &include_bytes!("../runtime/shared_native.rs")[..],
                ),
                (
                    "runtime/shared_kernel.rs",
                    &include_bytes!("../runtime/shared_kernel.rs")[..],
                ),
                (
                    "runtime/shared_checked.rs",
                    &include_bytes!("../runtime/shared_checked.rs")[..],
                ),
                (
                    "runtime/partial_runtime.rs",
                    &include_bytes!("../runtime/partial_runtime.rs")[..],
                ),
            ] {
                identity.extend_from_slice(&(path.len() as u64).to_le_bytes());
                identity.extend_from_slice(path.as_bytes());
                let hash = crate::digest::sha256_bytes(source);
                identity.extend_from_slice(&(hash.len() as u64).to_le_bytes());
                identity.extend_from_slice(&hash);
            }
            identity
        });
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(self.build_identity.len() as u64).to_le_bytes());
        bytes.extend_from_slice(&self.build_identity);
        bytes.extend_from_slice(&(source_identity.len() as u64).to_le_bytes());
        bytes.extend_from_slice(source_identity);
        for field in [
            "khan-checked-incremental-v1",
            env!("CARGO_PKG_VERSION"),
            "direct-llvm-v1;pipeline=",
            LOCAL_LLVM_VERSION,
            LOCAL_LLVM_SHA256,
            "linux-x86_64;LLJIT-default-native-target-and-features",
            "strict-ieee-numeric-v1;host-scalar-abi-v1;bit-cell-wrapper-v1",
            "checked-runtime-semantics-v2;invocation-local-shared-and-octets",
            crate::native::SHARED_NATIVE_ABI_ID,
            crate::native::SHARED_CHECKED_JIT_ABI_ID,
        ] {
            bytes.extend_from_slice(&(field.len() as u64).to_le_bytes());
            bytes.extend_from_slice(field.as_bytes());
        }
        for symbol in crate::jit_runtime::symbols() {
            for field in [symbol.name, symbol.prototype] {
                bytes.extend_from_slice(&(field.len() as u64).to_le_bytes());
                bytes.extend_from_slice(field.as_bytes());
            }
        }
        bytes
    }
    fn consume_error(&self, value: ErrorRef, operation: &str) -> Result<(), Diagnostic> {
        if value.is_null() {
            return Ok(());
        }
        let message = unsafe { (self.error_message)(value) };
        let text = bounded_message(message);
        unsafe {
            (self.error_dispose)(message);
        }
        Err(error(format!("ORC {operation}: {text}")))
    }
    fn consume_message(&self, message: *mut c_char) -> String {
        let text = bounded_message(message);
        if !message.is_null() {
            unsafe {
                (self.message_dispose)(message);
            }
        }
        text
    }
}
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn process_build_identity() -> Result<[u8; 32], Diagnostic> {
    static IDENTITY: std::sync::OnceLock<Result<[u8; 32], Diagnostic>> = std::sync::OnceLock::new();
    IDENTITY
        .get_or_init(|| {
            use sha2::{Digest, Sha256};
            use std::io::Read;
            const MAX_EXECUTABLE_BYTES: u64 = 512 * 1024 * 1024;
            // /proc/self/exe opens the actual running inode, even if its pathname
            // has since been replaced. The open descriptor pins that inode during
            // hashing. Linux refuses in-place writes to the executing binary.
            let mut file = std::fs::File::open("/proc/self/exe")
                .map_err(|failure| error(format!("compiler build identity open: {failure}")))?;
            let metadata = file
                .metadata()
                .map_err(|failure| error(format!("compiler build identity metadata: {failure}")))?;
            if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_EXECUTABLE_BYTES {
                return Err(error("compiler executable identity allowance exhausted"));
            }
            let mut hash = Sha256::new();
            let mut buffer = [0; 65_536];
            let mut total = 0u64;
            loop {
                let count = file
                    .read(&mut buffer)
                    .map_err(|failure| error(format!("compiler build identity read: {failure}")))?;
                if count == 0 {
                    break;
                }
                total = total
                    .checked_add(count as u64)
                    .ok_or_else(|| error("compiler executable identity allowance exhausted"))?;
                if total > MAX_EXECUTABLE_BYTES {
                    return Err(error("compiler executable identity allowance exhausted"));
                }
                hash.update(&buffer[..count]);
            }
            if total != metadata.len() {
                return Err(error("compiler executable changed during identity read"));
            }
            Ok(hash.finalize().into())
        })
        .clone()
}
fn check_identity(digest: &str, version: (u32, u32, u32)) -> Result<(), Diagnostic> {
    if digest != LOCAL_LLVM_SHA256 {
        return Err(error("pinned local LLVM SHA-256 mismatch"));
    }
    if version != (23, 1, 7) {
        return Err(error("pinned local LLVM version mismatch"));
    }
    Ok(())
}
/// The pinned shared library lives in the private SDK selected by `KHAN_MLIR_PREFIX`; no host
/// package path is consulted. Its bytes are still checked against `LOCAL_LLVM_SHA256` before loading.
fn pinned_library_path() -> Result<std::path::PathBuf, Diagnostic> {
    let prefix = std::env::var_os(SDK_PREFIX_ENV)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            error(format!(
                "pinned LLVM library unavailable: {SDK_PREFIX_ENV} does not select the pinned private SDK"
            ))
        })?;
    Ok(std::path::Path::new(&prefix).join(LIBRARY_RELATIVE_PATH))
}
fn bounded_message(message: *const c_char) -> String {
    if message.is_null() {
        return "no LLVM diagnostic".into();
    }
    // LLVM owns a valid NUL-terminated diagnostic. Bound the copied payload;
    // avoid scanning an arbitrarily long C string before enforcing the limit.
    let mut bytes = Vec::with_capacity(MAX_DIAGNOSTIC_BYTES);
    for index in 0..MAX_DIAGNOSTIC_BYTES {
        let byte = unsafe { *message.add(index) } as u8;
        if byte == 0 {
            return String::from_utf8_lossy(&bytes).into_owned();
        }
        bytes.push(byte);
    }
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    text.push_str(" [LLVM diagnostic truncated]");
    text
}

// C layouts follow the exact LLVM23 llvm-c/Orc.h definitions.
#[repr(C)]
struct SearchElement {
    dylib: Handle,
    flags: i32,
}
#[repr(C)]
struct LookupElement {
    name: Handle,
    flags: i32,
}
#[repr(C)]
struct SymbolFlags {
    generic: u8,
    target: u8,
}
#[repr(C)]
struct EvaluatedSymbol {
    address: u64,
    flags: SymbolFlags,
}
#[repr(C)]
struct SymbolPair {
    name: Handle,
    symbol: EvaluatedSymbol,
}
type LookupCallback = unsafe extern "C" fn(ErrorRef, *mut SymbolPair, usize, Handle);
struct LookupCompletion {
    result: Result<u64, Diagnostic>,
    on_requesting_thread: bool,
}
struct LookupContext {
    sender: std::sync::mpsc::SyncSender<LookupCompletion>,
    requesting_thread: std::thread::ThreadId,
    error_message: unsafe extern "C" fn(ErrorRef) -> *mut c_char,
    error_dispose: unsafe extern "C" fn(*mut c_char),
}
struct ErrorString {
    message: *mut c_char,
    dispose: unsafe extern "C" fn(*mut c_char),
}
impl Drop for ErrorString {
    fn drop(&mut self) {
        if !self.message.is_null() {
            unsafe {
                (self.dispose)(self.message);
            }
        }
    }
}
unsafe extern "C" fn lookup_callback(
    failure: ErrorRef,
    pairs: *mut SymbolPair,
    count: usize,
    context: Handle,
) {
    // Exact pinned implementation calls once with this unchanged heap pointer.
    let context = unsafe { Box::from_raw(context.cast::<LookupContext>()) };
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if !failure.is_null() {
            let message = ErrorString {
                message: unsafe { (context.error_message)(failure) },
                dispose: context.error_dispose,
            };
            return Err(error(format!(
                "ORC materialize leaf: {}",
                bounded_message(message.message)
            )));
        }
        if count != 1 || pairs.is_null() {
            return Err(error("ORC lookup returned an unexpected result shape"));
        }
        let address = unsafe { (*pairs).symbol.address };
        if address == 0 {
            return Err(error("LLVM returned a null callable address"));
        }
        Ok(address)
    }))
    .unwrap_or_else(|_| {
        Err(error(
            "ORC lookup callback failed without unwinding across C",
        ))
    });
    // No Rc<Api> crosses callback threads. Pair data is borrowed only during
    // the callback; native errors are consumed before completion is sent.
    let completion = LookupCompletion {
        result: outcome,
        on_requesting_thread: std::panic::catch_unwind(|| {
            std::thread::current().id() == context.requesting_thread
        })
        .unwrap_or(false),
    };
    if context.sender.send(completion).is_err() {
        report("J001: ORC lookup completion receiver was dropped");
    }
}

type SessionErrorCallback = unsafe extern "C" fn(Handle, ErrorRef);
struct ReporterState {
    diagnostics: Vec<Diagnostic>,
    omitted: bool,
}
struct ReporterContext {
    state: std::sync::Arc<std::sync::Mutex<ReporterState>>,
    error_message: unsafe extern "C" fn(ErrorRef) -> *mut c_char,
    error_dispose: unsafe extern "C" fn(*mut c_char),
    error_consume: unsafe extern "C" fn(ErrorRef),
}
fn drain_reporter(state: &std::sync::Mutex<ReporterState>) -> Vec<Diagnostic> {
    let mut state = state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut diagnostics = std::mem::take(&mut state.diagnostics);
    state.diagnostics = Vec::with_capacity(MAX_SESSION_DIAGNOSTICS);
    if std::mem::replace(&mut state.omitted, false) {
        diagnostics.push(error(
            "LLVM session diagnostic allowance exhausted; further errors consumed",
        ));
    }
    diagnostics
}
struct OwnedError {
    value: ErrorRef,
    consume: unsafe extern "C" fn(ErrorRef),
}
impl Drop for OwnedError {
    fn drop(&mut self) {
        if !self.value.is_null() {
            unsafe {
                (self.consume)(self.value);
            }
        }
    }
}
unsafe extern "C" fn session_error_callback(context: Handle, failure: ErrorRef) {
    // Engine owns the registration, Generation owns stable heap userdata.
    // On quarantine that userdata is retained with the possibly-live engine.
    let context = unsafe { &*context.cast::<ReporterContext>() };
    if failure.is_null() {
        return;
    }
    let mut owned = OwnedError {
        value: failure,
        consume: context.error_consume,
    };
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut state = context
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.diagnostics.len() >= MAX_SESSION_DIAGNOSTICS {
            state.omitted = true;
            return;
        }
        let failure = std::mem::replace(&mut owned.value, std::ptr::null_mut());
        let message = ErrorString {
            message: unsafe { (context.error_message)(failure) },
            dispose: context.error_dispose,
        };
        state.diagnostics.push(error(format!(
            "ORC execution session: {}",
            bounded_message(message.message)
        )));
    }));
    if caught.is_err() {
        // Record an explicit failure instead of silently admitting a candidate
        // after callback formatting/bookkeeping panics. OwnedError consumes any
        // native error whose ownership had not already moved into ErrorString.
        context
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .omitted = true;
    }
}

type ObjectTransformCallback = unsafe extern "C" fn(Handle, *mut Handle) -> ErrorRef;
#[derive(Default)]
struct ObjectCaptureState {
    object: Option<Vec<u8>>,
    failure: Option<&'static str>,
}
struct ObjectCaptureContext {
    state: std::sync::Mutex<ObjectCaptureState>,
    buffer_start: unsafe extern "C" fn(Handle) -> *const c_char,
    buffer_size: unsafe extern "C" fn(Handle) -> usize,
    buffer_dispose: unsafe extern "C" fn(Handle),
    create_error: unsafe extern "C" fn(*const c_char) -> ErrorRef,
    #[cfg(test)]
    panic_capture: std::sync::atomic::AtomicBool,
}
impl ObjectCaptureContext {
    fn new(api: &Api) -> Self {
        Self {
            state: std::sync::Mutex::new(ObjectCaptureState::default()),
            buffer_start: api.buffer_start,
            buffer_size: api.buffer_size,
            buffer_dispose: api.buffer_dispose,
            create_error: api.create_string_error,
            #[cfg(test)]
            panic_capture: std::sync::atomic::AtomicBool::new(false),
        }
    }
    fn failure(&self) -> Option<&'static str> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .failure
    }
    fn capture(&self, object: Handle) -> Result<(), &'static str> {
        #[cfg(test)]
        if self
            .panic_capture
            .swap(false, std::sync::atomic::Ordering::Relaxed)
        {
            panic!("injected object capture panic");
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(failure) = state.failure {
            return Err(failure);
        }
        if object.is_null() {
            return Err("ORC object capture received a null buffer");
        }
        let size = unsafe { (self.buffer_size)(object) };
        if size == 0 {
            return Err("ORC object capture received an empty object");
        }
        if size > MAX_CACHED_OBJECT_BYTES {
            return Err("ORC object capture byte allowance exhausted");
        }
        if state.object.is_some() {
            return Err("ORC checked batch produced more than one object");
        }
        let start = unsafe { (self.buffer_start)(object) };
        if start.is_null() {
            return Err("ORC object capture received a null byte pointer");
        }
        let mut copy = Vec::new();
        copy.try_reserve_exact(size)
            .map_err(|_| "ORC object capture allocation failed")?;
        // LLVM23 owns a valid buffer of this reported size throughout the
        // callback. Keep only bounded owned bytes, never its borrowed pointer.
        copy.extend_from_slice(unsafe { std::slice::from_raw_parts(start.cast(), size) });
        state.object = Some(copy);
        Ok(())
    }
}
unsafe extern "C" fn object_transform_callback(context: Handle, object: *mut Handle) -> ErrorRef {
    // This stable heap context contains no Rc/Cell/RefCell and survives all
    // possibly-live engine callbacks, including uncertain cleanup/quarantine.
    let context = unsafe { &*context.cast::<ObjectCaptureContext>() };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if object.is_null() {
            return Err("ORC object capture received a null output slot");
        }
        context.capture(unsafe { *object })
    }))
    .unwrap_or(Err("ORC object capture callback panicked"));
    match result {
        Ok(()) => std::ptr::null_mut(), // unchanged input ownership returns to ORC
        Err(failure) => {
            let mut state = context
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.failure.get_or_insert(failure); // sticky even after a later callback
            state.object = None;
            drop(state);
            if !object.is_null() {
                let owned = unsafe { std::mem::replace(&mut *object, std::ptr::null_mut()) };
                if !owned.is_null() {
                    unsafe {
                        (context.buffer_dispose)(owned);
                    }
                }
            }
            // LLVM-C Orc.h:451: error consumes/disposes input and nulls slot.
            // A static message requires no fallible formatting/allocation in Rust.
            unsafe { (context.create_error)(c"ORC checked object capture rejected input".as_ptr()) }
        }
    }
}

struct Generation {
    api: Rc<Api>,
    accounting: Rc<Accounting>,
    jit: Handle,
    tracker: Handle,
    dylib: Handle,
    call: unsafe extern "C" fn() -> i64,
    checked_call: Option<CheckedCall>,
    ir_budget: usize,
    charged: bool,
    asynchronous_completion: Cell<bool>,
    reporter: Option<Box<ReporterContext>>,
    object_capture: Option<Box<ObjectCaptureContext>>,
    input_added: Cell<bool>,
    dependencies: Vec<Rc<Generation>>,
    materialized: RefCell<std::collections::BTreeMap<String, u64>>,
    target_identity: Vec<u8>,
    healthy: Cell<bool>,
}
impl Generation {
    fn create(
        api: Rc<Api>,
        accounting: Rc<Accounting>,
        ir: &str,
        symbol: &str,
    ) -> Result<Self, Diagnostic> {
        Self::create_with_abi(api, accounting, ir, symbol, false)
    }
    fn create_with_abi(
        api: Rc<Api>,
        accounting: Rc<Accounting>,
        ir: &str,
        symbol: &str,
        checked: bool,
    ) -> Result<Self, Diagnostic> {
        let mut generation = if checked {
            Self::create_checked_batch(api, accounting, ir, &[], Vec::new())?
        } else {
            Self::create_batch(api, accounting, ir, false, &[], Vec::new())?
        };
        let address = generation.lookup(symbol)?;
        if address == 0 {
            return Err(error("LLVM returned a null callable address"));
        }
        if checked {
            generation.checked_call =
                Some(unsafe { std::mem::transmute::<usize, CheckedCall>(address as usize) });
        } else {
            generation.call = unsafe {
                std::mem::transmute::<usize, unsafe extern "C" fn() -> i64>(address as usize)
            };
        }
        Ok(generation)
    }
    fn create_checked_batch(
        api: Rc<Api>,
        accounting: Rc<Accounting>,
        ir: &str,
        bindings: &[(String, u64)],
        dependencies: Vec<Rc<Generation>>,
    ) -> Result<Self, Diagnostic> {
        Self::create_batch(api, accounting, ir, true, bindings, dependencies)
    }
    fn create_batch(
        api: Rc<Api>,
        accounting: Rc<Accounting>,
        ir: &str,
        checked: bool,
        bindings: &[(String, u64)],
        dependencies: Vec<Rc<Generation>>,
    ) -> Result<Self, Diagnostic> {
        let ir_budget = if checked {
            16 * 1024 * 1024
        } else {
            MAX_IR_BYTES
        };
        if ir.len() > ir_budget {
            return Err(error("ORC logical LLVM byte allowance exhausted"));
        }
        let generation = Self::prepare_batch(api, accounting, checked, bindings, dependencies)?;
        generation.add_ir(ir)?;
        Ok(generation)
    }
    /// Empty compiler-private checked engine. Caller performs full source
    /// admission and exact artifact trust checks before adding a cached object.
    fn prepare_checked_batch(
        api: Rc<Api>,
        accounting: Rc<Accounting>,
        bindings: &[(String, u64)],
        dependencies: Vec<Rc<Generation>>,
    ) -> Result<Self, Diagnostic> {
        Self::prepare_batch(api, accounting, true, bindings, dependencies)
    }
    fn prepare_batch(
        api: Rc<Api>,
        accounting: Rc<Accounting>,
        checked: bool,
        bindings: &[(String, u64)],
        dependencies: Vec<Rc<Generation>>,
    ) -> Result<Self, Diagnostic> {
        let ir_budget = if checked {
            16 * 1024 * 1024
        } else {
            MAX_IR_BYTES
        };
        if accounting.live.get() >= MAX_GENERATIONS {
            return Err(error("retained ORC generation limit exhausted"));
        }
        let mut seen_owners = std::collections::BTreeSet::new();
        let mut unique_dependencies = Vec::new();
        for dependency in dependencies {
            if !Rc::ptr_eq(&api, &dependency.api)
                || !Rc::ptr_eq(&accounting, &dependency.accounting)
            {
                return Err(error("retained dependency belongs to another loader"));
            }
            dependency.ensure_healthy()?;
            if seen_owners.insert(Rc::as_ptr(&dependency) as usize) {
                unique_dependencies.push(dependency);
            }
        }
        let dependencies = unique_dependencies;
        let mut symbols = std::collections::BTreeSet::new();
        for (name, address) in bindings {
            let encoded = name.strip_prefix("khan_").unwrap_or("");
            if encoded.is_empty()
                || encoded.len() > 512
                || encoded.len() % 2 != 0
                || !encoded
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            {
                return Err(error("invalid private body binding symbol"));
            }
            if *address == 0 {
                return Err(error("null retained dependency address"));
            }
            if !symbols.insert(name) {
                return Err(error("duplicate retained dependency symbol"));
            }
            if !dependencies
                .iter()
                .any(|owner| owner.materialized.borrow().get(name) == Some(address))
            {
                return Err(error(
                    "retained dependency address lacks matching materialized owner",
                ));
            }
        }
        let mut jit = std::ptr::null_mut();
        api.consume_error(
            unsafe { (api.create)(&mut jit, std::ptr::null_mut()) },
            "create LLJIT",
        )?;
        if jit.is_null() {
            return Err(error("LLVM returned a null LLJIT"));
        }
        let mut reporter = Box::new(ReporterContext {
            state: std::sync::Arc::new(std::sync::Mutex::new(ReporterState {
                diagnostics: Vec::with_capacity(MAX_SESSION_DIAGNOSTICS),
                omitted: false,
            })),
            error_message: api.error_message,
            error_dispose: api.error_dispose,
            error_consume: api.error_consume,
        });
        unsafe {
            (api.set_error_reporter)(
                (api.session)(jit),
                session_error_callback,
                (&mut *reporter as *mut ReporterContext).cast(),
            );
        }
        let dylib = unsafe { (api.bare_dylib)((api.session)(jit), c"khan-pure-leaf".as_ptr()) };
        let tracker = if dylib.is_null() {
            std::ptr::null_mut()
        } else {
            unsafe { (api.tracker)(dylib) }
        };
        // A private placeholder is never exposed or called before materialization.
        unsafe extern "C" fn not_callable() -> i64 {
            0
        }
        accounting.live.set(accounting.live.get() + 1);
        let object_capture = checked.then(|| Box::new(ObjectCaptureContext::new(&api)));
        let mut generation = Self {
            api,
            accounting,
            jit,
            tracker,
            dylib,
            call: not_callable,
            checked_call: None,
            ir_budget,
            charged: true,
            asynchronous_completion: Cell::new(false),
            reporter: Some(reporter),
            object_capture,
            input_added: Cell::new(false),
            dependencies,
            materialized: RefCell::new(std::collections::BTreeMap::new()),
            target_identity: Vec::new(),
            healthy: Cell::new(true),
        };
        if tracker.is_null() {
            return Err(error("LLVM returned a null resource tracker"));
        }
        generation.target_identity = generation.read_target_identity()?;
        for dependency in &generation.dependencies {
            if dependency.target_identity != generation.target_identity {
                return Err(error("retained dependency LLJIT target/layout mismatch"));
            }
        }
        if checked {
            let capture = generation.object_capture.as_mut().expect("checked context");
            unsafe {
                (generation.api.set_object_transform)(
                    (generation.api.object_transform_layer)(generation.jit),
                    object_transform_callback,
                    (&mut **capture as *mut ObjectCaptureContext).cast(),
                );
            }
            for binding in crate::jit_runtime::symbols() {
                generation.define_absolute(binding.name, binding.address as u64)?;
            }
            // LLVM can lower admitted aggregate copies to this C libcall.
            // Bind it explicitly without opening ambient process lookup.
            generation.define_absolute(
                "memcpy",
                crate::jit_runtime::compiler_memcpy as *const () as usize as u64,
            )?;
        }
        for (name, address) in bindings {
            generation.define_absolute(name, *address)?;
        }
        Ok(generation)
    }
    fn ensure_healthy(&self) -> Result<(), Diagnostic> {
        if self.jit.is_null() || !self.healthy.get() || self.asynchronous_completion.get() {
            return Err(error("retained dependency is unhealthy or quarantined"));
        }
        if let Some(failure) = self
            .object_capture
            .as_ref()
            .and_then(|context| context.failure())
        {
            self.healthy.set(false);
            return Err(error(failure));
        }
        let diagnostics = self.take_session_diagnostics();
        if !diagnostics.is_empty() {
            self.healthy.set(false);
            for diagnostic in diagnostics {
                self.accounting.record_terminal(diagnostic);
            }
            return Err(error("retained dependency has native session diagnostics"));
        }
        for dependency in &self.dependencies {
            dependency.ensure_healthy()?;
        }
        Ok(())
    }
    fn dependency_closure_ids(&self) -> Result<std::collections::BTreeSet<usize>, Diagnostic> {
        self.ensure_healthy()?;
        let mut ids = std::collections::BTreeSet::new();
        let mut pending = vec![self];
        while let Some(generation) = pending.pop() {
            if ids.insert(generation as *const Self as usize) {
                pending.extend(generation.dependencies.iter().map(Rc::as_ref));
            }
        }
        Ok(ids)
    }
    fn read_target_identity(&self) -> Result<Vec<u8>, Diagnostic> {
        let mut bytes = Vec::new();
        for value in [unsafe { (self.api.triple)(self.jit) }, unsafe {
            (self.api.data_layout)(self.jit)
        }] {
            if value.is_null() {
                return Err(error("LLVM returned null target/layout identity"));
            }
            let mut text = Vec::new();
            for index in 0..=MAX_DIAGNOSTIC_BYTES {
                let byte = unsafe { *value.add(index) } as u8;
                if byte == 0 {
                    break;
                }
                text.push(byte);
            }
            if text.len() > MAX_DIAGNOSTIC_BYTES {
                return Err(error("LLJIT target/layout identity allowance exhausted"));
            }
            bytes.extend_from_slice(&(text.len() as u64).to_le_bytes());
            bytes.extend_from_slice(&text);
        }
        // LLVM23's default LLJIT builder detects the host and uses this CPU
        // and complete signed feature list. Pin actual values as well as the
        // implicit-policy revision; a policy string alone is insufficient.
        for getter in [self.api.host_cpu, self.api.host_features] {
            let pointer = unsafe { getter() };
            if pointer.is_null() {
                return Err(error("LLVM returned null host CPU/features identity"));
            }
            let owned = ErrorString {
                message: pointer,
                dispose: self.api.message_dispose,
            };
            let text = bounded_message(owned.message);
            if text.len() >= MAX_DIAGNOSTIC_BYTES {
                return Err(error(
                    "LLJIT host CPU/features identity allowance exhausted",
                ));
            }
            bytes.extend_from_slice(&(text.len() as u64).to_le_bytes());
            bytes.extend_from_slice(text.as_bytes());
        }
        Ok(bytes)
    }
    fn compatibility_bytes(&self) -> Vec<u8> {
        let mut bytes = self.api.compatibility_bytes();
        bytes.extend_from_slice(&self.target_identity);
        bytes
    }
    fn persistent_compatibility_bytes(&self) -> Vec<u8> {
        let mut bytes = self.api.persistent_compatibility_bytes();
        bytes.extend_from_slice(&self.target_identity);
        bytes
    }
    fn validate_runtime_declarations(&self, ir: &str) -> Result<(), Diagnostic> {
        for binding in crate::jit_runtime::symbols() {
            let (result, arguments) = binding
                .prototype
                .split_once(" (")
                .ok_or_else(|| error("invalid compiler-owned runtime prototype"))?;
            let declaration = format!("declare {result} @{}({arguments}", binding.name);
            if !ir.lines().any(|line| line == declaration) {
                return Err(error(format!(
                    "checked runtime declaration mismatch: {}",
                    binding.name
                )));
            }
        }
        Ok(())
    }
    fn define_absolute(&self, symbol: &str, address: u64) -> Result<(), Diagnostic> {
        if address == 0 {
            return Err(error("null absolute symbol address"));
        }
        let name = CString::new(symbol).map_err(|_| error("ORC symbol contains NUL"))?;
        let mut pair = SymbolPair {
            name: unsafe { (self.api.intern)(self.jit, name.as_ptr()) },
            symbol: EvaluatedSymbol {
                address,
                flags: SymbolFlags {
                    generic: 1 | 4,
                    target: 0,
                },
            },
        };
        // AbsoluteSymbols consumes its name reference. Define consumes its
        // materialization unit only on success; the stack pair stays ours.
        let unit = unsafe { (self.api.absolute_symbols)(&mut pair, 1) };
        if unit.is_null() {
            return Err(error("null absolute symbol materialization unit"));
        }
        let failure = unsafe { (self.api.define)(self.dylib, unit) };
        if !failure.is_null() {
            unsafe {
                (self.api.dispose_unit)(unit);
            }
            return self
                .api
                .consume_error(failure, "define private absolute symbol");
        }
        Ok(())
    }
    fn lookup(&self, name: &str) -> Result<u64, Diagnostic> {
        if self.jit.is_null() || self.asynchronous_completion.get() {
            return Err(error("ORC lookup requires a live synchronous engine"));
        }
        if let Some(failure) = self
            .object_capture
            .as_ref()
            .and_then(|context| context.failure())
        {
            self.healthy.set(false);
            return Err(error(failure));
        }
        let original_name = name;
        let name = CString::new(name).map_err(|_| error("ORC symbol contains NUL"))?;
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let context = Box::new(LookupContext {
            sender,
            requesting_thread: std::thread::current().id(),
            error_message: self.api.error_message,
            error_dispose: self.api.error_dispose,
        });
        let mut search = [SearchElement {
            dylib: self.dylib,
            flags: 0,
        }];
        let mut symbols = [LookupElement {
            name: unsafe { (self.api.intern)(self.jit, name.as_ptr()) },
            flags: 0,
        }];
        // Pinned llvmorg-23.1.7 OrcV2CBindings.cpp:360-372 passes Ctx unchanged
        // on success AND failure, despite the local header's contradictory
        // "Ctx undefined" phrase. Lookup consumes interned Name references;
        // it copies the bounded arrays. Heap userdata lives until exact-once
        // callback, which can run after this C call returns on another thread.
        unsafe {
            (self.api.lookup_session)(
                (self.api.session)(self.jit),
                0,
                search.as_mut_ptr(),
                1,
                symbols.as_mut_ptr(),
                1,
                lookup_callback,
                Box::into_raw(context).cast(),
            );
        }
        // Keep engine, tracker and API alive through completion. No timeout
        // can free userdata while LLVM still owns its callback pointer.
        let completion = receiver
            .recv()
            .map_err(|_| error("ORC lookup callback did not deliver completion"))?;
        if !completion.on_requesting_thread {
            // The callback may send before its LLVM task/lambda finishes.
            // Without an audited task-join contract, never dispose that engine.
            self.asynchronous_completion.set(true);
            return Err(error(
                "off-thread ORC completion is unsupported; engine quarantined",
            ));
        }
        // Same-thread callback plus returned outer C call proves the entire
        // callback/CBinding lambda has finished before publishing the address.
        let session_errors = self.take_session_diagnostics();
        if !session_errors.is_empty() {
            self.healthy.set(false);
        }
        for diagnostic in &session_errors {
            self.accounting.record(diagnostic.clone());
        }
        if let Some(failure) = self
            .object_capture
            .as_ref()
            .and_then(|context| context.failure())
        {
            self.healthy.set(false);
            return Err(error(failure));
        }
        match completion.result {
            Err(diagnostic) => {
                self.healthy.set(false);
                Err(diagnostic)
            }
            Ok(address) if session_errors.is_empty() => {
                self.materialized
                    .borrow_mut()
                    .insert(original_name.into(), address);
                Ok(address)
            }
            Ok(_) => Err(session_errors.into_iter().next().expect("nonempty checked")),
        }
    }
    fn take_session_diagnostics(&self) -> Vec<Diagnostic> {
        let Some(reporter) = &self.reporter else {
            return Vec::new();
        };
        drain_reporter(&reporter.state)
    }
    /// Only checked-code callers may export after eagerly looking up every
    /// selected body and wrapper. This contains actual ORC pre-link object
    /// bytes and contains no serialized materialized callable addresses.
    fn captured_object(&self) -> Result<Vec<u8>, Diagnostic> {
        self.ensure_healthy()?;
        if self.materialized.borrow().is_empty() {
            return Err(error(
                "ORC object export requires completed materialization",
            ));
        }
        let context = self
            .object_capture
            .as_ref()
            .ok_or_else(|| error("ORC object capture requires a checked batch"))?;
        let state = context
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let object = state
            .object
            .as_ref()
            .ok_or_else(|| error("ORC checked batch has no captured object"))?;
        let mut owned = Vec::new();
        owned
            .try_reserve_exact(object.len())
            .map_err(|_| error("ORC object export allocation failed"))?;
        owned.extend_from_slice(object);
        Ok(owned)
    }
    /// Compiler-private trust boundary: caller supplies only the exact object
    /// bytes authenticated against the complete current checked-candidate key.
    /// There is deliberately no public arbitrary-object constructor.
    fn add_cached_object(&self, object: &[u8]) -> Result<(), Diagnostic> {
        self.ensure_healthy()?;
        if self.object_capture.is_none() {
            return Err(error("cached object requires a checked batch"));
        }
        if object.is_empty() {
            return Err(error("cached ORC object is empty"));
        }
        if object.len() > MAX_CACHED_OBJECT_BYTES {
            return Err(error("cached ORC object byte allowance exhausted"));
        }
        if self.input_added.replace(true) {
            return Err(error(
                "ORC checked batch already contains an input object/module",
            ));
        }
        let buffer = unsafe {
            (self.api.buffer_create)(
                object.as_ptr().cast(),
                object.len(),
                c"khan-trusted-checked-object".as_ptr(),
            )
        };
        if buffer.is_null() {
            self.healthy.set(false);
            return Err(error("LLVM returned a null cached-object buffer"));
        }
        // LLVM23 LLJIT.h:181 consumes buffer on both success and failure, just
        // as AddLLVMIRModuleWithRT transfers its thread-safe module.
        let result = self.api.consume_error(
            unsafe { (self.api.add_object)(self.jit, self.tracker, buffer) },
            "add trusted checked object",
        );
        if result.is_err() {
            self.healthy.set(false);
        }
        result
    }
    fn add_ir(&self, ir: &str) -> Result<(), Diagnostic> {
        if ir.len() > self.ir_budget {
            return Err(error("ORC logical LLVM byte allowance exhausted"));
        }
        if self.object_capture.is_some() {
            self.validate_runtime_declarations(ir)?;
            if self.input_added.replace(true) {
                return Err(error(
                    "ORC checked batch already contains an input object/module",
                ));
            }
        }
        let api = &self.api;
        // Context/module/memory-buffer ownership stays local until transfer.
        let context = unsafe { (api.context_create)() };
        let buffer =
            unsafe { (api.buffer_create)(ir.as_ptr().cast(), ir.len(), c"khan-leaf".as_ptr()) };
        let mut module = std::ptr::null_mut();
        let mut message = std::ptr::null_mut();
        let failed = unsafe { (api.parse)(context, buffer, &mut module, &mut message) };
        unsafe {
            (api.buffer_dispose)(buffer);
        } // ParseIRInContext2 does not consume it.
        if failed != 0 {
            let text = api.consume_message(message);
            unsafe {
                (api.context_dispose)(context);
            }
            return Err(error(format!("ORC parse: {text}")));
        }
        if !message.is_null() {
            api.consume_message(message);
        }
        unsafe {
            (api.target)(module, (api.triple)(self.jit));
            (api.layout)(module, (api.data_layout)(self.jit));
        }
        message = std::ptr::null_mut();
        let failed = unsafe { (api.verify)(module, 2, &mut message) }; // LLVMReturnStatusAction
        let text = api.consume_message(message);
        if failed != 0 {
            unsafe {
                (api.module_dispose)(module);
                (api.context_dispose)(context);
            }
            return Err(error(format!("ORC verify: {text}")));
        }
        let safe_context = unsafe { (api.safe_context)(context) }; // consumes context
        let safe_module = unsafe { (api.safe_module)(module, safe_context) }; // consumes module
        unsafe {
            (api.safe_context_dispose)(safe_context);
        } // module retains shared context
        // Add consumes the thread-safe module on success AND on error.
        api.consume_error(
            unsafe { (api.add)(self.jit, self.tracker, safe_module) },
            "add module",
        )
    }
    fn cleanup(&mut self) -> Result<(), Diagnostic> {
        if self.jit.is_null() {
            return Ok(());
        }
        if self.asynchronous_completion.get() {
            return self.quarantine(error(
                "off-thread ORC completion is unsupported; engine quarantined",
            ));
        }
        if !self.tracker.is_null() {
            if let Err(diagnostic) = self.api.consume_error(
                unsafe { (self.api.tracker_remove)(self.tracker) },
                "remove generation",
            ) {
                return self.quarantine(diagnostic);
            }
            unsafe {
                (self.api.tracker_release)(self.tracker);
            }
            self.tracker = std::ptr::null_mut();
        }
        let errors = self.take_session_diagnostics();
        if let Some(diagnostic) = errors.first() {
            for extra in errors.iter().skip(1) {
                self.accounting.record_terminal(extra.clone());
            }
            return self.quarantine(diagnostic.clone());
        }
        let jit = std::mem::replace(&mut self.jit, std::ptr::null_mut());
        if let Err(diagnostic) = self
            .api
            .consume_error(unsafe { (self.api.dispose)(jit) }, "dispose generation")
        {
            return self.quarantine(diagnostic);
        }
        // LLVM23 DisposeLLJIT deletes and returns success even when its
        // destructor's endSession reports an error: inspect the reporter too.
        let errors = self.take_session_diagnostics();
        if let Some(diagnostic) = errors.first() {
            for extra in errors.iter().skip(1) {
                self.accounting.record_terminal(extra.clone());
            }
            return self.quarantine(diagnostic.clone());
        }
        self.reporter = None;
        self.object_capture = None;
        self.dependencies.clear();
        self.healthy.set(false);
        if self.charged {
            self.accounting.live.set(self.accounting.live.get() - 1);
            self.charged = false;
        }
        Ok(())
    }
    fn quarantine(&mut self, diagnostic: Diagnostic) -> Result<(), Diagnostic> {
        // Code/library ownership on a failed cleanup is deliberately retained,
        // and quota is never refunded. No public handle may call that engine.
        std::mem::forget(self.api.clone());
        // Leaked caller machine code may still contain dependency addresses.
        // Leaking its direct strong owners preserves the entire finite DAG.
        std::mem::forget(std::mem::take(&mut self.dependencies));
        self.healthy.set(false);
        self.jit = std::ptr::null_mut();
        self.tracker = std::ptr::null_mut();
        if let Some(reporter) = self.reporter.take() {
            let mut states = self.accounting.quarantined_reporters.borrow_mut();
            if states.len() < MAX_GENERATIONS {
                states.push(reporter.state.clone());
            }
            std::mem::forget(reporter);
        }
        if let Some(capture) = self.object_capture.take() {
            std::mem::forget(capture);
        }
        self.accounting.record_terminal(diagnostic.clone());
        report(&diagnostic);
        Err(diagnostic)
    }
}
impl Drop for Generation {
    fn drop(&mut self) {
        let _reported_or_quarantined = self.cleanup();
    }
}

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod tests {
    use super::*;
    fn checked_ir(body: &str) -> String {
        let mut ir = String::new();
        for binding in crate::jit_runtime::symbols() {
            let (result, arguments) = binding.prototype.split_once(" (").unwrap();
            ir.push_str(&format!("declare {result} @{}({arguments}\n", binding.name));
        }
        ir.push_str(body);
        ir
    }
    #[test]
    fn actual_shared_orc_count_failure_cleans_and_same_code_recovers() {
        for family in ["local", "atomic"] {
            let program = crate::compile_with_profile(
            &format!("fn answer()->i64 effects [allocation trap nontermination-possible]{{41 {family}.shared.new[i64] let owner owner {family}.shared.retain[i64] {family}.shared.drop[i64] owner {family}.shared.try_unwrap.match[i64]{{1 +}}{{{family}.shared.drop[i64] -1}}}}"),
            &Default::default(),
            crate::check::LanguageProfile::SharedOwnershipExperiment0,
        ).unwrap();
            let ir = crate::native::emit_checked_llvm(&program, "answer").unwrap();
            let mut generation = Generation::create_with_abi(
                Rc::new(Api::load().unwrap()),
                accounting(),
                &ir,
                "khan_jit_entry",
                true,
            )
            .unwrap();
            let call = generation.checked_call.unwrap();
            let limits = crate::eval::RunLimits::default();
            let mut cells = [0u64];
            {
                let mut context = crate::jit_runtime::RuntimeContext::new(&limits).unwrap();
                context.set_shared_count_limit_for_test(1);
                // SAFETY: the admitted wrapper and its generation outlive this
                // invocation; input is empty and output has its one scalar cell.
                let status =
                    unsafe { call(context.as_opaque_ptr(), [].as_ptr(), cells.as_mut_ptr()) };
                let no_alloc = crate::test_allocator::NoAlloc::new();
                context.finish_cleanup();
                drop(no_alloc);
                assert_eq!(status, 121);
                assert_eq!(context.diagnostic().unwrap().code, "R121");
                assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
            }
            {
                let mut context = crate::jit_runtime::RuntimeContext::new(&limits).unwrap();
                // SAFETY: same retained admitted code, fresh context and scalar cell.
                let status =
                    unsafe { call(context.as_opaque_ptr(), [].as_ptr(), cells.as_mut_ptr()) };
                let no_alloc = crate::test_allocator::NoAlloc::new();
                context.finish_cleanup();
                drop(no_alloc);
                assert_eq!(status, 0);
                assert!(context.diagnostic().is_none());
                assert_eq!(cells, [42]);
                assert_eq!((context.live_bytes(), context.live_handles()), (0, 0));
            }
            generation.cleanup().unwrap();
        }
    }
    #[test]
    fn actual_checked_object_reload_restores_calls_resources_and_errors() {
        let api = Rc::new(Api::load().unwrap());
        let counts = accounting();
        let program = crate::compile_with_profile(
            "fn helper()->i64{17} fn main() effects [allocation host-io trap]{2 buffer.new let b b 0 helper buffer.set b 0 buffer.get println trap}",
            &Default::default(),
            crate::check::LanguageProfile::RowEffectsExperiment0,
        ).unwrap();
        let ir = crate::native::emit_checked_llvm(&program, "main").unwrap();
        let mut cold =
            Generation::create_checked_batch(api.clone(), counts.clone(), &ir, &[], Vec::new())
                .unwrap();
        assert!(cold.captured_object().is_err()); // capture precedes materialization only
        cold.lookup("khan_jit_entry").unwrap();
        let object = cold.captured_object().unwrap();
        assert_eq!(&object[..4], b"\x7fELF");
        let compatibility = cold.persistent_compatibility_bytes();
        cold.cleanup().unwrap();
        assert_eq!(counts.live.get(), 0);
        let mut restored =
            Generation::prepare_checked_batch(api, counts.clone(), &[], Vec::new()).unwrap();
        assert_eq!(compatibility, restored.persistent_compatibility_bytes());
        restored.add_cached_object(&object).unwrap();
        let call = unsafe {
            std::mem::transmute::<usize, CheckedCall>(
                restored.lookup("khan_jit_entry").unwrap() as usize
            )
        };
        for _ in 0..2 {
            let mut context =
                crate::jit_runtime::RuntimeContext::new(&crate::eval::RunLimits::default())
                    .unwrap();
            assert_ne!(
                unsafe {
                    call(
                        context.as_opaque_ptr(),
                        std::ptr::null(),
                        std::ptr::null_mut(),
                    )
                },
                0
            );
            context.finish_cleanup();
            assert_eq!(context.diagnostic().unwrap().code, "R012");
            assert_eq!(context.output(), "17\n");
            assert_eq!(context.releases(), &[16]);
            assert_eq!(context.live_bytes(), 0);
            assert_eq!(context.live_handles(), 0);
        }
        restored.cleanup().unwrap();
        assert_eq!(counts.live.get(), 0);
    }
    #[test]
    fn persistent_loader_identity_excludes_process_addresses() {
        let first = Api::load().unwrap();
        let second = Api::load().unwrap();
        assert_ne!(first.compatibility_bytes(), second.compatibility_bytes());
        assert_eq!(
            first.persistent_compatibility_bytes(),
            second.persistent_compatibility_bytes()
        );
        let digest = crate::digest::sha256_bytes(&std::fs::read("/proc/self/exe").unwrap());
        assert!(
            first
                .persistent_compatibility_bytes()
                .windows(digest.len())
                .any(|bytes| bytes == digest)
        );
    }
    #[test]
    fn cached_object_empty_and_oversized_input_rejected_before_add() {
        let api = Rc::new(Api::load().unwrap());
        let mut generation =
            Generation::prepare_checked_batch(api, accounting(), &[], Vec::new()).unwrap();
        assert!(
            generation
                .add_cached_object(&[])
                .unwrap_err()
                .message
                .contains("empty")
        );
        assert!(
            generation
                .add_cached_object(&vec![0; 32 * 1024 * 1024 + 1])
                .unwrap_err()
                .message
                .contains("allowance")
        );
        generation.cleanup().unwrap();
    }
    #[test]
    fn actual_object_capture_rejects_oversize_before_linking_and_failure_is_sticky() {
        unsafe extern "C" fn oversized(_: Handle) -> usize {
            MAX_CACHED_OBJECT_BYTES + 1
        }
        let mut api = Api::load().unwrap();
        api.buffer_size = oversized;
        let api = Rc::new(api);
        let counts = accounting();
        let mut generation = Generation::create_checked_batch(
            api.clone(),
            counts.clone(),
            &checked_ir("define i64 @khan_61(ptr %ctx) { ret i64 42 }"),
            &[],
            Vec::new(),
        )
        .unwrap();
        let failure = generation.lookup("khan_61").unwrap_err();
        assert!(
            failure.message.contains("object capture byte allowance"),
            "{failure}"
        );
        assert!(generation.materialized.borrow().is_empty());
        assert!(generation.captured_object().is_err());
        let context = &**generation.object_capture.as_ref().unwrap();
        let mut another =
            unsafe { (api.buffer_create)(b"x".as_ptr().cast(), 1, c"retry".as_ptr()) };
        let returned = unsafe {
            object_transform_callback(
                (context as *const ObjectCaptureContext as *mut ObjectCaptureContext).cast(),
                &mut another,
            )
        };
        assert!(another.is_null());
        assert!(api.consume_error(returned, "test capture").is_err());
        assert_eq!(
            context.failure(),
            Some("ORC object capture byte allowance exhausted")
        );
        assert!(generation.lookup("khan_61").is_err());
        generation.cleanup().unwrap();
        assert_eq!(counts.live.get(), 0);
    }
    #[test]
    fn object_capture_rejects_empty_and_second_objects_without_retaining_borrowed_bytes() {
        let api = Api::load().unwrap();
        for pieces in [vec![&b""[..]], vec![&b"first"[..], &b"second"[..]]] {
            let context = Box::new(ObjectCaptureContext::new(&api));
            for (index, bytes) in pieces.iter().enumerate() {
                let mut buffer = unsafe {
                    (api.buffer_create)(
                        bytes.as_ptr().cast(),
                        bytes.len(),
                        c"capture-test".as_ptr(),
                    )
                };
                let result = unsafe {
                    object_transform_callback(
                        (&*context as *const ObjectCaptureContext as *mut ObjectCaptureContext)
                            .cast(),
                        &mut buffer,
                    )
                };
                if !bytes.is_empty() && index == 0 {
                    assert!(result.is_null());
                    assert!(!buffer.is_null());
                    unsafe {
                        (api.buffer_dispose)(buffer);
                    }
                    assert_eq!(
                        context.state.lock().unwrap().object.as_deref(),
                        Some(*bytes)
                    );
                } else {
                    assert!(!result.is_null());
                    assert!(buffer.is_null());
                    assert!(api.consume_error(result, "test capture").is_err());
                    assert!(context.failure().is_some());
                    assert!(context.state.lock().unwrap().object.is_none());
                }
            }
        }
    }
    #[test]
    fn captured_object_reload_binds_the_current_exact_stable_body_owner() {
        let api = Rc::new(Api::load().unwrap());
        let counts = accounting();
        let stable = Rc::new(
            Generation::create_checked_batch(
                api.clone(),
                counts.clone(),
                &checked_ir("define i64 @khan_61(ptr %ctx) { ret i64 41 }"),
                &[],
                Vec::new(),
            )
            .unwrap(),
        );
        let address = stable.lookup("khan_61").unwrap();
        let bindings = [("khan_61".into(), address)];
        let mut cold = Generation::create_checked_batch(api.clone(), counts.clone(), &checked_ir("declare i64 @khan_61(ptr)\ndefine i64 @khan_62(ptr %ctx) { %x = call i64 @khan_61(ptr %ctx) %y = add i64 %x, 1 ret i64 %y }"), &bindings, vec![stable.clone()]).unwrap();
        cold.lookup("khan_62").unwrap();
        let bytes = cold.captured_object().unwrap();
        cold.cleanup().unwrap();
        // Keep both equivalent definitions alive long enough to establish a
        // different executable address. Reload must link symbols to this new
        // owner, rather than restoring the previous process address.
        let replacement = Rc::new(
            Generation::create_checked_batch(
                api.clone(),
                counts.clone(),
                &checked_ir("define i64 @khan_61(ptr %ctx) { ret i64 41 }"),
                &[],
                Vec::new(),
            )
            .unwrap(),
        );
        let replacement_address = replacement.lookup("khan_61").unwrap();
        assert_ne!(address, replacement_address);
        drop(stable);
        let bindings = [("khan_61".into(), replacement_address)];
        let mut restored = Generation::prepare_checked_batch(
            api,
            counts.clone(),
            &bindings,
            vec![replacement.clone()],
        )
        .unwrap();
        restored.add_cached_object(&bytes).unwrap();
        let call = unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(Handle) -> i64>(
                restored.lookup("khan_62").unwrap() as usize,
            )
        };
        let weak = Rc::downgrade(&replacement);
        drop(replacement);
        assert_eq!(unsafe { call(std::ptr::null_mut()) }, 42);
        assert!(weak.upgrade().is_some());
        restored.cleanup().unwrap();
        assert!(weak.upgrade().is_none());
        assert_eq!(counts.live.get(), 0);
    }
    #[test]
    fn quarantined_engine_keeps_object_transform_userdata_alive() {
        let mut api = Api::load().unwrap();
        CREATE_ERROR.store(
            api.create_string_error as usize,
            std::sync::atomic::Ordering::SeqCst,
        );
        api.tracker_remove = cleanup_error;
        let api = Rc::new(api);
        let counts = accounting();
        let mut generation = Generation::create_checked_batch(
            api.clone(),
            counts.clone(),
            &checked_ir("define i64 @khan_61(ptr %ctx) { ret i64 42 }"),
            &[],
            Vec::new(),
        )
        .unwrap();
        generation.lookup("khan_61").unwrap();
        let context = (&**generation.object_capture.as_ref().unwrap()
            as *const ObjectCaptureContext) as Handle;
        assert!(generation.cleanup().is_err());
        drop(generation);
        let mut buffer =
            unsafe { (api.buffer_create)(b"late".as_ptr().cast(), 4, c"late".as_ptr()) };
        let result = unsafe { object_transform_callback(context, &mut buffer) };
        assert!(buffer.is_null());
        assert!(api.consume_error(result, "late capture test").is_err());
        assert!(
            unsafe { &*context.cast::<ObjectCaptureContext>() }
                .failure()
                .is_some()
        );
        assert_eq!(counts.live.get(), 1);
    }
    #[test]
    fn object_transform_contains_panics_and_rejects_later_callbacks() {
        let api = Api::load().unwrap();
        let context = Box::new(ObjectCaptureContext::new(&api));
        context
            .panic_capture
            .store(true, std::sync::atomic::Ordering::Relaxed);
        for _ in 0..2 {
            let mut buffer =
                unsafe { (api.buffer_create)(b"x".as_ptr().cast(), 1, c"panic-test".as_ptr()) };
            let result = unsafe {
                object_transform_callback(
                    (&*context as *const ObjectCaptureContext as *mut ObjectCaptureContext).cast(),
                    &mut buffer,
                )
            };
            assert!(buffer.is_null());
            assert!(api.consume_error(result, "panic capture test").is_err());
            assert_eq!(
                context.failure(),
                Some("ORC object capture callback panicked")
            );
            assert!(context.state.lock().unwrap().object.is_none());
        }
    }
    #[test]
    fn private_checked_batches_link_and_pin_their_dependency() {
        let api = Rc::new(Api::load().unwrap());
        let counts = accounting();
        let dependency = Rc::new(
            Generation::create_checked_batch(
                api.clone(),
                counts.clone(),
                &checked_ir("define i64 @khan_737461626c65(ptr %ctx) { ret i64 41 }"),
                &[],
                Vec::new(),
            )
            .unwrap(),
        );
        let address = dependency.lookup("khan_737461626c65").unwrap();
        let weak = Rc::downgrade(&dependency);
        let mut caller = Generation::create_checked_batch(
            api, counts.clone(),
            &checked_ir("declare i64 @khan_737461626c65(ptr)\ndefine i64 @khan_63616c6c6572(ptr %ctx) { %x = call i64 @khan_737461626c65(ptr %ctx) %y = add i64 %x, 1 ret i64 %y }"),
            &[("khan_737461626c65".into(), address)],
            vec![dependency.clone(), dependency.clone()],
        ).unwrap();
        assert!(caller.checked_call.is_none());
        assert_eq!(caller.dependencies.len(), 1);
        let call = unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(Handle) -> i64>(
                caller.lookup("khan_63616c6c6572").unwrap() as usize,
            )
        };
        drop(dependency);
        assert_eq!(counts.live.get(), 2);
        assert_eq!(unsafe { call(std::ptr::null_mut()) }, 42);
        caller.cleanup().unwrap();
        assert!(weak.upgrade().is_none());
        assert_eq!(counts.live.get(), 0);
    }
    #[test]
    fn rejected_materialization_cannot_become_a_healthy_dependency() {
        let api = Rc::new(Api::load().unwrap());
        let counts = accounting();
        let dependency = Generation::create_checked_batch(
            api, counts, &checked_ir("declare i64 @missing()\ndefine i64 @khan_61(ptr %ctx) { %x = call i64 @missing() ret i64 %x }"),
            &[], Vec::new(),
        ).unwrap();
        assert!(dependency.lookup("khan_61").is_err());
        assert!(dependency.ensure_healthy().is_err());
    }
    #[test]
    fn private_bindings_reject_invalid_and_unowned_symbols_before_creation() {
        let api = Rc::new(Api::load().unwrap());
        let counts = accounting();
        let dependency = Rc::new(
            Generation::create_checked_batch(
                api.clone(),
                counts.clone(),
                &checked_ir("define i64 @khan_61(ptr %ctx) { ret i64 41 }"),
                &[],
                Vec::new(),
            )
            .unwrap(),
        );
        let address = dependency.lookup("khan_61").unwrap();
        for (bindings, expected) in [
            (vec![("khan_61".into(), 0)], "null"),
            (vec![("khan_61\0".into(), address)], "invalid"),
            (vec![("system".into(), address)], "invalid"),
            (
                vec![("khan_61".into(), address), ("khan_61".into(), address)],
                "duplicate",
            ),
            (
                vec![("khan_61".into(), address + 1)],
                "matching materialized owner",
            ),
        ] {
            let result = Generation::create_checked_batch(
                api.clone(),
                counts.clone(),
                "not LLVM",
                &bindings,
                vec![dependency.clone()],
            );
            assert!(result.err().unwrap().message.contains(expected));
            assert_eq!(counts.live.get(), 1);
        }
        let result = Generation::create_checked_batch(
            api.clone(),
            accounting(),
            "not LLVM",
            &[],
            vec![dependency.clone()],
        );
        assert!(result.err().unwrap().message.contains("another loader"));
        dependency.healthy.set(false);
        let result = Generation::create_checked_batch(
            api,
            counts.clone(),
            "not LLVM",
            &[],
            vec![dependency],
        );
        assert!(result.err().unwrap().message.contains("unhealthy"));
        assert_eq!(counts.live.get(), 0);
    }
    #[test]
    fn private_batch_rejects_dependency_target_layout_mismatch() {
        let api = Rc::new(Api::load().unwrap());
        let counts = accounting();
        let mut dependency = Generation::create_checked_batch(
            api.clone(),
            counts.clone(),
            &checked_ir("define i64 @khan_61(ptr %ctx) { ret i64 41 }"),
            &[],
            Vec::new(),
        )
        .unwrap();
        let address = dependency.lookup("khan_61").unwrap();
        let original_compatibility = dependency.compatibility_bytes();
        dependency.target_identity.push(1);
        assert_ne!(original_compatibility, dependency.compatibility_bytes());
        let dependency = Rc::new(dependency);
        let result = Generation::create_checked_batch(
            api,
            counts.clone(),
            &checked_ir("define i64 @khan_62(ptr %ctx) { ret i64 42 }"),
            &[],
            vec![dependency.clone()],
        );
        assert!(
            result
                .err()
                .unwrap()
                .message
                .contains("target/layout mismatch")
        );
        assert_eq!(counts.live.get(), 1);
        let call = unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(Handle) -> i64>(address as usize)
        };
        assert_eq!(unsafe { call(std::ptr::null_mut()) }, 41);
        dependency.ensure_healthy().unwrap();
        drop(dependency);
        assert_eq!(counts.live.get(), 0);
    }
    #[test]
    fn quarantined_batch_preserves_transitive_dependency_owners() {
        let mut api = Api::load().unwrap();
        let create = required_symbol(api._library.handle, b"LLVMCreateStringError\0").unwrap();
        CREATE_ERROR.store(create as usize, std::sync::atomic::Ordering::SeqCst);
        api.tracker_remove = cleanup_error;
        let api = Rc::new(api);
        let counts = accounting();
        let leaf = Rc::new(
            Generation::create_checked_batch(
                api.clone(),
                counts.clone(),
                &checked_ir("define i64 @khan_61(ptr %ctx) { ret i64 41 }"),
                &[],
                Vec::new(),
            )
            .unwrap(),
        );
        let leaf_address = leaf.lookup("khan_61").unwrap();
        let leaf_weak = Rc::downgrade(&leaf);
        let middle = Rc::new(Generation::create_checked_batch(api.clone(), counts.clone(), &checked_ir("declare i64 @khan_61(ptr)\ndefine i64 @khan_62(ptr %ctx) { %x = call i64 @khan_61(ptr %ctx) ret i64 %x }"), &[("khan_61".into(), leaf_address)], vec![leaf.clone()]).unwrap());
        let middle_address = middle.lookup("khan_62").unwrap();
        let middle_weak = Rc::downgrade(&middle);
        let mut caller = Generation::create_checked_batch(api, counts.clone(), &checked_ir("declare i64 @khan_62(ptr)\ndefine i64 @khan_63(ptr %ctx) { %x = call i64 @khan_62(ptr %ctx) ret i64 %x }"), &[("khan_62".into(), middle_address)], vec![middle.clone()]).unwrap();
        caller.lookup("khan_63").unwrap();
        assert_eq!(caller.dependency_closure_ids().unwrap().len(), 3);
        drop(leaf);
        drop(middle);
        assert!(caller.cleanup().is_err());
        assert!(caller.ensure_healthy().is_err());
        drop(caller);
        assert!(middle_weak.upgrade().is_some());
        assert!(leaf_weak.upgrade().is_some());
        assert_eq!(counts.live.get(), 3);
        assert_eq!(counts.diagnostics.borrow().len(), 1);
    }
    fn accounting() -> Rc<Accounting> {
        Rc::new(Accounting {
            live: Cell::new(0),
            diagnostics: RefCell::new(Vec::new()),
            diagnostic_overflow: Cell::new(false),
            terminal_diagnostics: RefCell::new(Vec::new()),
            terminal_overflow: Cell::new(false),
            quarantined_reporters: RefCell::new(Vec::with_capacity(MAX_GENERATIONS)),
        })
    }
    #[test]
    fn exact_loader_identity_rejects_wrong_version_and_digest() {
        assert!(check_identity(LOCAL_LLVM_SHA256, (23, 1, 7)).is_ok());
        assert!(
            check_identity("wrong", (23, 1, 7))
                .unwrap_err()
                .message
                .contains("SHA-256")
        );
        assert!(
            check_identity(LOCAL_LLVM_SHA256, (23, 1, 8))
                .unwrap_err()
                .message
                .contains("version")
        );
    }
    #[test]
    fn actual_parse_verifier_and_lookup_failures_release_candidate_ownership() {
        let api = Rc::new(Api::load().unwrap());
        let counts = accounting();
        for (ir, symbol, expected) in [
            ("not LLVM IR", "leaf", "parse"),
            (
                "define i64 @leaf(){entry: %x=phi i64 [0,%entry] ret i64 %x}",
                "leaf",
                "verify",
            ),
            (
                "define i64 @leaf(){ret i64 42}",
                "missing",
                "materialize leaf",
            ),
            (
                "declare i64 @system()\ndefine i64 @leaf(){%x=call i64 @system() ret i64 %x}",
                "leaf",
                "materialize leaf",
            ),
        ] {
            let diagnostic = match Generation::create(api.clone(), counts.clone(), ir, symbol) {
                Ok(_) => panic!("accepted invalid {expected} candidate: {ir}"),
                Err(error) => error,
            };
            assert!(diagnostic.message.contains(expected), "{diagnostic}");
            assert_eq!(counts.live.get(), 0);
            if ir.contains("@system") {
                assert!(
                    counts
                        .diagnostics
                        .borrow()
                        .iter()
                        .any(|d| d.message.contains("system"))
                );
            } else {
                assert!(counts.diagnostics.borrow().is_empty());
            }
            counts.diagnostics.borrow_mut().clear();
        }
        let mut leaf = Generation::create(
            api.clone(),
            counts.clone(),
            "define i64 @leaf(){ret i64 42}",
            "leaf",
        )
        .unwrap();
        assert_eq!(unsafe { (leaf.call)() }, 42);
        leaf.cleanup().unwrap();
        assert_eq!(counts.live.get(), 0);
    }
    #[test]
    fn actual_add_module_error_consumes_module_and_preserves_previous_code() {
        let api = Rc::new(Api::load().unwrap());
        let counts = accounting();
        let mut leaf = Generation::create(
            api,
            counts.clone(),
            "define i64 @leaf(){ret i64 42}",
            "leaf",
        )
        .unwrap();
        let diagnostic = leaf.add_ir("define i64 @leaf(){ret i64 7}").unwrap_err();
        assert!(diagnostic.message.contains("add module"));
        assert_eq!(unsafe { (leaf.call)() }, 42);
        leaf.cleanup().unwrap();
        assert_eq!(counts.live.get(), 0);
        assert!(counts.diagnostics.borrow().is_empty());
    }
    #[test]
    fn ambient_process_symbols_have_no_orc_search_generator() {
        let api = Rc::new(Api::load().unwrap());
        let counts = accounting();
        let mut leaf =
            Generation::create(api, counts, "define i64 @leaf(){ret i64 42}", "leaf").unwrap();
        let diagnostic = leaf.lookup("system").unwrap_err();
        assert!(diagnostic.message.contains("system"));
        assert_eq!(unsafe { (leaf.call)() }, 42);
        leaf.cleanup().unwrap();
    }
    #[test]
    fn heap_lookup_userdata_survives_delayed_callback_on_another_thread() {
        let api = Api::load().unwrap();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let context = Box::into_raw(Box::new(LookupContext {
            sender,
            requesting_thread: std::thread::current().id(),
            error_message: api.error_message,
            error_dispose: api.error_dispose,
        })) as usize;
        let (start, started) = std::sync::mpsc::sync_channel(1);
        let thread = std::thread::spawn(move || {
            started.recv().unwrap();
            let mut pair = SymbolPair {
                name: std::ptr::null_mut(),
                symbol: EvaluatedSymbol {
                    address: 42,
                    flags: SymbolFlags {
                        generic: 0,
                        target: 0,
                    },
                },
            };
            unsafe {
                lookup_callback(std::ptr::null_mut(), &mut pair, 1, context as Handle);
            }
        });
        assert!(matches!(
            receiver.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        start.send(()).unwrap();
        let completion = receiver.recv().unwrap();
        assert_eq!(completion.result.unwrap(), 42);
        assert!(!completion.on_requesting_thread);
        thread.join().unwrap();
    }
    #[test]
    fn ffi_lookup_callback_consumes_errors_and_rejects_invalid_results() {
        let api = Api::load().unwrap();
        for (address, count) in [(0, 1), (42, 2)] {
            let (sender, receiver) = std::sync::mpsc::sync_channel(1);
            let context = Box::into_raw(Box::new(LookupContext {
                sender,
                requesting_thread: std::thread::current().id(),
                error_message: api.error_message,
                error_dispose: api.error_dispose,
            }));
            let mut pair = SymbolPair {
                name: std::ptr::null_mut(),
                symbol: EvaluatedSymbol {
                    address,
                    flags: SymbolFlags {
                        generic: 0,
                        target: 0,
                    },
                },
            };
            unsafe {
                lookup_callback(std::ptr::null_mut(), &mut pair, count, context.cast());
            }
            assert!(receiver.recv().unwrap().result.is_err());
        }
    }
    #[test]
    fn disconnected_lookup_receiver_cannot_unwind_across_c() {
        let api = Api::load().unwrap();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        drop(receiver);
        let context = Box::into_raw(Box::new(LookupContext {
            sender,
            requesting_thread: std::thread::current().id(),
            error_message: api.error_message,
            error_dispose: api.error_dispose,
        }));
        unsafe {
            lookup_callback(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
                context.cast(),
            );
        }
    }
    #[test]
    fn actual_pinned_library_rejects_missing_required_api_symbols() {
        let api = Api::load().unwrap();
        assert!(required_symbol(api._library.handle, b"LLVMGetVersion\0").is_ok());
        let diagnostic =
            required_symbol(api._library.handle, b"__khan_missing_llvm_api\0").unwrap_err();
        assert!(diagnostic.message.contains("missing pinned LLVM symbol"));
    }
    #[test]
    fn failed_stderr_reporting_cannot_leave_a_callable_after_cleanup_failure() {
        let full = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "jit::tests::cleanup_failures_quarantine_code_library_and_sticky_quota",
                "--nocapture",
            ])
            .stderr(full)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }
    static RELEASE_LOOKUP_NAME: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);
    unsafe extern "C" fn off_thread_lookup(
        _session: Handle,
        _kind: i32,
        _search: *mut SearchElement,
        _search_count: usize,
        symbols: *mut LookupElement,
        symbol_count: usize,
        callback: LookupCallback,
        context: Handle,
    ) {
        // Mock consumes the real interned name reference just as the C API does.
        if symbol_count == 1 && !symbols.is_null() {
            let address = RELEASE_LOOKUP_NAME.load(std::sync::atomic::Ordering::SeqCst);
            let release =
                unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(Handle)>(address) };
            unsafe {
                release((*symbols).name);
            }
        }
        let context = context as usize;
        let task = std::thread::Builder::new().spawn(move || {
            let mut pair = SymbolPair {
                name: std::ptr::null_mut(),
                symbol: EvaluatedSymbol {
                    address: 42,
                    flags: SymbolFlags {
                        generic: 0,
                        target: 0,
                    },
                },
            };
            unsafe {
                callback(std::ptr::null_mut(), &mut pair, 1, context as Handle);
            }
        });
        if task.is_err() {
            unsafe {
                callback(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                    context as Handle,
                );
            }
        }
    }
    #[test]
    fn off_thread_materialization_never_publishes_an_address_or_disposes_live_task_engine() {
        let mut api = Api::load().unwrap();
        let release = required_symbol(
            api._library.handle,
            b"LLVMOrcReleaseSymbolStringPoolEntry\0",
        )
        .unwrap();
        RELEASE_LOOKUP_NAME.store(release as usize, std::sync::atomic::Ordering::SeqCst);
        api.lookup_session = off_thread_lookup;
        let counts = accounting();
        let diagnostic = match Generation::create(
            Rc::new(api),
            counts.clone(),
            "define i64 @leaf(){ret i64 42}",
            "leaf",
        ) {
            Ok(_) => panic!("admitted unsupported async engine"),
            Err(error) => error,
        };
        assert!(diagnostic.message.contains("off-thread"));
        assert_eq!(counts.live.get(), 1);
        assert_eq!(counts.diagnostics.borrow().len(), 1);
    }
    static DISPOSE_FOR_REPORTER_TEST: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);
    static REPORTER_FOR_TEST: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);
    unsafe extern "C" fn dispose_with_reported_error(jit: Handle) -> ErrorRef {
        let create = unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(*const c_char) -> ErrorRef>(
                CREATE_ERROR.load(std::sync::atomic::Ordering::SeqCst),
            )
        };
        unsafe {
            session_error_callback(
                REPORTER_FOR_TEST.load(std::sync::atomic::Ordering::SeqCst) as Handle,
                create(c"modeled endSession reporter failure".as_ptr()),
            );
        }
        let dispose = unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(Handle) -> ErrorRef>(
                DISPOSE_FOR_REPORTER_TEST.load(std::sync::atomic::Ordering::SeqCst),
            )
        };
        // Models the pinned API's successful return plus error-reporter channel.
        // This is not evidence of a naturally occurring endSession failure.
        unsafe { dispose(jit) }
    }
    #[test]
    fn successful_dispose_return_cannot_hide_execution_session_reporter_failure() {
        let mut api = Api::load().unwrap();
        let create = required_symbol(api._library.handle, b"LLVMCreateStringError\0").unwrap();
        CREATE_ERROR.store(create as usize, std::sync::atomic::Ordering::SeqCst);
        DISPOSE_FOR_REPORTER_TEST.store(api.dispose as usize, std::sync::atomic::Ordering::SeqCst);
        api.dispose = dispose_with_reported_error;
        let counts = accounting();
        let generation = Generation::create(
            Rc::new(api),
            counts.clone(),
            "define i64 @leaf(){ret i64 42}",
            "leaf",
        )
        .unwrap();
        REPORTER_FOR_TEST.store(
            (&**generation.reporter.as_ref().unwrap() as *const ReporterContext) as usize,
            std::sync::atomic::Ordering::SeqCst,
        );
        let mut handle = PureI64Leaf {
            generation: Some(Rc::new(generation)),
        };
        assert_eq!(handle.call().unwrap(), 42);
        assert!(
            handle
                .close()
                .unwrap_err()
                .message
                .contains("modeled endSession reporter failure")
        );
        assert!(handle.call().is_err());
        assert_eq!(counts.live.get(), 1);
        assert_eq!(counts.diagnostics.borrow().len(), 1);
    }
    #[test]
    fn session_reporter_and_pending_driver_diagnostics_remain_bounded() {
        let api = Api::load().unwrap();
        let create = required_symbol(api._library.handle, b"LLVMCreateStringError\0").unwrap();
        let create = unsafe {
            std::mem::transmute::<Handle, unsafe extern "C" fn(*const c_char) -> ErrorRef>(create)
        };
        let mut context = Box::new(ReporterContext {
            state: std::sync::Arc::new(std::sync::Mutex::new(ReporterState {
                diagnostics: Vec::with_capacity(MAX_SESSION_DIAGNOSTICS),
                omitted: false,
            })),
            error_message: api.error_message,
            error_dispose: api.error_dispose,
            error_consume: api.error_consume,
        });
        for _ in 0..32 {
            unsafe {
                session_error_callback(
                    (&mut *context as *mut ReporterContext).cast(),
                    create(c"bounded native reporter test".as_ptr()),
                );
            }
        }
        let state = context.state.lock().unwrap();
        assert_eq!(state.diagnostics.len(), MAX_SESSION_DIAGNOSTICS);
        assert!(state.omitted);
        drop(state);
        let counts = accounting();
        for _ in 0..100 {
            counts.record(error("bounded driver test"));
        }
        assert_eq!(counts.diagnostics.borrow().len(), MAX_PENDING_DIAGNOSTICS);
        assert_eq!(
            counts
                .diagnostics
                .borrow()
                .iter()
                .filter(|d| d.message.contains("further errors omitted"))
                .count(),
            1
        );
    }
    #[test]
    fn quarantined_reporter_userdata_and_late_errors_remain_observable() {
        let mut api = Api::load().unwrap();
        let create = required_symbol(api._library.handle, b"LLVMCreateStringError\0").unwrap();
        CREATE_ERROR.store(create as usize, std::sync::atomic::Ordering::SeqCst);
        let create = unsafe {
            std::mem::transmute::<Handle, unsafe extern "C" fn(*const c_char) -> ErrorRef>(create)
        };
        api.tracker_remove = cleanup_error;
        let jit = LeafJit {
            api: Rc::new(api),
            accounting: accounting(),
        };
        let checked = crate::compile("fn answer()->i64{42}").unwrap();
        let mut leaf = jit.compile_pure_i64_leaf(&checked, "answer").unwrap();
        let context = (&**leaf.generation.as_ref().unwrap().reporter.as_ref().unwrap()
            as *const ReporterContext) as Handle;
        assert!(leaf.close().is_err());
        assert!(leaf.call().is_err());
        assert_eq!(jit.take_cleanup_diagnostics().len(), 1);
        unsafe {
            session_error_callback(context, create(c"late quarantined session error".as_ptr()));
        }
        let diagnostics = jit.take_cleanup_diagnostics();
        assert_eq!(diagnostics.len(), 1);
        assert!(
            diagnostics[0]
                .message
                .contains("late quarantined session error")
        );
        assert!(jit.take_cleanup_diagnostics().is_empty());
        assert_eq!(jit.live_generations(), 1);
    }
    static CREATE_ERROR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    unsafe extern "C" fn cleanup_error(_: Handle) -> ErrorRef {
        let address = CREATE_ERROR.load(std::sync::atomic::Ordering::SeqCst);
        let create = unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(*const c_char) -> ErrorRef>(address)
        };
        unsafe { create(c"injected cleanup failure".as_ptr()) }
    }
    #[test]
    fn cleanup_failures_quarantine_code_library_and_sticky_quota() {
        for fail_remove in [true, false] {
            let mut api = Api::load().unwrap();
            let create =
                unsafe { libc::dlsym(api._library.handle, c"LLVMCreateStringError".as_ptr()) };
            assert!(!create.is_null());
            CREATE_ERROR.store(create as usize, std::sync::atomic::Ordering::SeqCst);
            if fail_remove {
                api.tracker_remove = cleanup_error;
            } else {
                api.dispose = cleanup_error;
            }
            let counts = accounting();
            let generation = Generation::create(
                Rc::new(api),
                counts.clone(),
                "define i64 @leaf(){ret i64 42}",
                "leaf",
            )
            .unwrap();
            let mut handle = PureI64Leaf {
                generation: Some(Rc::new(generation)),
            };
            assert_eq!(handle.call().unwrap(), 42);
            let diagnostic = handle.close().unwrap_err();
            assert!(diagnostic.message.contains("injected cleanup failure"));
            assert!(handle.call().is_err());
            assert_eq!(counts.live.get(), 1);
            assert_eq!(counts.diagnostics.borrow().len(), 1);
            drop(handle);
            assert_eq!(counts.diagnostics.borrow().len(), 1);
        }
    }
}
