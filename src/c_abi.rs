//! Explicit, experimental C boundary over verified KIR: fixed scalars, Copy
//! records of those scalars, and `Buffer<i64>` as copied pointer/length pairs.
//! Exports and imports share one layout and calling-convention model; owning
//! aggregates and every other resource stay internal.
use crate::{
    ast::{InterfaceSort, ParameterMode, Type},
    check::{CheckedProgram, LanguageProfile},
    kir::{ForeignPrototype, VerifiedProgram},
    native,
    source::{Diagnostic, Span},
    type_context::{TypeContext, TypeDefinition},
};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const MAX_EXPORTS: usize = 128;
const MAX_ARGUMENTS: usize = 64;
const MAX_RESULTS: usize = 16;
const MAX_SYMBOL_BYTES: usize = 128;
const MAX_IR_BYTES: usize = 64 * 1024 * 1024;
const MAX_AGGREGATE_BYTES: usize = 1024 * 1024;
const MAX_AGGREGATE_DEPTH: usize = 64;
/// Prefix of every generated aggregate type; export symbols may not use it.
const AGGREGATE_PREFIX: &str = "khan_c_";
/// System V x86-64 argument registers: rdi, rsi, rdx, rcx, r8, r9 and xmm0-7.
const INT_REGISTERS: usize = 6;
const SSE_REGISTERS: usize = 8;
/// Identity and version of the boundary contract recorded in every manifest
/// and header. A consumer built against one version must reject another.
pub const CONTRACT_ID: &str = "khan-c-copy-aggregates-arrays-0";
pub const CONTRACT_VERSION: u32 = 1;
const MANIFEST_FORMAT: &str = "khan-c-abi-manifest";
const MANIFEST_FORMAT_VERSION: u32 = 1;
/// Runtime failure codes raised by the wrappers: a null input array with a
/// nonzero length, and an output array whose capacity is too small.
const FAIL_NULL_ARRAY: i32 = 108;
const FAIL_ARRAY_CAPACITY: i32 = 109;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Export {
    pub function: String,
    pub symbol: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scalar {
    I32,
    I64,
    F32,
    F64,
    Bool32,
}
impl Scalar {
    fn from_type(ty: Type) -> Result<Self, Diagnostic> {
        Ok(match ty {
            Type::I32 => Self::I32,
            Type::I64 => Self::I64,
            Type::F32 => Self::F32,
            Type::F64 => Self::F64,
            Type::Bool => Self::Bool32,
            Type::BufferI64 | Type::Defined(_) => {
                return Err(fail(
                    "C003",
                    "resources and nominal data cannot cross this scalar C boundary",
                ));
            }
        })
    }
    pub fn c_name(self) -> &'static str {
        match self {
            Self::I32 => "int32_t",
            Self::I64 => "int64_t",
            Self::F32 => "float",
            Self::F64 => "double",
            Self::Bool32 => "uint32_t",
        }
    }
    fn llvm(self) -> &'static str {
        match self {
            Self::I32 | Self::Bool32 => "i32",
            Self::I64 => "i64",
            Self::F32 => "float",
            Self::F64 => "double",
        }
    }
    fn source_llvm(self) -> &'static str {
        if self == Self::Bool32 {
            "i1"
        } else {
            self.llvm()
        }
    }
    /// Size and alignment in bytes under the fixed-width C representation.
    fn layout(self) -> (usize, usize) {
        match self {
            Self::I32 | Self::F32 | Self::Bool32 => (4, 4),
            Self::I64 | Self::F64 => (8, 8),
        }
    }
    fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }
}

/// How a `Buffer<i64>` crosses as a pointer/length pair. Khan never aliases
/// foreign memory: an input is copied into a fresh Khan buffer for the call, and
/// an output is copied into caller storage before the Khan buffer is released.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Array {
    /// An `in` parameter: the callee only reads its private copy.
    Borrowed,
    /// A `take` parameter or a result: Khan owns the private copy.
    Owned,
}

/// One value crossing the C boundary: a scalar, an index into the artifact's
/// aggregate table, or a `Buffer<i64>` pointer/length pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
    Scalar(Scalar),
    Record(usize),
    Array(Array),
}
impl Value {
    /// C element or member type; for arrays the element type `int64_t`.
    fn c_name(self, aggregates: &[Aggregate]) -> &str {
        match self {
            Self::Scalar(scalar) => scalar.c_name(),
            Self::Record(index) => &aggregates[index].name,
            Self::Array(_) => "int64_t",
        }
    }
    /// Only scalars and records are members or by-value operands.
    fn layout(self, aggregates: &[Aggregate]) -> (usize, usize) {
        match self {
            Self::Scalar(scalar) => scalar.layout(),
            Self::Record(index) => (aggregates[index].size, aggregates[index].align),
            Self::Array(_) => unreachable!("arrays are never record members"),
        }
    }
    fn is_array(self) -> bool {
        matches!(self, Self::Array(_))
    }
}

/// A Copy record with the C layout the generated header asserts. Padding bytes
/// carry no value and are never read by the wrappers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Aggregate {
    /// Generated C typedef and struct tag.
    pub name: String,
    pub size: usize,
    pub align: usize,
    pub fields: Vec<AggregateField>,
    internal: String,
    /// LLVM literal struct with exactly the C member types.
    wire: String,
    fingerprint: u64,
}
impl Aggregate {
    fn memory_align(&self) -> usize {
        self.align.max(8)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AggregateField {
    /// Source field name.
    pub name: String,
    /// C member name.
    pub c_name: String,
    pub offset: usize,
    pub value: Value,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interface {
    pub function: String,
    pub symbol: String,
    pub inputs: Vec<Value>,
    pub outputs: Vec<Value>,
}

/// Generated together from one validated export selection; no write or link
/// side effects. Strings are immutable views, not signatures or release approval.
#[derive(Clone, Debug)]
pub struct Artifact {
    header: String,
    llvm: String,
    interfaces: Vec<Interface>,
    imports: Vec<Interface>,
    aggregates: Vec<Aggregate>,
    manifest: String,
}
impl Artifact {
    pub fn header(&self) -> &str {
        &self.header
    }
    pub fn llvm_ir(&self) -> &str {
        &self.llvm
    }
    pub fn interfaces(&self) -> &[Interface] {
        &self.interfaces
    }
    /// Unsafe C imports the linked program must define, sorted by symbol.
    pub fn imports(&self) -> &[Interface] {
        &self.imports
    }
    /// Aggregates reachable from the selected signatures and imports,
    /// dependencies first.
    pub fn aggregates(&self) -> &[Aggregate] {
        &self.aggregates
    }
    /// Versioned ABI manifest: contract, layouts, export and import interfaces
    /// and a digest. Deterministic for a given selection.
    pub fn manifest(&self) -> &str {
        &self.manifest
    }
}
fn fail(code: &'static str, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(code, message, Span::default())
}
fn foreign_fail(diagnostic: Diagnostic) -> Diagnostic {
    Diagnostic::new("F001", diagnostic.message, Span::default())
}
fn context_fail(error: crate::type_context::TypeContextError) -> Diagnostic {
    fail("C003", error.to_string())
}

pub(crate) fn legal_symbol(name: &str) -> bool {
    let mut bytes = name.bytes();
    if name.len() > MAX_SYMBOL_BYTES
        || !bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        || name.contains("__")
    {
        return false;
    }
    // C11 and C++ keyword superset; leading underscores are excluded above.
    const KEYWORDS: &str = "alignas alignof and and_eq asm atomic_cancel atomic_commit atomic_noexcept auto bitand bitor bool break case catch char char8_t char16_t char32_t class compl concept const consteval constexpr constinit const_cast continue co_await co_return co_yield decltype default delete do double dynamic_cast else enum explicit export extern false float for friend goto if inline int long module mutable namespace new noexcept not not_eq nullptr operator or or_eq private protected public register reinterpret_cast requires restrict return short signed sizeof static static_assert static_cast struct switch synchronized template this thread_local throw true try typedef typeid typename union unsigned using virtual void volatile wchar_t while xor xor_eq import";
    if KEYWORDS
        .split_ascii_whitespace()
        .any(|keyword| keyword == name)
    {
        return false;
    }
    // Names introduced by the generated standard headers share C's ordinary
    // identifier/macro namespace with these function declarations.
    const HEADER_PREFIXES: &[&str] = &[
        "INT",
        "UINT",
        "CHAR_",
        "SCHAR_",
        "UCHAR_",
        "SHRT_",
        "USHRT_",
        "LONG_",
        "ULONG_",
        "LLONG_",
        "ULLONG_",
        "FLT_",
        "DBL_",
        "LDBL_",
        "PTRDIFF_",
        "SIZE_",
        "WCHAR_",
        "WINT_",
        "SIG_ATOMIC_",
        "MB_LEN_",
        "DECIMAL_",
        "BOOL_",
        "BITINT_",
    ];
    if ((name.starts_with("int") || name.starts_with("uint")) && name.ends_with("_t"))
        || HEADER_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
    {
        return false;
    }
    // Do not allow wrappers to replace known runtime/allocator/process symbols.
    const RESERVED: &[&str] = &[
        "main",
        "malloc",
        "calloc",
        "realloc",
        "free",
        "aligned_alloc",
        "memcpy",
        "memmove",
        "memset",
        "memcmp",
        "printf",
        "fprintf",
        "puts",
        "putchar",
        "read",
        "write",
        "exit",
        "abort",
        "atexit",
        "khan_fail",
    ];
    !RESERVED.contains(&name)
        && !name.starts_with("khan_print_")
        && !name.starts_with("khan_buffer_")
        && !name.starts_with(AGGREGATE_PREFIX)
}

/// Imports admit fixed scalars and nominal Copy-record sorts. The checked
/// type context is not available to every caller, so the Copy requirement and
/// the C layout are enforced when headers and native code are generated.
pub(crate) fn validate_foreign_interface(
    symbol: &str,
    inputs: &[InterfaceSort],
    outputs: &[InterfaceSort],
) -> Result<(), Diagnostic> {
    for sort in inputs.iter().chain(outputs) {
        native::data_sort(*sort)?;
    }
    if !legal_symbol(symbol) {
        return Err(fail("F001", "invalid or reserved C import symbol"));
    }
    if inputs.len() > MAX_ARGUMENTS || outputs.len() > MAX_RESULTS {
        return Err(fail("F001", "C import interface budget exceeded"));
    }
    if inputs.iter().chain(outputs).any(
        |sort| !matches!(sort, InterfaceSort::Data(ty) if ty.is_scalar() || matches!(ty, Type::Defined(_))),
    ) {
        return Err(fail(
            "F001",
            "C imports accept scalar types and Copy records only",
        ));
    }
    Ok(())
}

pub fn generate(program: &CheckedProgram, exports: &[Export]) -> Result<Artifact, Diagnostic> {
    native::reject_cpu_checked(program)?;
    generate_verified(&crate::kir::lower(program)?, exports)
}

/// Only the plain data profile is admitted, and only when every record in the
/// program is Copy: owning records use a different native storage contract that
/// this boundary does not expose.
fn admit_program(program: &VerifiedProgram) -> Result<(), Diagnostic> {
    let profile = program.program().profile;
    if profile.is_data() && profile != LanguageProfile::DataTypesExperiment0 {
        return Err(fail(
            "C003",
            "C emission does not yet admit this nominal data profile",
        ));
    }
    let context = program.type_context();
    for index in 0..context.len() {
        let ty = context.ground_type(index).map_err(context_fail)?;
        match context.definition_of(ty).map_err(context_fail)? {
            TypeDefinition::Primitive(_) => {}
            TypeDefinition::Record { .. } => {
                if !context.capabilities_of(ty).map_err(context_fail)?.copy {
                    return Err(fail(
                        "C003",
                        "owning or resource records cannot cross the C boundary; only Copy records are admitted",
                    ));
                }
            }
            _ => {
                return Err(fail(
                    "C003",
                    "C emission admits scalar and Copy record descriptors only",
                ));
            }
        }
    }
    Ok(())
}

fn type_names(context: &TypeContext) -> Result<BTreeMap<Type, String>, Diagnostic> {
    let has_records = (0..context.len()).any(|index| {
        context
            .ground_type(index)
            .is_ok_and(|ty| matches!(ty, Type::Defined(_)))
    });
    if has_records {
        native::plain_type_names(context)
    } else {
        Ok(BTreeMap::new())
    }
}

/// Exports with the default x86-64 code: no CPU variants, no dispatch.
pub fn generate_verified(
    program: &VerifiedProgram,
    exports: &[Export],
) -> Result<Artifact, Diagnostic> {
    generate_with_cpu(program, exports, None)
}

/// Exports whose Khan code is compiled per the explicit `plan` (baseline level,
/// opt-in variants and load-time dispatch); the plan is recorded in the manifest
/// under `cpu`. The wrappers and the C ABI are unchanged.
pub fn generate_for_cpu(
    program: &CheckedProgram,
    exports: &[Export],
    plan: &crate::cpu_target::CpuPlan,
) -> Result<Artifact, Diagnostic> {
    native::reject_cpu_checked(program)?;
    generate_with_cpu(&crate::kir::lower(program)?, exports, Some(plan))
}

fn generate_with_cpu(
    program: &VerifiedProgram,
    exports: &[Export],
    cpu: Option<&crate::cpu_target::CpuPlan>,
) -> Result<Artifact, Diagnostic> {
    native::reject_cpu_verified(program)?;
    admit_program(program)?;
    let imports = crate::kir::foreign_prototypes(program);
    if exports.is_empty() {
        return Err(fail(
            "C001",
            "C emission requires at least one explicit function export",
        ));
    }
    if exports.len() > MAX_EXPORTS {
        return Err(fail("C004", "C export count budget exceeded"));
    }
    let internal_symbols: BTreeSet<_> = program
        .program()
        .functions
        .iter()
        .map(|f| native::symbol(&f.name).trim_start_matches('@').to_owned())
        .collect();
    let mut used = BTreeSet::new();
    let mut selected = Vec::new();
    for export in exports {
        if program.program().profile.is_experimental() && !program.export_eligible(&export.function)
        {
            return Err(fail(
                "F006",
                "experimental exports require declared stack and effect interfaces",
            ));
        }
        if imports.contains_key(&export.symbol) {
            return Err(fail("C002", "C export symbol collides with a C import"));
        }
        if !legal_symbol(&export.symbol) || internal_symbols.contains(&export.symbol) {
            return Err(fail(
                "C002",
                format!(
                    "invalid, reserved or colliding C export symbol: {}",
                    export.symbol
                ),
            ));
        }
        if !used.insert(export.symbol.clone()) {
            return Err(fail(
                "C001",
                format!("duplicate C export symbol: {}", export.symbol),
            ));
        }
        let function = program
            .program()
            .functions
            .iter()
            .find(|f| f.name == export.function)
            .ok_or_else(|| {
                fail(
                    "C001",
                    format!("unknown source function: {}", export.function),
                )
            })?;
        if function.inputs.len() > MAX_ARGUMENTS || function.outputs.len() > MAX_RESULTS {
            return Err(fail("C004", "C interface argument/result budget exceeded"));
        }
        selected.push((export, function));
    }
    // Sorting first makes the aggregate table independent of selection order.
    selected.sort_by(|a, b| a.0.symbol.cmp(&b.0.symbol));
    let context = program.type_context();
    let names = type_names(context)?;
    let mut registry = Registry::new(context, &names);
    let mut interfaces = Vec::new();
    for (export, function) in selected {
        let mut inputs = Vec::new();
        for (sort, mode) in function.inputs.iter().zip(&function.input_modes) {
            let array = match mode {
                ParameterMode::InOut if matches!(sort, InterfaceSort::Data(Type::BufferI64)) => {
                    return Err(fail(
                        "C003",
                        "mutable foreign array borrows are not implemented; use an in or take buffer",
                    ));
                }
                ParameterMode::Take => Array::Owned,
                _ => Array::Borrowed,
            };
            inputs.push(registry.value(*sort, 0, Some(array))?);
        }
        let outputs = function
            .outputs
            .iter()
            .map(|sort| registry.value(*sort, 0, Some(Array::Owned)))
            .collect::<Result<Vec<_>, _>>()?;
        interfaces.push(Interface {
            function: export.function.clone(),
            symbol: export.symbol.clone(),
            inputs,
            outputs,
        });
    }
    let import_interfaces = registry.imports(&imports)?;
    let aggregates = registry.aggregates;
    let mut llvm = native::emit_library_llvm(program)?;
    if llvm.len() > MAX_IR_BYTES {
        return Err(fail("C004", "C wrapper LLVM artifact budget exceeded"));
    }
    let uses_arrays = interfaces
        .iter()
        .flat_map(|i| i.inputs.iter().chain(&i.outputs))
        .any(|v| v.is_array());
    if uses_arrays && !llvm.contains("declare i64 @khan_buffer_new(") {
        llvm.push_str("\ndeclare i64 @khan_buffer_new(i64)\ndeclare i64 @khan_buffer_len(i64)\ndeclare i64 @khan_buffer_get(i64, i64)\ndeclare void @khan_buffer_set(i64, i64, i64)\ndeclare void @khan_buffer_drop(i64, i8 zeroext)\n");
    }
    // The header contains only repeatable declarations/assertions, so including
    // multiple generated headers needs no collision-prone shared guard macro.
    let mut header = header_prologue();
    header.push_str(&contract_header(&aggregates, uses_arrays));
    header.push_str(EXTERN_OPEN);
    header.push_str("/* Khan exports: bool results are 0/1; failures terminate the process.\n * Multiple outputs require distinct valid aligned writable typed storage.\n * Null output pointers fail before the Khan function executes.\n * Copy records cross by value under the System V x86-64 C ABI.\n * Array inputs are copied for the call and never retained; array outputs are\n * copied into caller storage of the stated capacity (R109 if too small). */\n");
    for interface in &interfaces {
        header.push_str(&symbol_macro(
            "KHAN_C_SYMBOL",
            &aggregates,
            interface,
            false,
        ));
        header.push_str(&declaration(&aggregates, interface));
        header.push('\n');
        llvm.push_str(&wrapper(&aggregates, interface, !imports.is_empty()));
        if llvm.len() > MAX_IR_BYTES {
            return Err(fail("C004", "C wrapper LLVM artifact budget exceeded"));
        }
    }
    let cpu_manifest = match cpu {
        Some(plan) => {
            let applied = crate::cpu_target::apply(&llvm, plan)?;
            llvm = applied.ir;
            Some(serde_json::from_str::<Json>(&applied.manifest).expect("generated JSON"))
        }
        None => None,
    };
    header.push_str(EXTERN_CLOSE);
    header.push_str(&imports_declarations(&aggregates, &import_interfaces));
    let manifest = manifest(
        &aggregates,
        &interfaces,
        &import_interfaces,
        uses_arrays,
        cpu_manifest,
    );
    Ok(Artifact {
        header,
        llvm,
        interfaces,
        imports: import_interfaces,
        aggregates,
        manifest,
    })
}

/// Builds the aggregate table for the selected signatures. Children are
/// interned before parents so the header can define them in order.
struct Registry<'a> {
    context: &'a TypeContext,
    names: &'a BTreeMap<Type, String>,
    aggregates: Vec<Aggregate>,
    index: BTreeMap<Type, usize>,
    claimed: BTreeMap<String, Type>,
}
impl<'a> Registry<'a> {
    fn new(context: &'a TypeContext, names: &'a BTreeMap<Type, String>) -> Self {
        Self {
            context,
            names,
            aggregates: Vec::new(),
            index: BTreeMap::new(),
            claimed: BTreeMap::new(),
        }
    }

    /// `array` is the pointer/length mode this site admits for `Buffer<i64>`;
    /// `None` rejects buffers (record members and imports).
    fn value(
        &mut self,
        sort: InterfaceSort,
        depth: usize,
        array: Option<Array>,
    ) -> Result<Value, Diagnostic> {
        match native::data_sort(sort)? {
            ty @ Type::Defined(_) => Ok(Value::Record(self.record(ty, depth)?)),
            Type::BufferI64 => array.map(Value::Array).ok_or_else(|| {
                fail(
                    "C003",
                    "resources and nominal data cannot cross this scalar C boundary",
                )
            }),
            ty => Ok(Value::Scalar(Scalar::from_type(ty)?)),
        }
    }

    /// Interfaces of the imports the program actually calls, in symbol order.
    fn imports(
        &mut self,
        prototypes: &BTreeMap<String, ForeignPrototype>,
    ) -> Result<Vec<Interface>, Diagnostic> {
        let mut interfaces = Vec::new();
        for (symbol, prototype) in prototypes {
            let mut values = |types: &[Type]| {
                types
                    .iter()
                    .map(|ty| {
                        self.value(InterfaceSort::Data(*ty), 0, None)
                            .map_err(foreign_fail)
                    })
                    .collect::<Result<Vec<_>, _>>()
            };
            let inputs = values(&prototype.inputs)?;
            let outputs = values(&prototype.outputs)?;
            interfaces.push(Interface {
                function: symbol.clone(),
                symbol: symbol.clone(),
                inputs,
                outputs,
            });
        }
        Ok(interfaces)
    }

    fn record(&mut self, ty: Type, depth: usize) -> Result<usize, Diagnostic> {
        if let Some(index) = self.index.get(&ty) {
            return Ok(*index);
        }
        if depth > MAX_AGGREGATE_DEPTH {
            return Err(fail("C004", "C aggregate nesting budget exceeded"));
        }
        let context = self.context;
        let TypeDefinition::Record { fields, .. } =
            context.definition_of(ty).map_err(context_fail)?
        else {
            return Err(fail("C003", "only Copy records can cross as C aggregates"));
        };
        if !context.capabilities_of(ty).map_err(context_fail)?.copy {
            return Err(fail(
                "C003",
                "owning or resource records cannot cross the C boundary; only Copy records are admitted",
            ));
        }
        if fields.is_empty() {
            return Err(fail(
                "C003",
                "records without fields have no portable C layout",
            ));
        }
        let mut members = Vec::new();
        let mut offset = 0usize;
        let mut align = 1usize;
        for field in fields {
            let c_name = format!("k_{}", field.name);
            if !c_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || c_name.contains("__")
            {
                return Err(fail(
                    "C003",
                    format!("record field name has no C member spelling: {}", field.name),
                ));
            }
            let field_type = self.context.ground_type(field.ty).map_err(context_fail)?;
            let value = self.value(InterfaceSort::Data(field_type), depth + 1, None)?;
            let (field_size, field_align) = value.layout(&self.aggregates);
            offset = offset
                .checked_next_multiple_of(field_align)
                .ok_or_else(|| fail("C004", "C aggregate size budget exceeded"))?;
            members.push(AggregateField {
                name: field.name.clone(),
                c_name,
                offset,
                value,
            });
            offset = offset
                .checked_add(field_size)
                .filter(|bytes| *bytes <= MAX_AGGREGATE_BYTES)
                .ok_or_else(|| fail("C004", "C aggregate size budget exceeded"))?;
            align = align.max(field_align);
        }
        let size = offset
            .checked_next_multiple_of(align)
            .filter(|bytes| *bytes <= MAX_AGGREGATE_BYTES)
            .ok_or_else(|| fail("C004", "C aggregate size budget exceeded"))?;
        let name = format!("{AGGREGATE_PREFIX}{}", self.mangle(ty, 0)?);
        if name.len() > MAX_SYMBOL_BYTES {
            return Err(fail("C004", "C aggregate name budget exceeded"));
        }
        if self
            .claimed
            .insert(name.clone(), ty)
            .is_some_and(|other| other != ty)
        {
            return Err(fail(
                "C003",
                format!("distinct records share the C aggregate name {name}"),
            ));
        }
        let wire = format!(
            "{{ {} }}",
            members
                .iter()
                .map(|field| match field.value {
                    Value::Scalar(scalar) => scalar.llvm().to_owned(),
                    Value::Record(child) => self.aggregates[child].wire.clone(),
                    Value::Array(_) => unreachable!("arrays are never record members"),
                })
                .collect::<Vec<_>>()
                .join(", ")
        );
        let mut aggregate = Aggregate {
            name,
            size,
            align,
            fields: members,
            internal: self
                .names
                .get(&ty)
                .cloned()
                .ok_or_else(|| fail("C003", "record has no native LLVM spelling"))?,
            wire,
            fingerprint: 0,
        };
        aggregate.fingerprint = fingerprint(&self.aggregates, &aggregate);
        self.aggregates.push(aggregate);
        self.index.insert(ty, self.aggregates.len() - 1);
        Ok(self.aggregates.len() - 1)
    }

    /// Declaration plus instantiation arguments, restricted to C identifier text.
    fn mangle(&self, ty: Type, depth: usize) -> Result<String, Diagnostic> {
        if depth > MAX_AGGREGATE_DEPTH {
            return Err(fail("C004", "C aggregate nesting budget exceeded"));
        }
        match self.context.definition_of(ty).map_err(context_fail)? {
            TypeDefinition::Primitive(primitive) => Ok(primitive.to_string()),
            TypeDefinition::Record { identity, .. } => {
                let mut name = String::new();
                for ch in identity.declaration.chars() {
                    if ch.is_ascii_alphanumeric() {
                        name.push(ch);
                    } else if !name.ends_with('_') {
                        name.push('_');
                    }
                }
                let mut name = name.trim_matches('_').to_owned();
                if name.is_empty() {
                    name.push('T');
                }
                for argument in &identity.arguments {
                    let argument = self.context.ground_type(*argument).map_err(context_fail)?;
                    name.push('_');
                    name.push_str(&self.mangle(argument, depth + 1)?);
                }
                Ok(name)
            }
            _ => Err(fail("C003", "only Copy records can cross as C aggregates")),
        }
    }
}

fn fingerprint(aggregates: &[Aggregate], aggregate: &Aggregate) -> u64 {
    let mut text = format!("{}|{}|{}", aggregate.name, aggregate.size, aggregate.align);
    for field in &aggregate.fields {
        text.push_str(&format!(
            "|{}:{}:{}",
            field.c_name,
            field.offset,
            field.value.c_name(aggregates)
        ));
    }
    digest64(&text)
}
fn digest64(text: &str) -> u64 {
    let digest = Sha256::digest(text.as_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    u64::from_be_bytes(bytes)
}

/// Token of one value in an interface description; records carry their layout
/// fingerprint so a layout change changes every interface that mentions them.
fn kind_token(aggregates: &[Aggregate], value: Value, output: bool) -> String {
    match value {
        Value::Scalar(scalar) => scalar.c_name().to_owned(),
        Value::Record(index) => format!(
            "{}#{:016x}",
            aggregates[index].name, aggregates[index].fingerprint
        ),
        Value::Array(array) => format!(
            "array:{}:int64_t",
            match (array, output) {
                (Array::Borrowed, _) => "borrowed",
                (Array::Owned, false) => "take",
                (Array::Owned, true) => "out",
            }
        ),
    }
}
fn interface_fingerprint(aggregates: &[Aggregate], interface: &Interface, import: bool) -> u64 {
    let tokens = |values: &[Value], output: bool| {
        values
            .iter()
            .map(|value| kind_token(aggregates, *value, output))
            .collect::<Vec<_>>()
            .join(",")
    };
    digest64(&format!(
        "{}|{}|{}|{}",
        if import { "import" } else { "export" },
        interface.symbol,
        tokens(&interface.inputs, false),
        tokens(&interface.outputs, true)
    ))
}
/// Guarded interface fingerprint macro: a consumer pins the value it was
/// written against, and a conflicting generated header stops compilation.
fn symbol_macro(
    prefix: &str,
    aggregates: &[Aggregate],
    interface: &Interface,
    import: bool,
) -> String {
    let name = format!("{prefix}_{}", interface.symbol);
    let hash = format!(
        "0x{:016x}ULL",
        interface_fingerprint(aggregates, interface, import)
    );
    format!(
        "#ifndef {name}\n#define {name} {hash}\n#elif {name} != {hash}\n#error \"conflicting generated interface for {}\"\n#endif\n",
        interface.symbol
    )
}

/// Versioned manifest of everything the header promises. The digest covers the
/// whole document apart from the digest key itself.
fn manifest(
    aggregates: &[Aggregate],
    exports: &[Interface],
    imports: &[Interface],
    arrays: bool,
    cpu: Option<Json>,
) -> String {
    let describe = |interface: &Interface, import: bool| {
        let tokens = |values: &[Value], output: bool| {
            values
                .iter()
                .map(|value| match *value {
                    Value::Record(index) => json!({
                        "record": aggregates[index].name,
                        "fingerprint": format!("{:016x}", aggregates[index].fingerprint),
                    }),
                    other => json!(kind_token(aggregates, other, output)),
                })
                .collect::<Vec<_>>()
        };
        json!({
            "symbol": interface.symbol,
            "function": interface.function,
            "fingerprint": format!("{:016x}", interface_fingerprint(aggregates, interface, import)),
            "inputs": tokens(&interface.inputs, false),
            "outputs": tokens(&interface.outputs, true),
        })
    };
    let mut requires = Vec::new();
    if !aggregates.is_empty() {
        requires.push("x86_64-sysv");
    }
    if arrays {
        requires.push("lp64");
    }
    let mut document = json!({
        "format": MANIFEST_FORMAT,
        "format_version": MANIFEST_FORMAT_VERSION,
        "contract": { "id": CONTRACT_ID, "version": CONTRACT_VERSION },
        "requires": requires,
        "aggregates": aggregates.iter().map(|a| json!({
            "name": a.name,
            "size": a.size,
            "align": a.align,
            "fingerprint": format!("{:016x}", a.fingerprint),
            "fields": a.fields.iter().map(|f| json!({
                "name": f.name,
                "c_name": f.c_name,
                "offset": f.offset,
                "type": match f.value {
                    Value::Record(index) => json!({ "record": aggregates[index].name }),
                    other => json!(other.c_name(aggregates)),
                },
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "exports": exports.iter().map(|i| describe(i, false)).collect::<Vec<_>>(),
        "imports": imports.iter().map(|i| describe(i, true)).collect::<Vec<_>>(),
    });
    if let Some(cpu) = cpu {
        document["cpu"] = cpu;
    }
    let digest = manifest_digest(&document);
    document["digest"] = json!(digest);
    let mut text = serde_json::to_string_pretty(&document).expect("manifest serializes");
    text.push('\n');
    text
}

/// SHA-256 of the compact serialization, as lowercase hex.
fn manifest_digest(document: &Json) -> String {
    Sha256::digest(
        serde_json::to_string(document)
            .expect("manifest serializes")
            .as_bytes(),
    )
    .iter()
    .map(|byte| format!("{byte:02x}"))
    .collect()
}

/// A consumer's pinned manifest against the current one. Compatible means the
/// same contract, every pinned aggregate and import unchanged, and every pinned
/// export unchanged; additional exports and aggregates are allowed, additional
/// imports are not (the consumer would have to define them). Returns every
/// difference found.
pub fn verify_manifest(pinned: &str, current: &str) -> Result<(), Vec<String>> {
    fn parse(text: &str, role: &str) -> Result<Json, Vec<String>> {
        let document: Json = serde_json::from_str(text)
            .map_err(|error| vec![format!("{role} manifest is not JSON: {error}")])?;
        let digest = document["digest"].as_str().map(str::to_owned);
        let mut body = document.clone();
        if let Some(object) = body.as_object_mut() {
            object.remove("digest");
        }
        let expected = manifest_digest(&body);
        if digest.as_deref() != Some(expected.as_str()) {
            return Err(vec![format!(
                "{role} manifest digest does not match its content"
            )]);
        }
        if document["format"] != MANIFEST_FORMAT
            || document["format_version"] != MANIFEST_FORMAT_VERSION
        {
            return Err(vec![format!(
                "{role} manifest has an unknown format or version"
            )]);
        }
        Ok(document)
    }
    let pinned = parse(pinned, "pinned")?;
    let current = parse(current, "current")?;
    let mut drift = Vec::new();
    if pinned["contract"] != current["contract"] {
        drift.push(format!(
            "contract changed from {} to {}",
            pinned["contract"], current["contract"]
        ));
    }
    for requirement in pinned["requires"].as_array().into_iter().flatten() {
        if !current["requires"]
            .as_array()
            .is_some_and(|all| all.contains(requirement))
        {
            drift.push(format!("platform requirement {requirement} was dropped"));
        }
    }
    if let Some(pinned_cpu) = pinned.get("cpu") {
        match current.get("cpu") {
            None => drift.push("the pinned CPU plan was dropped".to_owned()),
            Some(now) => {
                if pinned_cpu["baseline"] != now["baseline"] {
                    drift.push("the CPU baseline level changed".to_owned());
                }
                for variant in pinned_cpu["variants"].as_array().into_iter().flatten() {
                    if !now["variants"]
                        .as_array()
                        .is_some_and(|all| all.contains(variant))
                    {
                        drift.push(format!("CPU variant {} was dropped", variant["level"]));
                    }
                }
            }
        }
    }
    let by_key = |document: &Json, section: &str, key: &str| -> BTreeMap<String, Json> {
        document[section]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| Some((entry[key].as_str()?.to_owned(), entry.clone())))
            .collect()
    };
    for (section, key, exact) in [
        ("aggregates", "name", false),
        ("exports", "symbol", false),
        ("imports", "symbol", true),
    ] {
        let before = by_key(&pinned, section, key);
        let after = by_key(&current, section, key);
        for (name, entry) in &before {
            match after.get(name) {
                None => drift.push(format!("{section} entry {name} was removed")),
                Some(now) => {
                    // The source function name is not part of the ABI.
                    let comparable = |value: &Json| {
                        let mut value = value.clone();
                        if let Some(object) = value.as_object_mut() {
                            object.remove("function");
                        }
                        value
                    };
                    if comparable(entry) != comparable(now) {
                        drift.push(format!("{section} entry {name} changed"));
                    }
                }
            }
        }
        if exact {
            for name in after.keys().filter(|name| !before.contains_key(*name)) {
                drift.push(format!(
                    "{section} entry {name} is new and must be defined by the consumer"
                ));
            }
        }
    }
    if drift.is_empty() { Ok(()) } else { Err(drift) }
}

/// Declarations of the exact foreign prototypes present in verified KIR.
/// C implementations must include this header; signature agreement does not
/// prove pointer discipline or other behavior of unsafe foreign code.
pub fn imports_header(program: &VerifiedProgram) -> Result<String, Diagnostic> {
    native::reject_cpu_verified(program)?;
    admit_program(program)?;
    let names = type_names(program.type_context())?;
    let mut registry = Registry::new(program.type_context(), &names);
    let interfaces = registry.imports(&crate::kir::foreign_prototypes(program))?;
    Ok(imports_declarations(&registry.aggregates, &interfaces))
}

fn imports_declarations(aggregates: &[Aggregate], imports: &[Interface]) -> String {
    let mut header = header_prologue();
    header.push_str(&contract_header(aggregates, false));
    header.push_str(EXTERN_OPEN);
    header
        .push_str("/* Unsafe imports: the linked implementation must obey these prototypes. */\n");
    for interface in imports {
        header.push_str(&symbol_macro("KHAN_C_IMPORT", aggregates, interface, true));
        header.push_str(&declaration(aggregates, interface));
        header.push('\n');
    }
    header.push_str(EXTERN_CLOSE);
    header
}

fn declaration(aggregates: &[Aggregate], interface: &Interface) -> String {
    let mut parameters = Vec::new();
    for (index, input) in interface.inputs.iter().enumerate() {
        match input {
            Value::Array(_) => {
                parameters.push(format!("const int64_t *k_arg{index}"));
                parameters.push(format!("size_t k_arg{index}_len"));
            }
            other => parameters.push(format!("{} k_arg{index}", other.c_name(aggregates))),
        }
    }
    let pointer_results = pointer_results(interface);
    let result = if !pointer_results && interface.outputs.len() == 1 {
        interface.outputs[0].c_name(aggregates)
    } else {
        "void"
    };
    if pointer_results {
        for (index, output) in interface.outputs.iter().enumerate() {
            match output {
                Value::Array(_) => {
                    parameters.push(format!("int64_t *k_out{index}"));
                    parameters.push(format!("size_t k_out{index}_capacity"));
                    parameters.push(format!("size_t *k_out{index}_length"));
                }
                other => parameters.push(format!("{} *k_out{index}", other.c_name(aggregates))),
            }
        }
    }
    format!(
        "{result} {}({});",
        interface.symbol,
        if parameters.is_empty() {
            "void".into()
        } else {
            parameters.join(", ")
        }
    )
}

/// Results travel through output pointers when there are several or when one
/// is an array, which needs a capacity and a length slot.
fn pointer_results(interface: &Interface) -> bool {
    interface.outputs.len() > 1 || interface.outputs.iter().any(|v| v.is_array())
}

/// How the System V x86-64 convention passes one aggregate argument or result.
struct Piece {
    llvm: &'static str,
    sse: bool,
}

fn leaves(aggregates: &[Aggregate], index: usize, base: usize, out: &mut Vec<(usize, Scalar)>) {
    for field in &aggregates[index].fields {
        match field.value {
            Value::Scalar(scalar) => out.push((base + field.offset, scalar)),
            Value::Record(child) => leaves(aggregates, child, base + field.offset, out),
            Value::Array(_) => unreachable!("arrays are never record members"),
        }
    }
}

/// `None` means memory (`byval` argument or `sret` result). Otherwise one piece
/// per eightbyte, typed as the reference C compiler coerces it.
fn classify(aggregates: &[Aggregate], index: usize) -> Option<Vec<Piece>> {
    let aggregate = &aggregates[index];
    if aggregate.size > 16 {
        return None;
    }
    let mut all = Vec::new();
    leaves(aggregates, index, 0, &mut all);
    let mut pieces = Vec::new();
    for eightbyte in 0..aggregate.size.div_ceil(8) {
        let low = eightbyte * 8;
        let here = all
            .iter()
            .filter(|(offset, _)| (low..low + 8).contains(offset))
            .collect::<Vec<_>>();
        if !here.is_empty() && here.iter().all(|(_, scalar)| scalar.is_float()) {
            let llvm = if here.iter().any(|(_, scalar)| *scalar == Scalar::F64) {
                "double"
            } else if here.len() == 2 {
                "<2 x float>"
            } else {
                "float"
            };
            pieces.push(Piece { llvm, sse: true });
        } else {
            let extent = here
                .iter()
                .map(|(offset, scalar)| offset + scalar.layout().0 - low)
                .max()
                .unwrap_or(0);
            pieces.push(Piece {
                llvm: if extent <= 4 { "i32" } else { "i64" },
                sse: false,
            });
        }
    }
    Some(pieces)
}
/// Pieces when the record still fits the remaining argument registers.
fn register_pieces(
    aggregates: &[Aggregate],
    index: usize,
    free_int: usize,
    free_sse: usize,
) -> Option<Vec<Piece>> {
    classify(aggregates, index).filter(|pieces| {
        let sse = pieces.iter().filter(|piece| piece.sse).count();
        pieces.len() - sse <= free_int && sse <= free_sse
    })
}
fn result_type(pieces: &[Piece]) -> String {
    match pieces {
        [only] => only.llvm.to_owned(),
        [first, second] => format!("{{ {}, {} }}", first.llvm, second.llvm),
        _ => unreachable!("a record has one or two eightbytes in registers"),
    }
}

/// Straight-line wrapper text with unique temporaries; allocas are hoisted to
/// the entry block.
struct Body {
    prefix: String,
    allocas: String,
    text: String,
    next: usize,
}
impl Body {
    /// `prefix` starts with `%` and makes temporaries unique in the function.
    fn new(prefix: &str) -> Self {
        Self {
            prefix: prefix.to_owned(),
            allocas: String::new(),
            text: String::new(),
            next: 0,
        }
    }
    fn temporary(&mut self) -> String {
        self.next += 1;
        format!("{}t{}", self.prefix, self.next)
    }
    fn slot(&mut self, ty: &str) -> String {
        let name = self.temporary();
        self.allocas += &format!("  {name} = alloca {ty}, align 8\n");
        name
    }
    fn offset(&mut self, slot: &str, bytes: usize) -> String {
        if bytes == 0 {
            return slot.to_owned();
        }
        let name = self.temporary();
        self.text += &format!("  {name} = getelementptr inbounds i8, ptr {slot}, i64 {bytes}\n");
        name
    }
}

/// C wire struct to the native record, field by field, so `uint32_t` booleans
/// become `i1` and the native layout never crosses the boundary. The last
/// instruction defines `destination` when given.
fn to_internal(
    aggregates: &[Aggregate],
    body: &mut Body,
    index: usize,
    wire: &str,
    destination: Option<&str>,
) -> String {
    let aggregate = &aggregates[index];
    let mut accumulated = "zeroinitializer".to_owned();
    for (position, field) in aggregate.fields.iter().enumerate() {
        let extracted = body.temporary();
        body.text += &format!(
            "  {extracted} = extractvalue {} {wire}, {position}\n",
            aggregate.wire
        );
        let (ty, value) = match field.value {
            Value::Scalar(Scalar::Bool32) => {
                let flag = body.temporary();
                body.text += &format!("  {flag} = icmp ne i32 {extracted}, 0\n");
                ("i1".to_owned(), flag)
            }
            Value::Scalar(scalar) => (scalar.llvm().to_owned(), extracted),
            Value::Record(child) => (
                aggregates[child].internal.clone(),
                to_internal(aggregates, body, child, &extracted, None),
            ),
            Value::Array(_) => unreachable!("arrays are never record members"),
        };
        let next = match destination {
            Some(name) if position + 1 == aggregate.fields.len() => name.to_owned(),
            _ => body.temporary(),
        };
        body.text += &format!(
            "  {next} = insertvalue {} {accumulated}, {ty} {value}, {position}\n",
            aggregate.internal
        );
        accumulated = next;
    }
    accumulated
}

/// Native record to the C wire struct; booleans widen to exactly 0 or 1.
fn to_wire(aggregates: &[Aggregate], body: &mut Body, index: usize, internal: &str) -> String {
    let aggregate = &aggregates[index];
    let mut accumulated = "zeroinitializer".to_owned();
    for (position, field) in aggregate.fields.iter().enumerate() {
        let extracted = body.temporary();
        body.text += &format!(
            "  {extracted} = extractvalue {} {internal}, {position}\n",
            aggregate.internal
        );
        let (ty, value) = match field.value {
            Value::Scalar(Scalar::Bool32) => {
                let widened = body.temporary();
                body.text += &format!("  {widened} = zext i1 {extracted} to i32\n");
                ("i32".to_owned(), widened)
            }
            Value::Scalar(scalar) => (scalar.llvm().to_owned(), extracted),
            Value::Record(child) => (
                aggregates[child].wire.clone(),
                to_wire(aggregates, body, child, &extracted),
            ),
            Value::Array(_) => unreachable!("arrays are never record members"),
        };
        let next = body.temporary();
        body.text += &format!(
            "  {next} = insertvalue {} {accumulated}, {ty} {value}, {position}\n",
            aggregate.wire
        );
        accumulated = next;
    }
    accumulated
}

/// Copy `len` elements at `pointer` into a new Khan buffer; fails with R108
/// when the pointer is null and the length is not zero. Returns the token.
fn copy_in(body: &mut Body, index: usize, pointer: &str, length: &str) -> String {
    body.text += &format!(
        "  %anz{index} = icmp ne i64 {length}, 0\n  %anl{index} = icmp eq ptr {pointer}, null\n  %abad{index} = and i1 %anz{index}, %anl{index}\n  br i1 %abad{index}, label %anull{index}, label %aok{index}\nanull{index}:\n  call void @khan_fail(i32 {FAIL_NULL_ARRAY})\n  unreachable\naok{index}:\n  %atok{index} = call i64 @khan_buffer_new(i64 {length})\n  br label %ahead{index}\nahead{index}:\n  %ai{index} = phi i64 [ 0, %aok{index} ], [ %anext{index}, %abody{index} ]\n  %amore{index} = icmp ult i64 %ai{index}, {length}\n  br i1 %amore{index}, label %abody{index}, label %adone{index}\nabody{index}:\n  %aptr{index} = getelementptr inbounds i64, ptr {pointer}, i64 %ai{index}\n  %aval{index} = load i64, ptr %aptr{index}, align 1\n  call void @khan_buffer_set(i64 %atok{index}, i64 %ai{index}, i64 %aval{index})\n  %anext{index} = add nuw i64 %ai{index}, 1\n  br label %ahead{index}\nadone{index}:\n"
    );
    format!("%atok{index}")
}

/// Copy a result buffer into caller storage, report its length and release it.
/// A capacity smaller than the length fails with R109 before any write.
fn copy_out(body: &mut Body, index: usize, token: &str) {
    body.text += &format!(
        "  %oln{index} = call i64 @khan_buffer_len(i64 {token})\n  %ofit{index} = icmp ule i64 %oln{index}, %out{index}_cap\n  br i1 %ofit{index}, label %ofits{index}, label %ofull{index}\nofull{index}:\n  call void @khan_fail(i32 {FAIL_ARRAY_CAPACITY})\n  unreachable\nofits{index}:\n  store i64 %oln{index}, ptr %out{index}_len, align 1\n  br label %ohead{index}\nohead{index}:\n  %oj{index} = phi i64 [ 0, %ofits{index} ], [ %onext{index}, %obody{index} ]\n  %omore{index} = icmp ult i64 %oj{index}, %oln{index}\n  br i1 %omore{index}, label %obody{index}, label %odone{index}\nobody{index}:\n  %oval{index} = call i64 @khan_buffer_get(i64 {token}, i64 %oj{index})\n  %optr{index} = getelementptr inbounds i64, ptr %out{index}, i64 %oj{index}\n  store i64 %oval{index}, ptr %optr{index}, align 1\n  %onext{index} = add nuw i64 %oj{index}, 1\n  br label %ohead{index}\nodone{index}:\n  call void @khan_buffer_drop(i64 {token}, i8 zeroext 0)\n"
    );
}

fn wrapper(aggregates: &[Aggregate], interface: &Interface, guard_imports: bool) -> String {
    enum Ret {
        Void,
        Scalar(Scalar),
        Memory(usize),
        Registers(usize, Vec<Piece>),
    }
    let pointer_style = pointer_results(interface);
    let mut body = Body::new("%");
    let mut parameters = Vec::new();
    let mut free_int = INT_REGISTERS;
    let mut free_sse = SSE_REGISTERS;
    let ret = match interface.outputs.as_slice() {
        _ if pointer_style => Ret::Void,
        [Value::Scalar(scalar)] => Ret::Scalar(*scalar),
        [Value::Record(index)] => match classify(aggregates, *index) {
            None => Ret::Memory(*index),
            Some(pieces) => Ret::Registers(*index, pieces),
        },
        _ => Ret::Void,
    };
    let result = match &ret {
        Ret::Void => "void".to_owned(),
        Ret::Scalar(scalar) => scalar.llvm().to_owned(),
        Ret::Memory(index) => {
            let aggregate = &aggregates[*index];
            parameters.push(format!(
                "ptr noalias sret({}) align {} %agg.result",
                aggregate.wire, aggregate.align
            ));
            free_int -= 1;
            "void".to_owned()
        }
        Ret::Registers(_, pieces) => result_type(pieces),
    };
    let mut arguments = Vec::new();
    let mut borrowed = Vec::new();
    for (index, input) in interface.inputs.iter().enumerate() {
        match *input {
            Value::Scalar(scalar) => {
                parameters.push(format!("{} %arg{index}", scalar.llvm()));
                if scalar.is_float() {
                    free_sse = free_sse.saturating_sub(1);
                } else {
                    free_int = free_int.saturating_sub(1);
                }
                let value = if scalar == Scalar::Bool32 {
                    body.text += &format!("  %bool{index} = icmp ne i32 %arg{index}, 0\n");
                    format!("%bool{index}")
                } else {
                    format!("%arg{index}")
                };
                arguments.push(format!("{} {value}", scalar.source_llvm()));
            }
            Value::Array(mode) => {
                parameters.push(format!("ptr %arg{index}"));
                parameters.push(format!("i64 %arg{index}_len"));
                free_int = free_int.saturating_sub(2);
                let token = copy_in(
                    &mut body,
                    index,
                    &format!("%arg{index}"),
                    &format!("%arg{index}_len"),
                );
                if mode == Array::Borrowed {
                    borrowed.push(token.clone());
                }
                arguments.push(format!("i64 {token}"));
            }
            Value::Record(record) => {
                let aggregate = &aggregates[record];
                let wire = &aggregate.wire;
                let registers = register_pieces(aggregates, record, free_int, free_sse);
                let loaded = body.temporary();
                match registers {
                    None => {
                        let align = aggregate.memory_align();
                        parameters.push(format!("ptr byval({wire}) align {align} %arg{index}"));
                        body.text +=
                            &format!("  {loaded} = load {wire}, ptr %arg{index}, align {align}\n");
                    }
                    Some(pieces) => {
                        let sse = pieces.iter().filter(|piece| piece.sse).count();
                        free_int -= pieces.len() - sse;
                        free_sse -= sse;
                        let slot = body.slot(wire);
                        for (position, piece) in pieces.iter().enumerate() {
                            parameters.push(format!("{} %arg{index}_{position}", piece.llvm));
                            let target = body.offset(&slot, position * 8);
                            body.text += &format!(
                                "  store {} %arg{index}_{position}, ptr {target}, align 8\n",
                                piece.llvm
                            );
                        }
                        body.text += &format!("  {loaded} = load {wire}, ptr {slot}, align 8\n");
                    }
                }
                let native = to_internal(aggregates, &mut body, record, &loaded, None);
                arguments.push(format!("{} {native}", aggregate.internal));
            }
        }
    }
    if pointer_style {
        for (index, output) in interface.outputs.iter().enumerate() {
            match output {
                Value::Array(_) => {
                    parameters.push(format!("ptr %out{index}"));
                    parameters.push(format!("i64 %out{index}_cap"));
                    parameters.push(format!("ptr %out{index}_len"));
                }
                _ => parameters.push(format!("ptr %out{index}")),
            }
        }
    }
    let inner_result = match interface.outputs.as_slice() {
        [] => "void".to_owned(),
        [only] => internal_name(aggregates, *only),
        many => format!(
            "{{ {} }}",
            many.iter()
                .map(|value| internal_name(aggregates, *value))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    // Conversions of inputs run after the output-pointer check, so a null
    // output rejects before any Khan code or input handling.
    let input_text = std::mem::take(&mut body.text);
    let call = format!(
        "call {inner_result} {}({})",
        native::symbol(&interface.function),
        arguments.join(", ")
    );
    let release = borrowed
        .iter()
        .map(|token| format!("  call void @khan_buffer_drop(i64 {token}, i8 zeroext 0)\n"))
        .collect::<String>();
    if interface.outputs.is_empty() {
        body.text += &format!("  {call}\n{release}  ret void\n");
    } else {
        body.text += &format!("  %result = {call}\n{release}");
        if pointer_style {
            let single = interface.outputs.len() == 1;
            for (index, output) in interface.outputs.iter().enumerate() {
                // A single pointer-style result is the array token itself.
                let name = if single {
                    "%result".to_owned()
                } else {
                    body.text += &format!(
                        "  %value{index} = extractvalue {inner_result} %result, {index}\n"
                    );
                    format!("%value{index}")
                };
                let (ty, value) = match *output {
                    Value::Scalar(Scalar::Bool32) => {
                        body.text += &format!("  %bool_out{index} = zext i1 {name} to i32\n");
                        ("i32".to_owned(), format!("%bool_out{index}"))
                    }
                    Value::Scalar(scalar) => (scalar.llvm().to_owned(), name),
                    Value::Record(record) => (
                        aggregates[record].wire.clone(),
                        to_wire(aggregates, &mut body, record, &name),
                    ),
                    Value::Array(_) => {
                        copy_out(&mut body, index, &name);
                        continue;
                    }
                };
                body.text += &format!("  store {ty} {value}, ptr %out{index}, align 1\n");
            }
            body.text += "  ret void\n";
        } else {
            match ret {
                Ret::Scalar(Scalar::Bool32) => {
                    body.text += "  %bool_out = zext i1 %result to i32\n  ret i32 %bool_out\n";
                }
                Ret::Scalar(_) => body.text += &format!("  ret {result} %result\n"),
                Ret::Memory(record) => {
                    let aggregate = &aggregates[record];
                    let wire = to_wire(aggregates, &mut body, record, "%result");
                    body.text += &format!(
                        "  store {} {wire}, ptr %agg.result, align {}\n  ret void\n",
                        aggregate.wire, aggregate.align
                    );
                }
                Ret::Registers(record, pieces) => {
                    let wire = to_wire(aggregates, &mut body, record, "%result");
                    let slot = body.slot(&aggregates[record].wire);
                    body.text += &format!(
                        "  store {} {wire}, ptr {slot}, align 8\n",
                        aggregates[record].wire
                    );
                    let mut returned = Vec::new();
                    for (position, piece) in pieces.iter().enumerate() {
                        let source = body.offset(&slot, position * 8);
                        let value = body.temporary();
                        body.text +=
                            &format!("  {value} = load {}, ptr {source}, align 8\n", piece.llvm);
                        returned.push(value);
                    }
                    if let [only] = returned.as_slice() {
                        body.text += &format!("  ret {result} {only}\n");
                    } else {
                        body.text += &format!(
                            "  %pair0 = insertvalue {result} poison, {} {}, 0\n  %pair1 = insertvalue {result} %pair0, {} {}, 1\n  ret {result} %pair1\n",
                            pieces[0].llvm, returned[0], pieces[1].llvm, returned[1]
                        );
                    }
                }
                Ret::Void => unreachable!("a single result is never void"),
            }
        }
    }
    let mut text = format!(
        "\n; Experimental C export of {}\ndefine {result} @{}({}) {{\nentry:\n",
        interface.function,
        interface.symbol,
        parameters.join(", ")
    );
    text += &body.allocas;
    if guard_imports {
        // A foreign import that left Khan frames by longjmp leaves a stale
        // guard record below this frame; the runtime aborts instead of resuming.
        text += "  %khan_entry_fp = call ptr @llvm.frameaddress.p0(i32 0)\n  %khan_entry_fa = ptrtoint ptr %khan_entry_fp to i64\n  call void @khan_foreign_entry_check(i64 %khan_entry_fa)\n";
    }
    if pointer_style {
        let mut invalid = String::new();
        for (index, output) in interface.outputs.iter().enumerate() {
            // An array output also needs a length slot; its data pointer may be
            // null only with zero capacity.
            let mut checks = vec![format!("  %null{index} = icmp eq ptr %out{index}, null\n")];
            let mut flag = format!("%null{index}");
            if let Value::Array(_) = output {
                checks = vec![
                    format!("  %nulld{index} = icmp eq ptr %out{index}, null\n"),
                    format!("  %capnz{index} = icmp ne i64 %out{index}_cap, 0\n"),
                    format!("  %nulldz{index} = and i1 %nulld{index}, %capnz{index}\n"),
                    format!("  %nulll{index} = icmp eq ptr %out{index}_len, null\n"),
                    format!("  %null{index} = or i1 %nulldz{index}, %nulll{index}\n"),
                ];
                flag = format!("%null{index}");
            }
            text += &checks.concat();
            if index == 0 {
                invalid = flag;
            } else {
                text += &format!("  %any{index} = or i1 {invalid}, {flag}\n");
                invalid = format!("%any{index}");
            }
        }
        text += &format!(
            "  br i1 {invalid}, label %bad_output, label %invoke\nbad_output:\n  call void @khan_fail(i32 107)\n  unreachable\ninvoke:\n"
        );
    }
    text += &input_text;
    text += &body.text;
    text += "}\n";
    text
}

fn internal_name(aggregates: &[Aggregate], value: Value) -> String {
    match value {
        Value::Scalar(scalar) => scalar.source_llvm().to_owned(),
        Value::Record(index) => aggregates[index].internal.clone(),
        // A Khan buffer is an internal generation-checked i64 token.
        Value::Array(_) => "i64".to_owned(),
    }
}

/// Native-side view of C imports that use records, shared with the LLVM
/// emitter: it declares the C prototypes and lowers each call to the C calling
/// convention. Scalar-only imports keep the emitter's own lowering.
pub(crate) struct ForeignAggregates {
    aggregates: Vec<Aggregate>,
    interfaces: BTreeMap<String, Interface>,
}

/// `None` when no prototype mentions a record. `names` are the emitter's own
/// LLVM spellings of the ground types, which must be the plain record layout.
pub(crate) fn foreign_aggregates(
    context: &TypeContext,
    names: &BTreeMap<Type, String>,
    prototypes: &BTreeMap<String, ForeignPrototype>,
) -> Result<Option<ForeignAggregates>, Diagnostic> {
    if !prototypes
        .values()
        .flat_map(|p| p.inputs.iter().chain(&p.outputs))
        .any(|ty| matches!(ty, Type::Defined(_)))
    {
        return Ok(None);
    }
    let mut registry = Registry::new(context, names);
    let interfaces = registry.imports(prototypes)?;
    Ok(Some(ForeignAggregates {
        aggregates: registry.aggregates,
        interfaces: interfaces
            .into_iter()
            .map(|interface| (interface.symbol.clone(), interface))
            .collect(),
    }))
}

impl ForeignAggregates {
    /// Whether the emitter must use this lowering for `symbol`.
    pub(crate) fn involves_record(&self, symbol: &str) -> bool {
        self.interfaces.get(symbol).is_some_and(|interface| {
            interface
                .inputs
                .iter()
                .chain(&interface.outputs)
                .any(|value| matches!(value, Value::Record(_)))
        })
    }

    /// LLVM parameter types of the C prototype, with the call-site attributes
    /// the platform convention requires (`sret`, `byval`), and its result type.
    fn signature(&self, interface: &Interface) -> (String, Vec<String>) {
        let aggregates = &self.aggregates;
        let mut free_int = INT_REGISTERS;
        let mut free_sse = SSE_REGISTERS;
        let mut parameters = Vec::new();
        let result = match interface.outputs.as_slice() {
            [] => "void".to_owned(),
            [Value::Scalar(scalar)] => scalar.llvm().to_owned(),
            [Value::Record(index)] => match classify(aggregates, *index) {
                None => {
                    free_int -= 1;
                    parameters.push(format!(
                        "ptr noalias sret({}) align {}",
                        aggregates[*index].wire, aggregates[*index].align
                    ));
                    "void".to_owned()
                }
                Some(pieces) => result_type(&pieces),
            },
            _ => "void".to_owned(),
        };
        for input in &interface.inputs {
            match *input {
                Value::Scalar(scalar) => {
                    parameters.push(scalar.llvm().to_owned());
                    if scalar.is_float() {
                        free_sse = free_sse.saturating_sub(1);
                    } else {
                        free_int = free_int.saturating_sub(1);
                    }
                }
                Value::Record(record) => {
                    match register_pieces(aggregates, record, free_int, free_sse) {
                        Some(pieces) => {
                            let sse = pieces.iter().filter(|piece| piece.sse).count();
                            free_int -= pieces.len() - sse;
                            free_sse -= sse;
                            parameters.extend(pieces.iter().map(|p| p.llvm.to_owned()));
                        }
                        None => parameters.push(format!(
                            "ptr byval({}) align {}",
                            aggregates[record].wire,
                            aggregates[record].memory_align()
                        )),
                    }
                }
                Value::Array(_) => unreachable!("imports never take arrays"),
            }
        }
        if interface.outputs.len() > 1 {
            parameters.extend(interface.outputs.iter().map(|_| "ptr".to_owned()));
        }
        (result, parameters)
    }

    pub(crate) fn declaration(&self, symbol: &str) -> String {
        let (result, parameters) = self.signature(&self.interfaces[symbol]);
        format!("declare {result} @{symbol}({})\n", parameters.join(", "))
    }

    /// Lowers one call. `key` makes every temporary and slot unique in the
    /// function (it starts with `%`); `arguments` and `results` are the SSA
    /// names of the call's operands and outputs. Returns the entry-block
    /// allocas, which depend only on the prototype, and the instructions.
    pub(crate) fn call(
        &self,
        key: &str,
        symbol: &str,
        arguments: &[String],
        results: &[String],
    ) -> (String, String) {
        let aggregates = &self.aggregates;
        let interface = &self.interfaces[symbol];
        let mut body = Body::new(key);
        let mut call_arguments = Vec::new();
        let mut free_int = INT_REGISTERS;
        let mut free_sse = SSE_REGISTERS;
        // Single record result: memory goes through a hidden sret slot.
        let sret = match interface.outputs.as_slice() {
            [Value::Record(index)] if classify(aggregates, *index).is_none() => {
                let slot = body.slot(&aggregates[*index].wire);
                call_arguments.push(format!(
                    "ptr noalias sret({}) align {} {slot}",
                    aggregates[*index].wire, aggregates[*index].align
                ));
                free_int -= 1;
                Some(slot)
            }
            _ => None,
        };
        for (input, operand) in interface.inputs.iter().zip(arguments) {
            match *input {
                Value::Scalar(scalar) => {
                    let value = if scalar == Scalar::Bool32 {
                        let widened = body.temporary();
                        body.text += &format!("  {widened} = zext i1 {operand} to i32\n");
                        widened
                    } else {
                        operand.clone()
                    };
                    call_arguments.push(format!("{} {value}", scalar.llvm()));
                    if scalar.is_float() {
                        free_sse = free_sse.saturating_sub(1);
                    } else {
                        free_int = free_int.saturating_sub(1);
                    }
                }
                Value::Record(record) => {
                    let aggregate = &aggregates[record];
                    let wire = to_wire(aggregates, &mut body, record, operand);
                    let slot = body.slot(&aggregate.wire);
                    body.text +=
                        &format!("  store {} {wire}, ptr {slot}, align 8\n", aggregate.wire);
                    match register_pieces(aggregates, record, free_int, free_sse) {
                        None => call_arguments.push(format!(
                            "ptr byval({}) align {} {slot}",
                            aggregate.wire,
                            aggregate.memory_align()
                        )),
                        Some(pieces) => {
                            let sse = pieces.iter().filter(|piece| piece.sse).count();
                            free_int -= pieces.len() - sse;
                            free_sse -= sse;
                            for (position, piece) in pieces.iter().enumerate() {
                                let source = body.offset(&slot, position * 8);
                                let loaded = body.temporary();
                                body.text += &format!(
                                    "  {loaded} = load {}, ptr {source}, align 8\n",
                                    piece.llvm
                                );
                                call_arguments.push(format!("{} {loaded}", piece.llvm));
                            }
                        }
                    }
                }
                Value::Array(_) => unreachable!("imports never take arrays"),
            }
        }
        let mut slots = Vec::new();
        if interface.outputs.len() > 1 {
            for output in &interface.outputs {
                let (ty, zero) = match *output {
                    Value::Scalar(scalar) => (
                        scalar.llvm().to_owned(),
                        if scalar.is_float() { "0.0" } else { "0" }.to_owned(),
                    ),
                    Value::Record(record) => (
                        aggregates[record].wire.clone(),
                        "zeroinitializer".to_owned(),
                    ),
                    Value::Array(_) => unreachable!("imports never return arrays"),
                };
                let slot = body.slot(&ty);
                // Initialized before every call so a short-writing C
                // implementation never exposes indeterminate storage.
                body.text += &format!("  store {ty} {zero}, ptr {slot}, align 8\n");
                call_arguments.push(format!("ptr {slot}"));
                slots.push((slot, ty));
            }
        }
        let (result, _) = self.signature(interface);
        let call = format!("call {result} @{symbol}({})", call_arguments.join(", "));
        match interface.outputs.as_slice() {
            [] => body.text += &format!("  {call}\n"),
            [Value::Scalar(Scalar::Bool32)] => {
                let raw = body.temporary();
                body.text += &format!(
                    "  {raw} = {call}\n  {} = icmp ne i32 {raw}, 0\n",
                    results[0]
                );
            }
            [Value::Scalar(_)] => body.text += &format!("  {} = {call}\n", results[0]),
            [Value::Record(record)] => {
                let wire = &aggregates[*record].wire;
                let slot = match (sret, classify(aggregates, *record)) {
                    (Some(slot), _) => {
                        body.text += &format!("  {call}\n");
                        slot
                    }
                    (None, Some(pieces)) => {
                        let returned = body.temporary();
                        body.text += &format!("  {returned} = {call}\n");
                        let slot = body.slot(wire);
                        for (position, piece) in pieces.iter().enumerate() {
                            let value = if pieces.len() == 1 {
                                returned.clone()
                            } else {
                                let part = body.temporary();
                                body.text += &format!(
                                    "  {part} = extractvalue {result} {returned}, {position}\n"
                                );
                                part
                            };
                            let target = body.offset(&slot, position * 8);
                            body.text +=
                                &format!("  store {} {value}, ptr {target}, align 8\n", piece.llvm);
                        }
                        slot
                    }
                    (None, None) => unreachable!("memory results have an sret slot"),
                };
                let loaded = body.temporary();
                body.text += &format!("  {loaded} = load {wire}, ptr {slot}, align 8\n");
                to_internal(aggregates, &mut body, *record, &loaded, Some(&results[0]));
            }
            _ => {
                body.text += &format!("  {call}\n");
                for ((output, (slot, ty)), name) in
                    interface.outputs.iter().zip(&slots).zip(results)
                {
                    match *output {
                        Value::Scalar(Scalar::Bool32) => {
                            let raw = body.temporary();
                            body.text += &format!(
                                "  {raw} = load {ty}, ptr {slot}, align 8\n  {name} = icmp ne i32 {raw}, 0\n"
                            );
                        }
                        Value::Scalar(_) => {
                            body.text += &format!("  {name} = load {ty}, ptr {slot}, align 8\n");
                        }
                        Value::Record(record) => {
                            let loaded = body.temporary();
                            body.text += &format!("  {loaded} = load {ty}, ptr {slot}, align 8\n");
                            to_internal(aggregates, &mut body, record, &loaded, Some(name));
                        }
                        Value::Array(_) => unreachable!("imports never return arrays"),
                    }
                }
            }
        }
        (body.allocas, body.text)
    }
}

/// Layout assertions use the target compiler's own `sizeof`, `alignof` and
/// `offsetof`; a mismatch with the layout the generator computed stops the build.
fn aggregates_header(aggregates: &[Aggregate], arrays: bool) -> String {
    if aggregates.is_empty() && !arrays {
        return String::new();
    }
    let mut text = String::from("#include <stddef.h>\n");
    if !aggregates.is_empty() {
        text += "#if !defined(__x86_64__) || defined(_WIN32) || defined(__CYGWIN__)\n#error \"Khan C aggregate exports require the System V x86-64 C ABI\"\n#endif\n";
    }
    if arrays {
        text += "#ifdef __cplusplus\nstatic_assert(sizeof(size_t) == 8 && sizeof(void *) == 8, \"Khan C arrays require LP64\");\n#else\n_Static_assert(sizeof(size_t) == 8 && sizeof(void *) == 8, \"Khan C arrays require LP64\");\n#endif\n";
    }
    for aggregate in aggregates {
        let name = &aggregate.name;
        let hash = format!("0x{:016x}ULL", aggregate.fingerprint);
        let members = aggregate
            .fields
            .iter()
            .map(|field| format!("    {} {};\n", field.value.c_name(aggregates), field.c_name))
            .collect::<String>();
        let offsets = aggregate
            .fields
            .iter()
            .map(|field| format!(" && offsetof({name}, {}) == {}", field.c_name, field.offset))
            .collect::<String>();
        let size = aggregate.size;
        let align = aggregate.align;
        text += &format!(
            "#ifndef KHAN_C_TYPE_{name}\n#define KHAN_C_TYPE_{name} {hash}\nstruct {name} {{\n{members}}};\ntypedef struct {name} {name};\n#ifdef __cplusplus\nstatic_assert(sizeof({name}) == {size} && alignof({name}) == {align}{offsets}, \"Khan C layout of {name}\");\n#else\n_Static_assert(sizeof({name}) == {size} && _Alignof({name}) == {align}{offsets}, \"Khan C layout of {name}\");\n#endif\n#elif KHAN_C_TYPE_{name} != {hash}\n#error \"conflicting generated definition of {name}\"\n#endif\n"
        );
    }
    text
}

/// Contract version macro (identical in every header of this compiler, so
/// repeated inclusion is legal) followed by the aggregate definitions.
fn contract_header(aggregates: &[Aggregate], arrays: bool) -> String {
    format!(
        "#ifndef KHAN_C_ABI_CONTRACT\n#define KHAN_C_ABI_CONTRACT {CONTRACT_VERSION}\n#elif KHAN_C_ABI_CONTRACT != {CONTRACT_VERSION}\n#error \"conflicting Khan C ABI contract versions\"\n#endif\n{}",
        aggregates_header(aggregates, arrays)
    )
}

const EXTERN_OPEN: &str = "#ifdef __cplusplus\nextern \"C\" {\n#endif\n";
const EXTERN_CLOSE: &str = "#ifdef __cplusplus\n}\n#endif\n";

fn header_prologue() -> String {
    String::from(
        "/* Khan experimental C ABI: c-scalar-out-0. Not a qualified/stable ABI.\n * bool wire representation is uint32_t; see import/export contracts.\n */\n#include <stdint.h>\n#include <limits.h>\n#include <float.h>\n#ifdef __cplusplus\nstatic_assert(CHAR_BIT == 8 && sizeof(float) == 4 && sizeof(double) == 8, \"unsupported Khan C scalar layout\");\nstatic_assert(FLT_RADIX == 2 && FLT_MANT_DIG == 24 && FLT_MAX_EXP == 128 && DBL_MANT_DIG == 53 && DBL_MAX_EXP == 1024, \"unsupported Khan floating format\");\n#else\n_Static_assert(CHAR_BIT == 8 && sizeof(float) == 4 && sizeof(double) == 8, \"unsupported Khan C scalar layout\");\n_Static_assert(FLT_RADIX == 2 && FLT_MANT_DIG == 24 && FLT_MAX_EXP == 128 && DBL_MANT_DIG == 53 && DBL_MAX_EXP == 1024, \"unsupported Khan floating format\");\n#endif\n",
    )
}
