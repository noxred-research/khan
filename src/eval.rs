//! Bounded reference execution of the statically checked language.
use crate::ast::{Block, FunctionKind, Literal, NodeKind, ParameterMode, Type};
use crate::check::CheckedProgram;
use crate::resources::OwnedBuffer;
use crate::source::{Diagnostic, Span};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt;
use std::io::Write;
use std::rc::{Rc, Weak};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
pub(crate) mod shared;
#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
pub use shared::SharedValue;
#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
use shared::{SharedHandle, SharedSchemaCache, SharedTarget};
pub mod debug;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    I64(i64),
    I32(i32),
    Bool(bool),
    F32(f32),
    F64(f64),
    Buffer(OwnedBuffer),
    Octets(OctetValue),
    Record(RecordValue),
    Variant(VariantValue),
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    Shared(SharedValue),
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    Owned(OwnedValue),
}

/// Opaque source-owned record or active variant. Host clones observe the same
/// binding; importing it tombstones every observation alias without retaining.
#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
#[derive(Clone)]
pub struct OwnedValue {
    context: crate::type_context::TypeContext,
    binding: Binding,
}
#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
impl fmt::Debug for OwnedValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnedValue")
            .field("type", &self.binding.ty)
            .field("live", &self.binding.value.borrow().is_some())
            .finish()
    }
}
#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
impl PartialEq for OwnedValue {
    fn eq(&self, other: &Self) -> bool {
        self.context == other.context && Rc::ptr_eq(&self.binding, &other.binding)
    }
}

/// Private, checked active storage. An ordinary host cannot fabricate its tag.
#[derive(Clone)]
pub struct VariantValue {
    context: crate::type_context::TypeContext,
    ty: Type,
    tag: usize,
    storage: Rc<VariantStorage>,
}
struct VariantStorage {
    payload: Value,
    depth: usize,
    _reservation: RecordReservation,
}
impl fmt::Debug for VariantValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VariantValue")
            .field("tag", &self.tag)
            .field("depth", &self.storage.depth)
            .finish()
    }
}
impl PartialEq for VariantValue {
    fn eq(&self, other: &Self) -> bool {
        // A single active payload uses the existing bounded record comparison;
        // inactive storage never participates, including in the NaN case.
        self.context.type_id_of(self.ty).ok() == other.context.type_id_of(other.ty).ok()
            && self.tag == other.tag
            && self.storage.payload == other.storage.payload
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OctetValue {
    data: crate::octets::Data,
    ty: Type,
    id: crate::type_context::TypeId,
}
impl OctetValue {
    pub fn as_bytes(&self) -> &[u8] {
        self.data.bytes()
    }
    pub fn as_text(&self) -> Option<&str> {
        if let crate::octets::Data::Text(text) = &self.data {
            Some(text)
        } else {
            None
        }
    }
}

/// An immutable, checked nominal value. Its descriptor context outlives the
/// execution that returned it; callers cannot manufacture a local type ID.
#[derive(Clone)]
pub struct RecordValue {
    context: crate::type_context::TypeContext,
    id: crate::type_context::TypeId,
    ty: Type,
    storage: Rc<RecordStorage>,
}
struct RecordStorage {
    fields: Vec<Value>,
    depth: usize,
    _reservation: RecordReservation,
}
#[derive(Debug)]
struct RecordReservation {
    heap: Arc<AtomicUsize>,
    bytes: usize,
}
impl Drop for RecordReservation {
    fn drop(&mut self) {
        self.heap.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}
impl PartialEq for RecordValue {
    fn eq(&self, other: &Self) -> bool {
        self.equal_fields(other, || {})
    }
}
impl fmt::Debug for RecordValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = match self.context.type_definition(&self.id) {
            Ok(crate::type_context::TypeDefinition::Record { identity, .. }) => {
                identity.declaration.as_str()
            }
            _ => return Err(fmt::Error),
        };
        // A value graph may share the same child in many fields. Formatting its
        // recursive expansion or its entire type context is not bounded by the
        // value's actual retained storage. Show only this record's descriptor.
        let mut end = name.len().min(80);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        formatter
            .debug_struct("RecordValue")
            .field("type", &&name[..end])
            .field("type_truncated", &(end < name.len()))
            .field("field_count", &self.storage.fields.len())
            .field("depth", &self.storage.depth)
            .finish()
    }
}

#[cfg(test)]
mod record_comparison_tests {
    use super::*;

    #[test]
    fn comparison_visits_each_shared_storage_pair_once_and_preserves_scalar_nan() {
        let depth = 64;
        let mut source = "record R0 { x f64 }".to_owned();
        for index in 1..=depth {
            source.push_str(&format!(
                " record R{index} {{ a R{}, b R{} }}",
                index - 1,
                index - 1
            ));
        }
        source.push_str(&format!(
            " fn make(x f64) -> R{depth} effects [] {{ x record.new R0"
        ));
        for index in 1..=depth {
            source.push_str(&format!(" dup record.new R{index}"));
        }
        source.push_str(" }");
        let program = crate::compile_with_profile(
            &source,
            &Default::default(),
            crate::check::LanguageProfile::DataTypesExperiment0,
        )
        .unwrap();
        let make = |number| {
            let value = execute(
                &program,
                "make",
                vec![Value::F64(number)],
                &RunLimits::default(),
            )
            .unwrap()
            .values
            .remove(0);
            let Value::Record(record) = value else {
                panic!("expected record");
            };
            record
        };
        let left = make(1.0);
        let right = make(1.0);
        for pair in [(&left, &left), (&left, &right)] {
            let mut visits = 0;
            assert!(pair.0.equal_fields(pair.1, || visits += 1));
            assert_eq!(visits, depth + 1);
        }
        assert!(!left.equal_fields(&make(2.0), || {}));
        let nan = make(f64::NAN);
        assert!(!nan.equal_fields(&nan, || {}));
        assert!(make(-0.0).equal_fields(&make(0.0), || {}));
        let f32 = crate::compile_with_profile(
            "record R { x f32 } fn make(x f32) -> R effects [] { x record.new R }",
            &Default::default(),
            crate::check::LanguageProfile::DataTypesExperiment0,
        )
        .unwrap();
        let nan = execute(
            &f32,
            "make",
            vec![Value::F32(f32::NAN)],
            &RunLimits::default(),
        )
        .unwrap()
        .values;
        assert_ne!(nan, nan.clone());
    }

    #[test]
    fn debug_truncates_large_raw_descriptor_names_at_utf8_boundaries() {
        use crate::type_context::{
            NominalIdentity, RawTypeTable, TypeContext, TypeContextLimits, TypeDefinition,
        };
        let mut raw = RawTypeTable::legacy();
        raw.types.push(TypeDefinition::Record {
            identity: NominalIdentity {
                source_digest: [1; 32],
                declaration: "名".repeat(32_768),
                arguments: vec![],
            },
            fields: vec![],
        });
        let context = TypeContext::validate(&raw, &TypeContextLimits::default()).unwrap();
        let record = RecordValue {
            id: context.type_id_of(Type::Defined(6)).unwrap(),
            context,
            ty: Type::Defined(6),
            storage: Rc::new(RecordStorage {
                fields: vec![],
                depth: 1,
                _reservation: RecordReservation {
                    heap: Arc::new(AtomicUsize::new(0)),
                    bytes: 0,
                },
            }),
        };
        let debug = format!("{record:#?}");
        assert!(debug.len() < 1024);
        assert!(debug.contains("type_truncated: true"));
    }
}
impl RecordValue {
    fn equal_fields(&self, other: &Self, mut visit: impl FnMut()) -> bool {
        let mut pending = vec![(self, other)];
        let mut visited = HashSet::new();
        while let Some((left, right)) = pending.pop() {
            if left.id != right.id || left.fields().len() != right.fields().len() {
                return false;
            }
            // All queued values borrow immutable storage owned transitively by
            // the two root Rcs. Addresses cannot be reused while this traversal
            // is live; no raw pointer is dereferenced or retained afterward.
            let pair = (Rc::as_ptr(&left.storage), Rc::as_ptr(&right.storage));
            if !visited.insert(pair) {
                continue;
            }
            visit();
            for (a, b) in left.fields().iter().zip(right.fields()) {
                match (a, b) {
                    (Value::Record(a), Value::Record(b)) => pending.push((a, b)),
                    // Comparing even a record with itself must still observe
                    // scalar NaNs. Pointer identity alone cannot prove equality.
                    _ if a != b => return false,
                    _ => {}
                }
            }
        }
        true
    }
    pub fn fields(&self) -> &[Value] {
        &self.storage.fields
    }
    pub fn type_id(&self) -> &crate::type_context::TypeId {
        &self.id
    }
    pub fn type_context(&self) -> &crate::type_context::TypeContext {
        &self.context
    }
}
impl Value {
    pub fn ty(&self) -> Type {
        match self {
            Self::I64(_) => Type::I64,
            Self::I32(_) => Type::I32,
            Self::Bool(_) => Type::Bool,
            Self::F32(_) => Type::F32,
            Self::F64(_) => Type::F64,
            Self::Buffer(_) => Type::BufferI64,
            Self::Octets(value) => value.ty,
            Self::Record(value) => value.ty,
            Self::Variant(value) => value.ty,
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Self::Shared(value) => value.ty(),
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Self::Owned(value) => value.binding.ty,
        }
    }
}
impl Value {
    pub fn as_buffer(&self) -> Option<&[i64]> {
        if let Self::Buffer(b) = self {
            Some(b.as_slice())
        } else {
            None
        }
    }
}
impl From<Literal> for Value {
    fn from(value: Literal) -> Self {
        match value {
            Literal::I64(v) => Self::I64(v),
            Literal::I32(v) => Self::I32(v),
            Literal::Bool(v) => Self::Bool(v),
            Literal::F32(v) => Self::F32(v),
            Literal::F64(v) => Self::F64(v),
        }
    }
}
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::I64(v) => write!(f, "{v}"),
            Self::I32(v) => write!(f, "{v}"),
            Self::Bool(v) => write!(f, "{v}"),
            Self::F32(v) => write!(f, "{v}"),
            Self::F64(v) => write!(f, "{v}"),
            Self::Octets(v) => write!(
                f,
                "{}[{} bytes]",
                if v.data.is_text() { "Text" } else { "Bytes" },
                v.data.bytes().len()
            ),
            Self::Buffer(v) => write!(f, "Buffer<i64>[{}]", v.as_slice().len()),
            Self::Record(v) => match v.context.type_definition(&v.id) {
                Ok(crate::type_context::TypeDefinition::Record { identity, .. }) => {
                    write!(f, "{}[{} fields]", identity.declaration, v.fields().len())
                }
                _ => Err(fmt::Error),
            },
            Self::Variant(v) => write!(f, "Variant[tag={}]", v.tag),
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Self::Shared(value) => write!(f, "Shared[{}]", value.ty()),
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Self::Owned(value) => write!(f, "Owned[{}]", value.binding.ty),
        }
    }
}
#[derive(Clone, Debug)]
pub struct RunLimits {
    pub max_steps: usize,
    pub max_call_depth: usize,
    /// Combined function and structured-block frames; host safety ceiling is 128.
    pub max_control_frames: usize,
    pub max_output_bytes: usize,
    pub max_stack_values: usize,
    pub max_heap_bytes: usize,
}
impl Default for RunLimits {
    fn default() -> Self {
        Self {
            max_steps: 1_000_000,
            max_call_depth: 128,
            max_control_frames: 128,
            max_output_bytes: 1_048_576,
            max_stack_values: 4096,
            max_heap_bytes: 16 * 1024 * 1024,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct RunResult {
    pub values: Vec<Value>,
    pub output: String,
    pub steps: usize,
}

/// Bounded observations of released reference-runtime byte reservations.
/// No buffer contents or handles are retained. Returned values own their bytes
/// outside the runtime, so this records reservations rather than physical frees.
#[derive(Clone, Debug)]
pub struct ResourceTrace {
    limit: usize,
    releases: Vec<usize>,
    truncated: bool,
}
impl ResourceTrace {
    pub fn new(limit: usize) -> Result<Self, Diagnostic> {
        if !(1..=65_536).contains(&limit) {
            return Err(error(
                "R103",
                "invalid resource trace limit",
                Span::default(),
            ));
        }
        let mut releases = Vec::new();
        releases
            .try_reserve_exact(limit)
            .map_err(|_| error("R105", "resource trace allocation failed", Span::default()))?;
        Ok(Self {
            limit,
            releases,
            truncated: false,
        })
    }
    pub fn releases(&self) -> &[usize] {
        &self.releases
    }
    pub fn truncated(&self) -> bool {
        self.truncated
    }
    fn released(&mut self, bytes: usize) {
        if self.releases.len() < self.limit {
            self.releases.push(bytes);
        } else {
            self.truncated = true;
        }
    }
}

/// Borrow only immutable execution facts, never a confined resource certificate.
#[derive(Clone, Copy)]
pub(crate) struct ReferenceFacts<'a> {
    pub(crate) program: &'a crate::ast::Program,
    pub(crate) signatures: &'a BTreeMap<String, crate::check::Signature>,
    pub(crate) typed_program: &'a crate::kir::Program,
    pub(crate) context: &'a crate::type_context::TypeContext,
    pub(crate) join_transfers: &'a crate::kir::JoinTransferMasks,
    pub(crate) field_actions: &'a crate::kir::FieldActionAuthorities,
    pub(crate) profile: crate::check::LanguageProfile,
    pub(crate) source: Option<&'a crate::source_witness::SourceWitness>,
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    pub(crate) reference_shared_schemas: &'a SharedSchemaCache,
}
impl<'a> From<&'a CheckedProgram> for ReferenceFacts<'a> {
    fn from(program: &'a CheckedProgram) -> Self {
        Self {
            program: &program.program,
            signatures: &program.signatures,
            typed_program: program.typed_ir.program(),
            context: program.type_context(),
            join_transfers: program.join_transfers(),
            field_actions: program.field_actions(),
            profile: program.profile(),
            source: program.source_witness(),
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            reference_shared_schemas: &program.reference_shared_schemas,
        }
    }
}
impl<'a> ReferenceFacts<'a> {
    fn program(self) -> &'a crate::ast::Program {
        self.program
    }
    fn type_context(self) -> &'a crate::type_context::TypeContext {
        self.context
    }
    fn profile(self) -> crate::check::LanguageProfile {
        self.profile
    }
    fn source_witness(self) -> Option<&'a crate::source_witness::SourceWitness> {
        self.source
    }
    fn join_transfers(self) -> &'a crate::kir::JoinTransferMasks {
        self.join_transfers
    }
    fn field_actions(self) -> &'a crate::kir::FieldActionAuthorities {
        self.field_actions
    }
}

#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
/// Source-aware effects stay local to one evaluator invocation.
pub(crate) trait ReferenceOutput {
    fn emit(&mut self, text: &str, span: Span) -> Result<(), Diagnostic>;
}
enum ReferenceWriter<'a> {
    Writer(&'a mut dyn Write),
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    Output(&'a mut dyn ReferenceOutput),
}
impl ReferenceWriter<'_> {
    fn emit(&mut self, text: &str, span: Span, octets: bool) -> Result<(), Diagnostic> {
        match self {
            Self::Writer(writer) => writer.write_all(text.as_bytes()).map_err(|e| {
                let message = if octets {
                    e.to_string()
                } else {
                    format!("output I/O failed: {e}")
                };
                error("R104", message, span)
            }),
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Self::Output(output) => output.emit(text, span),
        }
    }
}

#[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
pub(crate) fn execute_reference_root(
    program: ReferenceFacts<'_>,
    function: &str,
    limits: &RunLimits,
    output: &mut dyn ReferenceOutput,
) -> Result<(), Diagnostic> {
    run_preflighted(
        program,
        function,
        Vec::new(),
        limits,
        Some(ReferenceWriter::Output(output)),
        None,
        true,
        None,
    )
    .map(drop)
}

pub fn execute(
    program: &CheckedProgram,
    function: &str,
    args: Vec<Value>,
    limits: &RunLimits,
) -> Result<RunResult, Diagnostic> {
    run(
        program.into(),
        function,
        args,
        limits,
        None,
        None,
        false,
        None,
    )
}
/// Stream effects as they happen; an execution trap does not roll back prior I/O.
pub fn execute_with_writer(
    program: &CheckedProgram,
    function: &str,
    args: Vec<Value>,
    limits: &RunLimits,
    writer: &mut dyn Write,
) -> Result<RunResult, Diagnostic> {
    run(
        program.into(),
        function,
        args,
        limits,
        Some(ReferenceWriter::Writer(writer)),
        None,
        false,
        None,
    )
}
pub fn execute_with_resource_trace(
    program: &CheckedProgram,
    function: &str,
    args: Vec<Value>,
    limits: &RunLimits,
    trace: &mut ResourceTrace,
) -> Result<RunResult, Diagnostic> {
    let observations = Rc::new(RefCell::new(ResourceTrace::new(trace.limit)?));
    let result = run(
        program.into(),
        function,
        args,
        limits,
        None,
        Some(observations.clone()),
        false,
        None,
    );
    let mut observations = observations.borrow_mut();
    *trace = ResourceTrace {
        limit: observations.limit,
        releases: std::mem::take(&mut observations.releases),
        truncated: observations.truncated,
    };
    result
}
type ReferenceJoinLookup<'a> = Vec<(usize, &'a [usize])>;
type ReferenceFieldLookup<'a> = Vec<(usize, &'a crate::kir::FieldActionAuthority)>;
fn reference_join_lookup<'a>(
    program: ReferenceFacts<'a>,
    function_index: usize,
    steps: &mut usize,
    max_steps: usize,
) -> Result<(ReferenceJoinLookup<'a>, ReferenceFieldLookup<'a>), Diagnostic> {
    const MAX_METADATA: usize = 1_048_576;
    let masks = program.join_transfers();
    let actions = program.field_actions();
    let mut lookup = Vec::new();
    let mut field_lookup = Vec::new();
    let mut count = 0usize;
    for _ in masks
        .range((function_index, 0)..=(function_index, usize::MAX))
        .map(|_| ())
        .chain(
            actions
                .range((function_index, 0)..=(function_index, usize::MAX))
                .map(|_| ()),
        )
    {
        if *steps >= max_steps {
            return Err(error(
                "R100",
                "reference join index work budget exhausted",
                Span::default(),
            ));
        }
        *steps += 1;
        count += 1;
    }
    if count == 0 {
        return Ok((lookup, field_lookup));
    }
    let mut bytes = count
        .checked_mul(
            std::mem::size_of::<(usize, &[usize])>()
                + std::mem::size_of::<(usize, &crate::kir::FieldActionAuthority)>(),
        )
        .filter(|bytes| *bytes <= MAX_METADATA)
        .ok_or_else(|| {
            error(
                "R105",
                "reference join index budget exceeded",
                Span::default(),
            )
        })?;
    lookup.try_reserve_exact(count).map_err(|_| {
        error(
            "R105",
            "reference join index allocation failed",
            Span::default(),
        )
    })?;
    field_lookup.try_reserve_exact(count).map_err(|_| {
        error(
            "R105",
            "reference field index allocation failed",
            Span::default(),
        )
    })?;
    let mut frames: Vec<std::slice::Iter<'_, crate::ast::Node>> = Vec::new();
    fn push<'a>(
        frames: &mut Vec<std::slice::Iter<'a, crate::ast::Node>>,
        block: &'a Block,
        bytes: &mut usize,
    ) -> Result<(), Diagnostic> {
        if frames.len() == frames.capacity() {
            let capacity = frames.capacity().saturating_mul(2).max(4);
            let total = capacity
                .checked_sub(frames.capacity())
                .and_then(|n| {
                    n.checked_mul(std::mem::size_of::<std::slice::Iter<'a, crate::ast::Node>>())
                })
                .and_then(|n| bytes.checked_add(n))
                .filter(|n| *n <= MAX_METADATA)
                .ok_or_else(|| {
                    error(
                        "R105",
                        "reference join index frame budget exceeded",
                        Span::default(),
                    )
                })?;
            frames
                .try_reserve_exact(capacity - frames.len())
                .map_err(|_| {
                    error(
                        "R105",
                        "reference join index allocation failed",
                        Span::default(),
                    )
                })?;
            *bytes = total;
        }
        frames.push(block.iter());
        Ok(())
    }
    {
        let function = program
            .program()
            .functions
            .get(function_index)
            .ok_or_else(|| error("R010", "invalid source join function", Span::default()))?;
        let mut wanted = masks
            .range((function_index, 0)..=(function_index, usize::MAX))
            .peekable();
        let mut wanted_fields = actions
            .range((function_index, 0)..=(function_index, usize::MAX))
            .peekable();

        push(&mut frames, &function.body, &mut bytes)?;
        let mut ordinal = 0usize;
        while let Some(frame) = frames.last_mut() {
            let Some(node) = frame.next() else {
                frames.pop();
                continue;
            };
            if *steps >= max_steps {
                return Err(error(
                    "R100",
                    "reference join index work budget exhausted",
                    node.span,
                ));
            }
            *steps += 1;
            if let Some(((_, expected), slots)) = wanted.peek()
                && *expected == ordinal
            {
                if !matches!(
                    node.kind,
                    NodeKind::SharedMatch { .. }
                        | NodeKind::If { .. }
                        | NodeKind::VariantMatch { .. }
                ) {
                    return Err(error("R010", "invalid source join index", node.span));
                }
                lookup.push((node as *const crate::ast::Node as usize, slots.as_slice()));
                wanted.next();
            }
            if let Some(((_, expected), authority)) = wanted_fields.peek()
                && *expected == ordinal
            {
                if !matches!(node.kind, NodeKind::FieldAction { record_type, field, action }
                    if record_type == authority.record_type && field == authority.field && action == authority.action)
                {
                    return Err(error(
                        "R010",
                        "invalid source field action index",
                        node.span,
                    ));
                }
                field_lookup.push((node as *const crate::ast::Node as usize, *authority));
                wanted_fields.next();
            }
            ordinal += 1;
            match &node.kind {
                NodeKind::SharedMatch {
                    success_body,
                    failure_body,
                    ..
                } => {
                    push(&mut frames, failure_body, &mut bytes)?;
                    push(&mut frames, success_body, &mut bytes)?;
                }
                NodeKind::VariantMatch { arms, .. } => {
                    for (_, body) in arms.iter().rev() {
                        push(&mut frames, body, &mut bytes)?;
                    }
                }
                NodeKind::If {
                    then_body,
                    else_body,
                } => {
                    push(&mut frames, else_body, &mut bytes)?;
                    push(&mut frames, then_body, &mut bytes)?;
                }
                NodeKind::While { condition, body } => {
                    push(&mut frames, body, &mut bytes)?;
                    push(&mut frames, condition, &mut bytes)?;
                }
                NodeKind::FieldWith { body, .. } | NodeKind::OctetWith { body, .. } => {
                    push(&mut frames, body, &mut bytes)?
                }
                _ => {}
            }
        }
        if wanted.peek().is_some() || wanted_fields.peek().is_some() {
            return Err(error("R010", "missing source join node", function.span));
        }
    }
    if lookup.len() + field_lookup.len() != count {
        return Err(error(
            "R010",
            "missing source join function",
            Span::default(),
        ));
    }
    Ok((lookup, field_lookup))
}
pub(crate) fn reference_preflight(
    program: ReferenceFacts<'_>,
    function: &str,
) -> Result<(), Diagnostic> {
    if program.profile().is_cpu()
        || !program.program.controls.is_empty()
        || program.typed_program.profile.is_cpu()
        || !program.typed_program.controls.is_empty()
        || program.typed_program.functions.iter().any(|function| {
            function.blocks.iter().any(|block| {
                matches!(
                    block.terminator,
                    crate::kir::Terminator::CpuInvoke { .. }
                        | crate::kir::Terminator::CpuFailure { .. }
                ) || block.instructions.iter().any(|instruction| {
                    matches!(instruction.kind, crate::kir::InstructionKind::Cpu(_))
                })
            })
        })
    {
        return Err(error(
            "R010",
            "CPU source execution requires the native CPU runtime; the legacy reference evaluator cannot execute controls",
            Span::default(),
        ));
    }
    if program.profile().is_shared() && program.source_witness().is_none() {
        return Err(error(
            "R010",
            "shared reference execution requires original checked source authority",
            Span::default(),
        ));
    }
    #[cfg(not(all(not(target_family = "wasm"), target_has_atomic = "ptr")))]
    if program.profile().is_shared() {
        return Err(error(
            "R010",
            "shared reference storage is unavailable on this host",
            Span::default(),
        ));
    }
    if program.type_context().has_shared_descriptors() {
        if !program.profile().is_shared() || program.source_witness().is_none() {
            return Err(error(
                "R010",
                "shared reference execution requires original checked source authority",
                Span::default(),
            ));
        }
        #[cfg(not(all(not(target_family = "wasm"), target_has_atomic = "ptr")))]
        return Err(error(
            "R010",
            "shared reference storage is unavailable on this host",
            Span::default(),
        ));
    }
    crate::kir::reject_foreign_calls_in(
        program.typed_program,
        Some(function),
        "reference execution",
    )?;
    if program
        .program
        .functions
        .iter()
        .any(|f| f.name == function && f.kind == FunctionKind::ExternC)
    {
        return Err(Diagnostic::new(
            "F004",
            "reference execution cannot enter an extern C declaration",
            Span::default(),
        ));
    }
    // Legacy owning aggregates keep their existing closed host boundary. The
    // shared source profile uses opaque, context-bound affine host carriers.
    if let Some(signature) = program.signatures.get(function) {
        if signature.result_loans.iter().any(Option::is_some) {
            return Err(error(
                "R106",
                "returned loans cannot cross the host boundary",
                Span::default(),
            ));
        }
        for ty in signature.inputs.iter().chain(&signature.outputs) {
            let ty = ty.data().ok_or_else(|| {
                error(
                    "R010",
                    "control sorts cannot cross the host boundary",
                    Span::default(),
                )
            })?;
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            if program.profile().is_shared() {
                continue;
            }
            if ty != Type::BufferI64
                && !crate::octets::matches_type(program.type_context(), ty, true)
                && !crate::octets::matches_type(program.type_context(), ty, false)
                && program.type_context().executable_owner(ty).unwrap_or(false)
            {
                return Err(error(
                    "R010",
                    "owned record host boundary is unsupported",
                    Span::default(),
                ));
            }
        }
    }
    Ok(())
}
#[allow(clippy::too_many_arguments)]
fn run<'w>(
    program: ReferenceFacts<'_>,
    function: &str,
    args: Vec<Value>,
    limits: &RunLimits,
    writer: Option<ReferenceWriter<'w>>,
    trace: Option<Rc<RefCell<ResourceTrace>>>,
    retire_results: bool,
    observer: Option<&'w mut dyn debug::ExecutionObserver>,
) -> Result<RunResult, Diagnostic> {
    reference_preflight(program, function)?;
    run_preflighted(
        program,
        function,
        args,
        limits,
        writer,
        trace,
        retire_results,
        observer,
    )
}
// The immutable image has already passed reference_preflight before export.
// Other callers must enter through run so host interface checks remain intact.
#[allow(clippy::too_many_arguments)]
fn run_preflighted<'w>(
    program: ReferenceFacts<'_>,
    function: &str,
    args: Vec<Value>,
    limits: &RunLimits,
    writer: Option<ReferenceWriter<'w>>,
    trace: Option<Rc<RefCell<ResourceTrace>>>,
    retire_results: bool,
    observer: Option<&'w mut dyn debug::ExecutionObserver>,
) -> Result<RunResult, Diagnostic> {
    let mut runtime = Runtime {
        active_octet_views: Rc::new(Cell::new(0)),
        loans: Vec::new(),
        program,
        limits,
        steps: 0,
        depth: 0,
        frames: 0,
        output: String::new(),
        output_bytes: 0,
        capture_output: !retire_results,
        writer,
        observer,
        heap: Rc::new(Cell::new(0)),
        record_heap: Arc::new(AtomicUsize::new(0)),
        next_order: Rc::new(Cell::new(1)),
        trace,
        argument_staging_bytes: 0,
        join_moves: Vec::new(),
        field_actions: Vec::new(),
        join_indexed: BTreeSet::new(),
        #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
        shared_schemas: if program.profile().is_shared() {
            program.reference_shared_schemas.prepare(program, limits)?;
            Some(program.reference_shared_schemas.clone())
        } else {
            None
        },
        #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
        shared_imports: Vec::new(),
    };
    let mut inputs = Vec::new();
    inputs
        .try_reserve_exact(args.len())
        .map_err(|_| error("R105", "input staging allocation failed", Span::default()))?;
    for value in args {
        let imported = match value {
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Value::Shared(value) => runtime.import_shared(value, Span::default()),
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Value::Owned(value) => runtime.import_owned(value, Span::default()),
            Value::Octets(value) => {
                if program.type_context().type_definition(&value.id).is_err() {
                    Err(error(
                        "R010",
                        "octet host value belongs to another context",
                        Span::default(),
                    ))
                } else {
                    runtime
                        .allocate_octets(&value.data, value.ty, Span::default())
                        .map(|handle| Operand::Owned(OwnerHandle::Buffer(handle)))
                }
            }
            Value::Buffer(buffer) => runtime
                .allocate(buffer.into_vec(), Span::default())
                .map(|handle| Operand::Owned(OwnerHandle::Buffer(handle))),
            scalar => runtime
                .import_value(scalar, 0, Span::default())
                .map(Operand::Scalar),
        };
        match imported {
            Ok(value) => inputs.push(value),
            Err(diagnostic) => {
                cleanup_owned(&mut inputs, &mut Locals::new(), 0, &mut Vec::new());
                return Err(diagnostic);
            }
        }
    }
    let mut results = match runtime.call(function, &mut inputs, Span::default()) {
        Ok(results) => results,
        Err(diagnostic) => {
            cleanup_owned(&mut inputs, &mut Locals::new(), 0, &mut Vec::new());
            return Err(diagnostic);
        }
    };
    if retire_results {
        cleanup_owned(&mut results, &mut Locals::new(), 0, &mut Vec::new());
        return Ok(RunResult {
            values: Vec::new(),
            output: runtime.output,
            steps: runtime.steps,
        });
    }
    let mut values = Vec::new();
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    let mut host_owners: Vec<Option<OwnedValue>> = Vec::new();
    let preparation = (|| -> Result<(), Diagnostic> {
        #[cfg(test)]
        allocation_free_cleanup_tests::host_results_ready();
        values.try_reserve_exact(results.len()).map_err(|_| {
            error(
                "R105",
                "host result staging allocation failed",
                Span::default(),
            )
        })?;
        #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
        if program.profile().is_shared() {
            host_owners.try_reserve_exact(results.len()).map_err(|_| {
                error(
                    "R105",
                    "host affine result staging allocation failed",
                    Span::default(),
                )
            })?;
            for result in &results {
                let value = if matches!(result, Operand::Owned(OwnerHandle::Record(_))) {
                    Some(OwnedValue {
                        context: program.type_context().clone(),
                        binding: Rc::new(OwnerBinding {
                            ty: result.ty(),
                            value: RefCell::new(None),
                            loan: None,
                            affine: Cell::new(false),
                            temporary: false,
                        }),
                    })
                } else {
                    None
                };
                host_owners.push(value);
            }
        }
        // Validate all owners before the first reservation transfers out. No
        // callbacks or alias creation can intervene between preflight and commit.
        for result in &results {
            match result {
                Operand::Scalar(_) => {}
                Operand::Owned(OwnerHandle::Buffer(buffer))
                    if buffer.mode == ParameterMode::Take
                        && Rc::strong_count(&buffer.storage) == 1 =>
                {
                    let storage = buffer.storage.borrow();
                    if storage.octets.is_some() {
                        program.type_context().type_id_of(storage.ty).map_err(|_| {
                            error("R010", "invalid octet descriptor", Span::default())
                        })?;
                    }
                }
                #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
                Operand::Owned(OwnerHandle::Shared(handle))
                    if handle.mode == ParameterMode::Take && !handle.is_projection() => {}
                #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
                Operand::Owned(OwnerHandle::Record(handle))
                    if program.profile().is_shared() && handle.mode == ParameterMode::Take => {}
                _ => {
                    return Err(error(
                        "R010",
                        "returned owner has an unsupported mode, shape or alias",
                        Span::default(),
                    ));
                }
            }
        }
        Ok(())
    })();
    if let Err(diagnostic) = preparation {
        cleanup_owned(&mut results, &mut Locals::new(), 0, &mut Vec::new());
        return Err(diagnostic);
    }
    for (_index, result) in results.into_iter().enumerate() {
        values.push(match result {
            Operand::Scalar(value) => value,
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Operand::Owned(OwnerHandle::Shared(handle)) => Value::Shared(SharedValue {
                context: program.type_context().clone(),
                handle,
            }),
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Operand::Owned(owner @ OwnerHandle::Record(_)) => {
                let value = host_owners[_index]
                    .take()
                    .expect("preflight affine host shell");
                *value.binding.value.borrow_mut() = Some(owner);
                Value::Owned(value)
            }
            Operand::Owned(OwnerHandle::Buffer(buffer)) => {
                let cell = match Rc::try_unwrap(buffer.storage) {
                    Ok(cell) => cell,
                    Err(_) => unreachable!("preflight output remains unique"),
                };
                let mut storage = cell.into_inner();
                if let Some(data) = storage.octets.take() {
                    Value::Octets(OctetValue {
                        data,
                        ty: storage.ty,
                        id: program
                            .type_context()
                            .type_id_of(storage.ty)
                            .expect("preflight octet descriptor remains valid"),
                    })
                } else {
                    Value::Buffer(OwnedBuffer::from_vec(std::mem::take(&mut storage.values)))
                }
            }
            _ => unreachable!("preflight output remains supported"),
        });
    }
    Ok(RunResult {
        values,
        output: runtime.output,
        steps: runtime.steps,
    })
}

struct OctetExtent {
    origin: Rc<RefCell<BufferStorage>>,
    start: usize,
    end: usize,
    active: Rc<Cell<usize>>,
}
struct BufferStorage {
    view: Option<OctetExtent>,
    values: Vec<i64>,
    octets: Option<crate::octets::Data>,
    ty: Type,
    heap: Rc<Cell<usize>>,
    bytes: usize,
    owner_order: Cell<u64>,
    next_order: Rc<Cell<u64>>,
    trace: Option<Rc<RefCell<ResourceTrace>>>,
}
impl Drop for BufferStorage {
    fn drop(&mut self) {
        if let Some(view) = &self.view {
            view.active.set(
                view.active
                    .get()
                    .checked_sub(1)
                    .expect("octet view accounting"),
            );
            return;
        }
        self.heap.set(
            self.heap
                .get()
                .checked_sub(self.bytes)
                .expect("heap accounting"),
        );
        if let Some(trace) = &self.trace {
            trace.borrow_mut().released(self.bytes);
        }
    }
}
#[derive(Clone)]
struct BufferHandle {
    storage: Rc<RefCell<BufferStorage>>,
    mode: ParameterMode,
}
// These handles are internal aliases. Only the sealed source/KIR certificate
// authorizes their use; cloning a handle never produces a source owner.
#[derive(Clone)]
struct OwnerRecordHandle {
    storage: Rc<RefCell<OwnerRecordStorage>>,
    mode: ParameterMode,
}
struct OwnerRecordStorage {
    active_variant: Option<usize>,
    // Private teardown continuation. Source execution never installs this link.
    // It reuses already allocated storage instead of growing a cleanup worklist.
    cleanup_parent: Option<Rc<RefCell<OwnerRecordStorage>>>,
    ty: Type,
    fields: Vec<OwnerField>,
    owner_order: u64,
    revision: u64,
    _reservation: RecordReservation,
}
#[derive(Clone)]
enum OwnerField {
    Present(Operand),
    Hole,
}
impl Drop for OwnerRecordStorage {
    fn drop(&mut self) {
        while let Some(field) = self.fields.pop() {
            if let OwnerField::Present(Operand::Owned(OwnerHandle::Record(handle))) = field {
                drain_record(handle.storage);
            }
        }
    }
}
/// Reverse field order with constant host stack and no allocator calls. A child
/// is removed before it holds its suspended parent, so continuation links never
/// create a cycle. Aliased children remain alive for their actual last reference.
fn drain_record(mut current: Rc<RefCell<OwnerRecordStorage>>) {
    if Rc::strong_count(&current) != 1 {
        return;
    }
    loop {
        let field = current.borrow_mut().fields.pop();
        match field {
            Some(OwnerField::Present(Operand::Owned(OwnerHandle::Record(child)))) => {
                if Rc::strong_count(&child.storage) == 1 {
                    child.storage.borrow_mut().cleanup_parent = Some(current);
                    current = child.storage;
                }
            }
            Some(_) => {}
            None => {
                let parent = current.borrow_mut().cleanup_parent.take();
                // This destructor sees empty fields and an empty continuation.
                drop(current);
                match parent {
                    Some(next) => current = next,
                    None => return,
                }
            }
        }
    }
}

/// Retire guest obligations, not private Rc aliases. Record continuation slots
/// make this drain iterative and allocation-free even after a failed budget.
fn retire_owner(owner: OwnerHandle) {
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    if let OwnerHandle::Shared(handle) = &owner {
        handle.retire();
        return;
    }
    let OwnerHandle::Record(record) = owner else {
        return;
    };
    let mut current = record.storage;
    loop {
        let field = current.borrow_mut().fields.pop();
        match field {
            Some(OwnerField::Present(Operand::Owned(OwnerHandle::Record(child)))) => {
                child.storage.borrow_mut().cleanup_parent = Some(current);
                current = child.storage;
            }
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Some(OwnerField::Present(Operand::Owned(OwnerHandle::Shared(handle)))) => {
                handle.retire()
            }
            Some(_) => {}
            None => {
                let parent = current.borrow_mut().cleanup_parent.take();
                drop(current);
                match parent {
                    Some(next) => current = next,
                    None => return,
                }
            }
        }
    }
}
#[derive(Clone)]
enum OwnerHandle {
    Buffer(BufferHandle),
    Record(OwnerRecordHandle),
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    Shared(SharedHandle),
}
impl OwnerHandle {
    fn ty(&self) -> Type {
        match self {
            Self::Buffer(h) => h.storage.borrow().ty,
            Self::Record(h) => h.storage.borrow().ty,
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Self::Shared(h) => h.ty,
        }
    }
    fn mode(&self) -> ParameterMode {
        match self {
            Self::Buffer(h) => h.mode,
            Self::Record(h) => h.mode,
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Self::Shared(h) => h.mode,
        }
    }
    fn set_mode(&mut self, mode: ParameterMode) {
        match self {
            Self::Buffer(h) => h.mode = mode,
            Self::Record(h) => h.mode = mode,
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Self::Shared(h) => h.mode = mode,
        }
    }
    fn order(&self) -> u64 {
        match self {
            Self::Buffer(h) => h.storage.borrow().owner_order.get(),
            Self::Record(h) => h.storage.borrow().owner_order,
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Self::Shared(h) => h.order(),
        }
    }
}

// Controls never enter Value. Deferred references share a binding, not affine
// authority; a move tombstones that binding before publishing its replacement.
struct LoanControl {
    root: (u8, usize),
    path: Vec<usize>,
    // Weak storage never extends owner lifetime or grants cleanup authority.
    target: LoanTarget,
    // Conservative quota charge only; live target storage decides aliasing.
    footprint_nodes: usize,
    extra_bytes: usize,
    mode: Cell<ParameterMode>,
    parent: Option<Rc<LoanControl>>,
    children: Cell<usize>,
    active: Cell<bool>,
    auto_end: Cell<bool>,
    order: u64,
}
fn owner_view_metadata(handle: &OwnerHandle) -> usize {
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    if let OwnerHandle::Shared(handle) = handle {
        return handle.metadata_bytes();
    }
    let _ = handle;
    0
}
impl LoanControl {
    fn finish(&self) {
        if self.active.replace(false)
            && let Some(parent) = &self.parent
        {
            parent.children.set(parent.children.get() - 1);
            if parent.children.get() == 0 && parent.auto_end.get() {
                parent.finish();
            }
        }
    }
    fn end(&self, span: Span) -> Result<(), Diagnostic> {
        if self.children.get() != 0 {
            return Err(error("R106", "cannot end a view with live children", span));
        }
        self.finish();
        Ok(())
    }
}
impl Drop for LoanControl {
    fn drop(&mut self) {
        self.finish();
    }
}
enum LoanTarget {
    Buffer(Weak<RefCell<BufferStorage>>),
    Record(Weak<RefCell<OwnerRecordStorage>>),
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    Shared(SharedTarget),
}
impl LoanTarget {
    fn new(handle: &OwnerHandle) -> Self {
        match handle {
            OwnerHandle::Buffer(buffer) => Self::Buffer(Rc::downgrade(&buffer.storage)),
            OwnerHandle::Record(record) => Self::Record(Rc::downgrade(&record.storage)),
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            OwnerHandle::Shared(handle) => Self::Shared(handle.loan_target()),
        }
    }
    fn contains(
        &self,
        identity: (u8, usize),
        span: Span,
        work: &mut OwnerWork<'_>,
    ) -> Result<bool, Diagnostic> {
        let target = match self {
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            Self::Shared(target) => return Ok(target.contains(identity)),
            Self::Buffer(storage) => OwnerHandle::Buffer(BufferHandle {
                storage: storage
                    .upgrade()
                    .ok_or_else(|| error("R106", "loan target storage has ended", span))?,
                mode: ParameterMode::In,
            }),
            Self::Record(storage) => OwnerHandle::Record(OwnerRecordHandle {
                storage: storage
                    .upgrade()
                    .ok_or_else(|| error("R106", "loan target storage has ended", span))?,
                mode: ParameterMode::In,
            }),
        };
        owner_contains_identity(&target, identity, 0, span, work)
    }
}
// Field take/init/replace changes physical membership without changing a loan's
// logical root/path. Inspect live storage, not the entry-time footprint. This
// bounded walk allocates nothing and skips holes, never detached owners.
fn owner_contains_identity(
    root: &OwnerHandle,
    identity: (u8, usize),
    depth: usize,
    span: Span,
    work: &mut OwnerWork<'_>,
) -> Result<bool, Diagnostic> {
    work.tick(span)?;
    if owner_identity(root) == identity {
        return Ok(true);
    }
    if let OwnerHandle::Record(record) = root {
        if depth >= 128 {
            return Err(error("R105", "loan footprint depth exceeded", span));
        }
        let storage = record.storage.borrow();
        for field in &storage.fields {
            work.tick(span)?;
            match field {
                OwnerField::Present(Operand::Owned(child)) => {
                    if owner_contains_identity(child, identity, depth + 1, span, work)? {
                        return Ok(true);
                    }
                }
                OwnerField::Hole | OwnerField::Present(Operand::Scalar(_)) => {}
                OwnerField::Present(Operand::Reference(_) | Operand::Retired(_)) => {
                    return Err(error("R106", "deferred owner field reference", span));
                }
            }
        }
    }
    Ok(false)
}
fn owner_identity(handle: &OwnerHandle) -> (u8, usize) {
    match handle {
        OwnerHandle::Buffer(h) => (0, Rc::as_ptr(&h.storage) as usize),
        OwnerHandle::Record(h) => (1, Rc::as_ptr(&h.storage) as usize),
        #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
        OwnerHandle::Shared(h) => (2, h.identity()),
    }
}
fn operand_loan(value: &Operand) -> Option<&Rc<LoanControl>> {
    match value {
        Operand::Reference(binding) => binding.loan.as_ref(),
        _ => None,
    }
}
struct OwnerBinding {
    ty: Type,
    value: RefCell<Option<OwnerHandle>>,
    loan: Option<Rc<LoanControl>>,
    affine: Cell<bool>,
    temporary: bool,
}
type Binding = Rc<OwnerBinding>;
fn bind_owner(handle: OwnerHandle) -> Binding {
    Rc::new(OwnerBinding {
        ty: handle.ty(),
        value: RefCell::new(Some(handle)),
        loan: None,
        temporary: false,
        affine: Cell::new(false),
    })
}
#[derive(Clone)]
enum Operand {
    Scalar(Value),
    Owned(OwnerHandle),
    Reference(Binding),
    // Consumed guard storage, never an initialized language value.
    Retired(Type),
}
impl Operand {
    fn ty(&self) -> Type {
        match self {
            Self::Scalar(value) => value.ty(),
            Self::Owned(handle) => handle.ty(),
            Self::Reference(binding) => binding.ty,
            Self::Retired(ty) => *ty,
        }
    }
}
type Locals = BTreeMap<String, Operand>;
type CallFrame = (Vec<Operand>, Locals, Vec<Option<Binding>>);

fn next_ownership_order(next: &Cell<u64>, span: Span) -> Result<u64, Diagnostic> {
    let order = next.get();
    if order == 0 {
        return Err(error("R105", "ownership order exhausted", span));
    }
    next.set(order.checked_add(1).unwrap_or(0));
    Ok(order)
}

fn cleanup_owned(
    stack: &mut [Operand],
    locals: &mut Locals,
    floor: u64,
    deferred: &mut Vec<OwnerHandle>,
) {
    // Reverse acquisition order is a topological child-before-parent order.
    // Existing containers supply the worklist even after allocator failure.
    loop {
        let selected = stack
            .iter()
            .chain(locals.values())
            .filter_map(operand_loan)
            .filter(|loan| loan.active.get() && loan.order >= floor && loan.children.get() == 0)
            .map(|loan| loan.order)
            .max();
        let Some(order) = selected else { break };
        for value in stack.iter_mut().chain(locals.values_mut()) {
            if let Operand::Reference(binding) = value
                && let Some(loan) = &binding.loan
                && loan.order == order
            {
                loan.finish();
                binding.value.borrow_mut().take();
            }
        }
    }
    for value in stack.iter().chain(locals.values()) {
        if let Operand::Reference(binding) = value
            && binding
                .loan
                .as_ref()
                .is_some_and(|loan| loan.order >= floor && !loan.active.get())
        {
            binding.value.borrow_mut().take();
        }
    }
    fn eligible(value: &Operand, floor: u64) -> Option<u64> {
        let order = match value {
            Operand::Owned(handle) if handle.mode() == ParameterMode::Take => handle.order(),
            Operand::Reference(binding) => {
                let value = binding.value.borrow();
                let handle = value.as_ref()?;
                if handle.mode() != ParameterMode::Take {
                    return None;
                }
                handle.order()
            }
            _ => return None,
        };
        (order >= floor).then_some(order)
    }
    fn take(value: &mut Operand) -> Option<OwnerHandle> {
        let ty = value.ty();
        match std::mem::replace(value, Operand::Retired(ty)) {
            Operand::Owned(handle) => Some(handle),
            Operand::Reference(binding) => binding.value.borrow_mut().take(),
            _ => unreachable!("cleanup selects only live ownership operands"),
        }
    }
    // Cleanup runs after a failed work/allocation budget as well. Selecting from
    // existing containers uses no new capacity. Drain equal events in one pass
    // so aliases do not multiply the scans: O(distinct events * operands),
    // bounded by admitted owners, stack, locals and call guards.
    loop {
        let mut selected: Option<u64> = None;
        for handle in deferred.iter() {
            let order = handle.order();
            if order >= floor && selected.is_none_or(|previous| order > previous) {
                selected = Some(order);
            }
        }
        for value in stack.iter().chain(locals.values()) {
            if let Some(order) = eligible(value, floor)
                && selected.is_none_or(|previous| order > previous)
            {
                selected = Some(order);
            }
        }
        let Some(order) = selected else {
            return;
        };
        // retain drops matching guards in their previous stable order and
        // compacts once; repeated remove would make alias-heavy drains quadratic.
        deferred.retain(|handle| {
            if handle.order() == order {
                retire_owner(handle.clone());
                false
            } else {
                true
            }
        });
        for value in stack.iter_mut().chain(locals.values_mut()) {
            if eligible(value, floor) == Some(order)
                && let Some(handle) = take(value)
            {
                retire_owner(handle);
            }
        }
    }
}

/// A failed projection's body has already drained its new owners. If it filled
/// the vector, reuse a scalar/retired/aliased-reference slot in that inert error
/// stack. Existing affine temporaries stay untouched and no capacity is grown.
fn restore_projection_guard(stack: &mut Vec<Operand>, receiver: Operand) {
    if stack.len() < stack.capacity() {
        stack.push(receiver);
        return;
    }
    let slot = stack
        .iter_mut()
        .find(|value| match value {
            Operand::Scalar(_) | Operand::Retired(_) => true,
            Operand::Reference(binding) => Rc::strong_count(binding) > 1,
            Operand::Owned(handle) => handle.mode() != ParameterMode::Take,
        })
        .expect("verified projection retains its view slot or space from consuming it");
    *slot = receiver;
}

fn owner_snapshot(value: &Operand, span: Span) -> Result<OwnerHandle, Diagnostic> {
    match value {
        Operand::Owned(handle) => Ok(handle.clone()),
        Operand::Reference(binding) => {
            if binding.loan.as_ref().is_some_and(|loan| !loan.active.get()) {
                return Err(error("R106", "view control has ended", span));
            }
            let mut handle = binding
                .value
                .borrow()
                .as_ref()
                .cloned()
                .ok_or_else(|| error("R010", "owner binding was moved or dropped", span))?;
            if let Some(loan) = &binding.loan {
                handle.set_mode(loan.mode.get());
            }
            Ok(handle)
        }
        _ => Err(error("R010", "owner operand required", span)),
    }
}
fn permit_mode(handle: &OwnerHandle, mode: ParameterMode, span: Span) -> Result<(), Diagnostic> {
    if mode == ParameterMode::Take && handle.mode() != ParameterMode::Take {
        return Err(error(
            "R106",
            "borrowed owner cannot be consumed or escape",
            span,
        ));
    }
    if mode == ParameterMode::InOut && handle.mode() == ParameterMode::In {
        return Err(error(
            "R106",
            "shared owner cannot be mutably accessed",
            span,
        ));
    }
    Ok(())
}

struct OwnerWork<'a> {
    steps: &'a mut usize,
    max_steps: usize,
    staging_bytes: usize,
    max_staging_bytes: usize,
}
impl OwnerWork<'_> {
    fn tick(&mut self, span: Span) -> Result<(), Diagnostic> {
        if *self.steps >= self.max_steps {
            return Err(error("R100", "ownership traversal budget exhausted", span));
        }
        *self.steps += 1;
        Ok(())
    }
    fn reserve<T>(&mut self, values: &mut Vec<T>, span: Span) -> Result<(), Diagnostic> {
        if values.len() == values.capacity() {
            let capacity = values.capacity().saturating_mul(2).max(4);
            let bytes = capacity
                .checked_sub(values.capacity())
                .and_then(|n| n.checked_mul(std::mem::size_of::<T>()))
                .and_then(|n| self.staging_bytes.checked_add(n))
                .filter(|n| *n <= self.max_staging_bytes)
                .ok_or_else(|| error("R105", "ownership staging byte budget exhausted", span))?;
            values
                .try_reserve_exact(capacity - values.len())
                .map_err(|_| error("R105", "ownership staging allocation failed", span))?;
            self.staging_bytes = bytes;
        }
        Ok(())
    }
}
// A staged traversal contains only aliases, never new language owners. All
// allocation, work and uniqueness checks happen before field publication.
struct OwnerTree {
    buffers: Vec<BufferHandle>,
    records: Vec<OwnerRecordHandle>,
    identities: Vec<(u8, usize)>,
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    shared: Vec<SharedHandle>,
}
fn owner_tree(
    root: &OwnerHandle,
    complete: bool,
    required_mode: ParameterMode,
    span: Span,
    work: &mut OwnerWork<'_>,
) -> Result<OwnerTree, Diagnostic> {
    let mut tree = OwnerTree {
        buffers: Vec::new(),
        records: Vec::new(),
        identities: Vec::new(),
        #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
        shared: Vec::new(),
    };
    let mut pending = Vec::new();
    work.reserve(&mut pending, span)?;
    pending.push(root.clone());
    while let Some(handle) = pending.pop() {
        work.tick(span)?;
        permit_mode(&handle, required_mode, span)?;
        work.reserve(&mut tree.identities, span)?;
        match handle {
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            OwnerHandle::Shared(handle) => {
                tree.identities.push((2, handle.identity()));
                work.reserve(&mut tree.shared, span)?;
                tree.shared.push(handle);
            }
            OwnerHandle::Buffer(buffer) => {
                if tree.buffers.len() >= 4096 {
                    return Err(error("R105", "owner leaf budget exceeded", span));
                }
                tree.identities
                    .push((0, Rc::as_ptr(&buffer.storage) as usize));
                work.reserve(&mut tree.buffers, span)?;
                tree.buffers.push(buffer);
            }
            OwnerHandle::Record(record) => {
                tree.identities
                    .push((1, Rc::as_ptr(&record.storage) as usize));
                let storage = record.storage.borrow();
                for field in storage.fields.iter().rev() {
                    work.tick(span)?;
                    match field {
                        OwnerField::Present(Operand::Owned(child)) => {
                            work.reserve(&mut pending, span)?;
                            pending.push(child.clone());
                        }
                        OwnerField::Present(Operand::Scalar(_)) => {}
                        OwnerField::Hole if !complete => {}
                        OwnerField::Hole => {
                            return Err(error("R106", "complete incoming owner required", span));
                        }
                        OwnerField::Present(Operand::Reference(_) | Operand::Retired(_)) => {
                            return Err(error("R106", "deferred owner field reference", span));
                        }
                    }
                }
                drop(storage);
                work.reserve(&mut tree.records, span)?;
                tree.records.push(record);
            }
        }
    }
    for _ in 0..tree
        .identities
        .len()
        .saturating_mul(tree.identities.len().max(1).ilog2() as usize + 2)
    {
        work.tick(span)?;
    }
    tree.identities.sort_unstable();
    if tree.identities.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(error("R106", "duplicate incoming owner", span));
    }
    Ok(tree)
}
fn distinct_owner_trees(
    incoming: &OwnerTree,
    parent: &OwnerTree,
    span: Span,
    work: &mut OwnerWork<'_>,
) -> Result<(), Diagnostic> {
    let mut left = 0;
    let mut right = 0;
    while left < incoming.identities.len() && right < parent.identities.len() {
        work.tick(span)?;
        match incoming.identities[left].cmp(&parent.identities[right]) {
            std::cmp::Ordering::Less => left += 1,
            std::cmp::Ordering::Greater => right += 1,
            std::cmp::Ordering::Equal => {
                return Err(error("R106", "incoming owner aliases parent storage", span));
            }
        }
    }
    Ok(())
}
impl OwnerTree {
    fn adopt_event(&self, event: u64) {
        #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
        for handle in &self.shared {
            handle.set_order(event);
        }
        for buffer in &self.buffers {
            buffer.storage.borrow().owner_order.set(event);
        }
        for record in &self.records {
            record.storage.borrow_mut().owner_order = event;
        }
    }
}
#[derive(Clone, Copy)]
enum RekeyGrouping {
    Packed,
    Independent,
}
// Preflight every leaf, group, reservation and order interval before mutation.
fn rekey_owners(
    roots: &[OwnerHandle],
    next: &Cell<u64>,
    span: Span,
    work: &mut OwnerWork<'_>,
) -> Result<u64, Diagnostic> {
    rekey_owner_groups(roots, next, span, work, RekeyGrouping::Packed)
}
fn rekey_owner_groups(
    roots: &[OwnerHandle],
    next: &Cell<u64>,
    span: Span,
    work: &mut OwnerWork<'_>,
    grouping: RekeyGrouping,
) -> Result<u64, Diagnostic> {
    let mut pending = Vec::new();
    let mut buffers = Vec::new();
    let mut records = Vec::new();
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    let mut shared = Vec::new();
    let mut identities = Vec::new();
    let mut groups = Vec::new(); // leaf count, root-event flag, first/last order
    for root in roots {
        work.reserve(&mut groups, span)?;
        groups.push((0usize, matches!(root, OwnerHandle::Record(_)), 0u64, 0u64));
    }
    if matches!(grouping, RekeyGrouping::Packed) {
        if groups.is_empty() {
            work.reserve(&mut groups, span)?;
            groups.push((0, true, 0, 0));
        }
        groups.truncate(1);
        groups[0].1 = true;
    }
    for (index, root) in roots.iter().enumerate().rev() {
        work.reserve(&mut pending, span)?;
        pending.push((
            root.clone(),
            if matches!(grouping, RekeyGrouping::Packed) {
                0
            } else {
                index
            },
        ));
    }
    while let Some((handle, group)) = pending.pop() {
        work.tick(span)?;
        permit_mode(&handle, ParameterMode::Take, span)?;
        match handle {
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            OwnerHandle::Shared(handle) => {
                work.reserve(&mut identities, span)?;
                identities.push(handle.identity());
                work.reserve(&mut shared, span)?;
                shared.push((handle, group));
                groups[group].0 += 1;
            }
            OwnerHandle::Buffer(handle) => {
                if buffers.len() >= 4096 {
                    return Err(error("R105", "owner leaf budget exceeded", span));
                }
                work.reserve(&mut identities, span)?;
                identities.push(Rc::as_ptr(&handle.storage) as usize);
                work.reserve(&mut buffers, span)?;
                buffers.push((handle, group));
                groups[group].0 += 1;
            }
            OwnerHandle::Record(handle) => {
                work.reserve(&mut identities, span)?;
                identities.push(Rc::as_ptr(&handle.storage) as usize);
                let storage = handle.storage.borrow();
                for field in storage.fields.iter().rev() {
                    work.tick(span)?;
                    match field {
                        OwnerField::Present(Operand::Owned(child)) => {
                            work.reserve(&mut pending, span)?;
                            pending.push((child.clone(), group));
                        }
                        OwnerField::Present(Operand::Scalar(_)) | OwnerField::Hole => {}
                        OwnerField::Present(Operand::Reference(_) | Operand::Retired(_)) => {
                            return Err(error(
                                "R106",
                                "record contains a deferred owner reference",
                                span,
                            ));
                        }
                    }
                }
                drop(storage);
                work.reserve(&mut records, span)?;
                records.push((handle, group));
            }
        }
    }
    for _ in 0..identities
        .len()
        .saturating_mul(identities.len().max(1).ilog2() as usize + 2)
    {
        work.tick(span)?;
    }
    identities.sort_unstable();
    if identities.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(error("R106", "duplicate owner leaf", span));
    }
    let mut first = next.get();
    if first == 0 {
        return Err(error("R105", "ownership order exhausted", span));
    }
    for group in &mut groups {
        work.tick(span)?;
        let count = group.0 as u64 + u64::from(group.1);
        let last = first
            .checked_add(count.saturating_sub(1))
            .filter(|_| count != 0 && first != 0)
            .ok_or_else(|| error("R105", "ownership order exhausted", span))?;
        group.2 = first;
        group.3 = last;
        first = last.checked_add(1).unwrap_or(0);
    }
    // Commit is infallible. Each independent result has its own event; a packed
    // object's nested fields share one event and reverse declaration order.
    next.set(first);
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    for (handle, group) in shared {
        handle.set_order(groups[group].2);
        groups[group].2 = groups[group].2.checked_add(1).unwrap_or(0);
    }
    for (buffer, group) in buffers {
        buffer.storage.borrow().owner_order.set(groups[group].2);
        groups[group].2 = groups[group].2.checked_add(1).unwrap_or(0);
    }
    for (record, group) in records {
        record.storage.borrow_mut().owner_order = groups[group].3;
    }
    Ok(groups.last().map_or(0, |group| group.3))
}
fn prepare_owner(
    value: Operand,
    mode: ParameterMode,
    next: &Cell<u64>,
    span: Span,
    work: Option<&mut OwnerWork<'_>>,
) -> Result<OwnerHandle, Diagnostic> {
    if mode == ParameterMode::Take && operand_loan(&value).is_some() {
        return Err(error("R106", "view cannot be consumed as an owner", span));
    }
    let mut handle = owner_snapshot(&value, span)?;
    permit_mode(&handle, mode, span)?;
    if mode == ParameterMode::Take {
        match &handle {
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            OwnerHandle::Shared(handle) => handle.set_order(next_ownership_order(next, span)?),
            OwnerHandle::Buffer(buffer) => {
                let order = next_ownership_order(next, span)?;
                buffer.storage.borrow().owner_order.set(order);
            }
            OwnerHandle::Record(_) => {
                let work = work.ok_or_else(|| {
                    error("R010", "record move needs runtime work authority", span)
                })?;
                rekey_owners(std::slice::from_ref(&handle), next, span, work)?;
            }
        }
        if let Operand::Reference(binding) = value {
            binding.value.borrow_mut().take();
        }
    }
    handle.set_mode(mode);
    Ok(handle)
}
fn buffer_argument(
    value: Operand,
    mode: ParameterMode,
    span: Span,
) -> Result<BufferHandle, Diagnostic> {
    let handle = owner_snapshot(&value, span)?;
    let OwnerHandle::Buffer(buffer) = &handle else {
        return Err(error("R010", "buffer operand required", span));
    };
    if buffer.storage.borrow().ty != Type::BufferI64 {
        return Err(error("R010", "buffer operand required", span));
    }
    let next = buffer.storage.borrow().next_order.clone();
    match prepare_owner(value, mode, &next, span, None)? {
        OwnerHandle::Buffer(buffer) => Ok(buffer),
        _ => unreachable!(),
    }
}
fn operand_pop(stack: &mut Vec<Operand>, span: Span) -> Result<Operand, Diagnostic> {
    stack
        .pop()
        .ok_or_else(|| error("R010", "operand stack underflow", span))
}
#[inline(never)]
fn boolean_pop(stack: &mut Vec<Operand>, span: Span) -> Result<bool, Diagnostic> {
    boolean(scalar_pop(stack, span)?, span)
}
fn scalar_pop(stack: &mut Vec<Operand>, span: Span) -> Result<Value, Diagnostic> {
    match operand_pop(stack, span)? {
        Operand::Scalar(v) => Ok(v),
        _ => Err(error("R010", "scalar operand required", span)),
    }
}
fn index_pop(stack: &mut Vec<Operand>, span: Span) -> Result<i64, Diagnostic> {
    match scalar_pop(stack, span)? {
        Value::I64(v) => Ok(v),
        _ => Err(error("R010", "i64 operand required", span)),
    }
}

struct Runtime<'a, 'w> {
    active_octet_views: Rc<Cell<usize>>,
    loans: Vec<Weak<LoanControl>>,
    program: ReferenceFacts<'a>,
    limits: &'a RunLimits,
    steps: usize,
    depth: usize,
    frames: usize,
    output: String,
    output_bytes: usize,
    capture_output: bool,
    writer: Option<ReferenceWriter<'w>>,
    observer: Option<&'w mut dyn debug::ExecutionObserver>,
    heap: Rc<Cell<usize>>,
    record_heap: Arc<AtomicUsize>,
    next_order: Rc<Cell<u64>>,
    trace: Option<Rc<RefCell<ResourceTrace>>>,
    argument_staging_bytes: usize,
    join_moves: ReferenceJoinLookup<'a>,
    field_actions: ReferenceFieldLookup<'a>,
    join_indexed: BTreeSet<usize>,
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    shared_schemas: Option<SharedSchemaCache>,
    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
    shared_imports: Vec<shared::SharedImport>,
}
impl Runtime<'_, '_> {
    fn check_access(
        &mut self,
        value: &Operand,
        mode: ParameterMode,
        suffix: &[usize],
        span: Span,
    ) -> Result<(), Diagnostic> {
        let handle = owner_snapshot(value, span)?;
        permit_mode(&handle, mode, span)?;
        if mode == ParameterMode::Take && operand_loan(value).is_some() {
            return Err(error("R106", "view cannot be consumed as an owner", span));
        }
        let actor = operand_loan(value);
        let root = actor.map_or(owner_identity(&handle), |loan| loan.root);
        let prefix = actor.map_or(&[][..], |loan| loan.path.as_slice());
        let total = prefix
            .len()
            .checked_add(suffix.len())
            .filter(|n| *n <= 128)
            .ok_or_else(|| error("R105", "loan path depth exceeded", span))?;
        let step = |index: usize| {
            if index < prefix.len() {
                prefix[index]
            } else {
                suffix[index - prefix.len()]
            }
        };
        for weak in &self.loans {
            if self.steps >= self.limits.max_steps {
                return Err(error(
                    "R100",
                    "loan access traversal budget exhausted",
                    span,
                ));
            }
            self.steps += 1;
            let Some(loan) = weak.upgrade() else { continue };
            if !loan.active.get() {
                continue;
            }
            let mut ancestor = actor.map(Rc::as_ref);
            let mut authorized = false;
            while let Some(current) = ancestor {
                if self.steps >= self.limits.max_steps {
                    return Err(error(
                        "R100",
                        "loan ancestor traversal budget exhausted",
                        span,
                    ));
                }
                self.steps += 1;
                if std::ptr::eq(current, loan.as_ref()) {
                    authorized = true;
                    break;
                }
                ancestor = current.parent.as_deref();
            }
            if authorized {
                continue;
            }
            let overlap = if loan.root == root {
                let scan = total.min(loan.path.len());
                self.steps = self
                    .steps
                    .checked_add(scan)
                    .filter(|steps| *steps <= self.limits.max_steps)
                    .ok_or_else(|| {
                        error("R100", "loan footprint traversal budget exhausted", span)
                    })?;
                (0..scan).all(|index| step(index) == loan.path[index])
            } else {
                let mut work = OwnerWork {
                    steps: &mut self.steps,
                    max_steps: self.limits.max_steps,
                    staging_bytes: 0,
                    max_staging_bytes: 0,
                };
                loan.target
                    .contains(owner_identity(&handle), span, &mut work)?
            };
            if overlap && (mode != ParameterMode::In || loan.mode.get() != ParameterMode::In) {
                return Err(error("R106", "access overlaps a suspended loan", span));
            }
        }
        Ok(())
    }
    fn create_view(
        &mut self,
        value: &Operand,
        suffix: &[usize],
        mode: ParameterMode,
        temporary: bool,
        span: Span,
    ) -> Result<Binding, Diagnostic> {
        if !matches!(mode, ParameterMode::In | ParameterMode::InOut) {
            return Err(error(
                "R106",
                "view requires shared or exclusive borrowing permission",
                span,
            ));
        }
        self.check_access(value, mode, suffix, span)?;
        let (root, mut path, parent) = if let Some(loan) = operand_loan(value) {
            let mut path = Vec::new();
            path.try_reserve_exact(loan.path.len() + suffix.len())
                .map_err(|_| error("R105", "loan path allocation failed", span))?;
            path.extend_from_slice(&loan.path);
            (loan.root, path, Some(loan.clone()))
        } else {
            (
                owner_identity(&owner_snapshot(value, span)?),
                Vec::new(),
                None,
            )
        };
        let mut ancestor = parent.as_deref();
        let mut depth = 0usize;
        while let Some(loan) = ancestor {
            self.tick(span)?;
            depth += 1;
            if depth >= 128 {
                return Err(error("R105", "loan parent depth exceeded", span));
            }
            ancestor = loan.parent.as_deref();
        }
        path.try_reserve_exact(suffix.len())
            .map_err(|_| error("R105", "loan path allocation failed", span))?;
        path.extend_from_slice(suffix);
        let mut target = owner_snapshot(value, span)?;
        for &field in suffix {
            self.tick(span)?;
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            if let OwnerHandle::Shared(handle) = &target {
                target = OwnerHandle::Shared(self.shared_view_step(handle, field, span)?);
                continue;
            }
            let OwnerHandle::Record(record) = &target else {
                return Err(error("R106", "loan path requires a nominal record", span));
            };
            let context = self.program.type_context();
            let crate::type_context::TypeDefinition::Record { fields, .. } = context
                .definition_of(target.ty())
                .map_err(|_| error("R106", "invalid nominal loan path", span))?
            else {
                return Err(error("R106", "loan path requires a nominal record", span));
            };
            let ty = fields
                .get(field)
                .and_then(|field| context.ground_type(field.ty).ok())
                .ok_or_else(|| error("R106", "invalid nominal loan field", span))?;
            let child = match record.storage.borrow().fields.get(field) {
                Some(OwnerField::Present(Operand::Owned(child))) if child.ty() == ty => {
                    child.clone()
                }
                _ => {
                    return Err(error(
                        "R106",
                        "loan requires an initialized owner-bearing field",
                        span,
                    ));
                }
            };
            target = child;
        }
        target.set_mode(mode);
        let staging_limit = 1_048_576usize.saturating_sub(self.argument_staging_bytes);
        let mut work = OwnerWork {
            steps: &mut self.steps,
            max_steps: self.limits.max_steps,
            staging_bytes: 0,
            max_staging_bytes: staging_limit,
        };
        let tree = owner_tree(&target, true, mode, span, &mut work)?;
        self.loans.retain(|loan| loan.strong_count() != 0);
        if self.loans.len() >= self.limits.max_stack_values.min(4096) {
            return Err(error("R105", "live loan control budget exceeded", span));
        }
        let retained_bytes = self
            .loans
            .iter()
            .filter_map(Weak::upgrade)
            .try_fold(0usize, |total, loan| {
                total
                    .checked_add(
                        std::mem::size_of::<LoanControl>() + std::mem::size_of::<OwnerBinding>(),
                    )
                    .and_then(|n| {
                        n.checked_add(loan.path.len().checked_mul(std::mem::size_of::<usize>())?)
                    })
                    .and_then(|n| {
                        n.checked_add(loan.footprint_nodes.checked_mul(std::mem::size_of::<(
                            u8,
                            usize,
                        )>(
                        ))?)
                    })
                    .and_then(|n| n.checked_add(loan.extra_bytes))
            })
            .and_then(|n| {
                tree.identities
                    .len()
                    .checked_mul(std::mem::size_of::<(u8, usize)>())
                    .and_then(|bytes| n.checked_add(bytes))
            })
            .and_then(|n| {
                path.len()
                    .checked_mul(std::mem::size_of::<usize>())
                    .and_then(|bytes| n.checked_add(bytes))
            })
            .and_then(|n| n.checked_add(256))
            .and_then(|n| n.checked_add(owner_view_metadata(&target)))
            .filter(|n| *n <= 1_048_576)
            .ok_or_else(|| error("R105", "loan control metadata budget exceeded", span))?;
        let _ = retained_bytes;
        self.loans
            .try_reserve(1)
            .map_err(|_| error("R105", "loan control allocation failed", span))?;
        let order = next_ownership_order(&self.next_order, span)?;
        if parent
            .as_ref()
            .is_some_and(|loan| loan.children.get() == usize::MAX)
        {
            return Err(error("R105", "loan child count exhausted", span));
        }
        let loan = Rc::new(LoanControl {
            root,
            path,
            target: LoanTarget::new(&target),
            footprint_nodes: tree.identities.len(),
            extra_bytes: owner_view_metadata(&target),
            mode: Cell::new(mode),
            parent,
            children: Cell::new(0),
            active: Cell::new(true),
            order,
            auto_end: Cell::new(false),
        });
        if let Some(parent) = &loan.parent {
            parent.children.set(parent.children.get() + 1);
        }
        let binding = Rc::new(OwnerBinding {
            ty: target.ty(),
            value: RefCell::new(Some(target)),
            loan: Some(loan.clone()),
            temporary,
            affine: Cell::new(true),
        });
        self.loans.push(Rc::downgrade(&loan));
        Ok(binding)
    }
    fn move_view(
        &self,
        value: &Operand,
        temporary: bool,
        span: Span,
    ) -> Result<Binding, Diagnostic> {
        let Operand::Reference(binding) = value else {
            return Err(error("R106", "view binding required", span));
        };
        if !binding.affine.get() {
            return Err(error(
                "R106",
                "deferred function input is not an affine view binding",
                span,
            ));
        }
        let loan = binding
            .loan
            .as_ref()
            .ok_or_else(|| error("R106", "view control required", span))?;
        let handle = owner_snapshot(value, span)?;
        if loan.children.get() != 0 {
            return Err(error("R106", "cannot move a suspended parent view", span));
        }
        let moved = Rc::new(OwnerBinding {
            ty: binding.ty,
            value: RefCell::new(Some(handle)),
            loan: Some(loan.clone()),
            temporary,
            affine: Cell::new(true),
        });
        loan.auto_end.set(false);
        binding.value.borrow_mut().take();
        Ok(moved)
    }
    fn end_operand_view(&self, value: &Operand, span: Span) -> Result<(), Diagnostic> {
        if let Operand::Reference(binding) = value
            && let Some(loan) = &binding.loan
        {
            owner_snapshot(value, span)?;
            loan.end(span)?;
            binding.value.borrow_mut().take();
        }
        Ok(())
    }
    fn end_temporary_view(&self, value: &Operand, span: Span) -> Result<(), Diagnostic> {
        if matches!(value, Operand::Reference(binding) if binding.temporary && binding.loan.is_some())
        {
            self.end_operand_view(value, span)?;
        }
        Ok(())
    }
    fn unwind_loans(&self, floor: u64) {
        for weak in self.loans.iter().rev() {
            if let Some(loan) = weak.upgrade()
                && loan.order >= floor
                && loan.children.get() == 0
            {
                loan.finish();
            }
        }
    }
    fn prepare_return_view(
        &mut self,
        value: &Operand,
        input: &Binding,
        relation: &crate::ast::ResultLoan,
        metadata_bytes: &mut usize,
        span: Span,
    ) -> Result<Binding, Diagnostic> {
        if !matches!(relation.mode, ParameterMode::In | ParameterMode::InOut) {
            return Err(error("R106", "invalid borrowed result permission", span));
        }
        let input_loan = input
            .loan
            .as_ref()
            .ok_or_else(|| error("R106", "result source lacks an authentic input loan", span))?;
        let result_loan = operand_loan(value).ok_or_else(|| {
            error(
                "R106",
                "borrowed result requires a view or deferred input",
                span,
            )
        })?;
        let expected_len = input_loan
            .path
            .len()
            .checked_add(relation.path.len())
            .filter(|length| *length <= 128)
            .ok_or_else(|| error("R105", "result path depth exceeded", span))?;
        self.steps = self
            .steps
            .checked_add(expected_len.saturating_add(relation.path.len()))
            .filter(|steps| *steps <= self.limits.max_steps)
            .ok_or_else(|| error("R100", "result path work budget exhausted", span))?;
        if relation
            .path
            .iter()
            .any(|step| matches!(step, crate::ast::LoanPathStep::SharedPayload { .. }))
            && !self.program.profile().is_shared()
        {
            return Err(error(
                "R106",
                "shared payload paths need original shared source",
                span,
            ));
        }
        if result_loan.root != input_loan.root
            || result_loan.path.len() != expected_len
            || !result_loan.path.starts_with(&input_loan.path)
            || !result_loan.path[input_loan.path.len()..]
                .iter()
                .zip(&relation.path)
                .all(|(actual, step)| match step {
                    crate::ast::LoanPathStep::RecordField(field) => field == actual,
                    crate::ast::LoanPathStep::SharedPayload { .. } => *actual == usize::MAX,
                })
        {
            return Err(error(
                "R106",
                "borrowed result does not match its exact input path",
                span,
            ));
        }
        let mut ancestor = Some(result_loan.as_ref());
        let mut authentic = false;
        while let Some(loan) = ancestor {
            self.tick(span)?;
            if !loan.active.get() {
                return Err(error("R106", "borrowed result has a stale ancestor", span));
            }
            if std::ptr::eq(loan, input_loan.as_ref()) {
                authentic = true;
                break;
            }
            ancestor = loan.parent.as_deref();
        }
        if !authentic {
            return Err(error(
                "R106",
                "borrowed result was not derived from its declared input",
                span,
            ));
        }
        let mut handle = owner_snapshot(value, span)?;
        permit_mode(&handle, relation.mode, span)?;
        if relation.mode != ParameterMode::In
            && matches!(&handle, OwnerHandle::Buffer(buffer) if buffer.storage.borrow().octets.is_some())
        {
            return Err(error(
                "R106",
                "Text and Bytes borrowed results must be immutable shared views",
                span,
            ));
        }
        let candidate_bytes = expected_len
            .checked_mul(std::mem::size_of::<usize>())
            .and_then(|bytes| {
                result_loan
                    .footprint_nodes
                    .checked_mul(std::mem::size_of::<(u8, usize)>())
                    .and_then(|footprint| bytes.checked_add(footprint))
            })
            .and_then(|bytes| bytes.checked_add(256))
            .and_then(|bytes| bytes.checked_add(owner_view_metadata(&handle)))
            .ok_or_else(|| error("R105", "result control metadata overflow", span))?;
        let reserved_bytes = metadata_bytes
            .checked_add(candidate_bytes)
            .filter(|bytes| *bytes <= 1_048_576)
            .ok_or_else(|| error("R105", "result control metadata budget exceeded", span))?;
        let mut expected = Vec::new();
        expected
            .try_reserve_exact(expected_len)
            .map_err(|_| error("R105", "result path staging allocation failed", span))?;
        expected.extend_from_slice(&result_loan.path);
        *metadata_bytes = reserved_bytes;
        handle.set_mode(relation.mode);
        let order = next_ownership_order(&self.next_order, span)?;
        let loan = Rc::new(LoanControl {
            root: result_loan.root,
            path: expected,
            target: LoanTarget::new(&handle),
            footprint_nodes: result_loan.footprint_nodes,
            extra_bytes: owner_view_metadata(&handle),
            mode: Cell::new(relation.mode),
            parent: input_loan.parent.clone(),
            children: Cell::new(0),
            active: Cell::new(false),
            auto_end: Cell::new(false),
            order,
        });
        Ok(Rc::new(OwnerBinding {
            ty: handle.ty(),
            value: RefCell::new(Some(handle)),
            loan: Some(loan),
            temporary: true,
            affine: Cell::new(true),
        }))
    }
    fn consume_join_outputs(
        &mut self,
        node: &crate::ast::Node,
        stack: &mut [Operand],
    ) -> Result<(), Diagnostic> {
        let Ok(index) = self.join_moves.binary_search_by_key(
            &(node as *const crate::ast::Node as usize),
            |(address, _)| *address,
        ) else {
            return Ok(());
        };
        let slots = self.join_moves[index].1;
        let staging_limit = self.staging_limit();
        let mut work = OwnerWork {
            steps: &mut self.steps,
            max_steps: self.limits.max_steps,
            staging_bytes: 0,
            max_staging_bytes: staging_limit,
        };
        let mut owners = Vec::new();
        let mut previous = None;
        for &slot in slots {
            work.tick(node.span)?;
            if previous.is_some_and(|prior| prior >= slot) {
                return Err(error("R010", "invalid ordered join slots", node.span));
            }
            previous = Some(slot);
            let value = stack
                .get(slot)
                .ok_or_else(|| error("R010", "join slot outside stack", node.span))?;
            let owner = owner_snapshot(value, node.span)?;
            permit_mode(&owner, ParameterMode::Take, node.span)?;
            work.reserve(&mut owners, node.span)?;
            owners.push(owner);
        }
        rekey_owner_groups(
            &owners,
            &self.next_order,
            node.span,
            &mut work,
            RekeyGrouping::Independent,
        )?;
        for (&slot, owner) in slots.iter().zip(owners) {
            if let Operand::Reference(binding) = &stack[slot] {
                binding.value.borrow_mut().take();
            }
            stack[slot] = Operand::Owned(owner);
        }
        Ok(())
    }
    fn staging_limit(&self) -> usize {
        self.limits
            .max_heap_bytes
            .saturating_sub(self.heap.get())
            .saturating_sub(self.record_heap.load(Ordering::Relaxed))
    }
    fn owner_argument(
        &mut self,
        value: &mut Operand,
        mode: ParameterMode,
        span: Span,
    ) -> Result<OwnerHandle, Diagnostic> {
        self.check_access(value, mode, &[], span)?;
        let staging_limit = self.staging_limit();
        let mut work = OwnerWork {
            steps: &mut self.steps,
            max_steps: self.limits.max_steps,
            staging_bytes: 0,
            max_staging_bytes: staging_limit,
        };
        let handle = prepare_owner(value.clone(), mode, &self.next_order, span, Some(&mut work))?;
        let ty = value.ty();
        *value = Operand::Retired(ty);
        Ok(handle)
    }
    fn take_call_roots(&mut self, roots: &[OwnerHandle], span: Span) -> Result<(), Diagnostic> {
        if roots.is_empty() {
            return Ok(());
        }
        if roots
            .iter()
            .all(|root| matches!(root, OwnerHandle::Buffer(_)))
        {
            let first = self.next_order.get();
            let last = u64::try_from(roots.len() - 1)
                .ok()
                .and_then(|n| first.checked_add(n))
                .filter(|_| first != 0)
                .ok_or_else(|| error("R105", "ownership order exhausted", span))?;
            for (offset, root) in roots.iter().enumerate() {
                let OwnerHandle::Buffer(buffer) = root else {
                    unreachable!()
                };
                buffer
                    .storage
                    .borrow()
                    .owner_order
                    .set(first + offset as u64);
            }
            self.next_order.set(last.checked_add(1).unwrap_or(0));
            return Ok(());
        }
        let staging_limit = self.staging_limit();
        let mut work = OwnerWork {
            steps: &mut self.steps,
            max_steps: self.limits.max_steps,
            staging_bytes: 0,
            max_staging_bytes: staging_limit,
        };
        rekey_owner_groups(
            roots,
            &self.next_order,
            span,
            &mut work,
            RekeyGrouping::Independent,
        )?;
        Ok(())
    }
    fn is_owner(&self, ty: Type) -> bool {
        if self.program.profile().is_shared() {
            return self
                .program
                .type_context()
                .capabilities_of(ty)
                .is_ok_and(|caps| !caps.copy);
        }
        self.program
            .type_context()
            .executable_owner(ty)
            .unwrap_or(false)
    }
    fn read_record_field(
        &mut self,
        receiver: &Operand,
        field: usize,
        span: Span,
    ) -> Result<Operand, Diagnostic> {
        match receiver {
            Operand::Scalar(Value::Record(record)) => {
                self.program
                    .type_context()
                    .type_definition(&record.id)
                    .map_err(|_| error("R010", "foreign record type context", span))?;
                record
                    .fields()
                    .get(field)
                    .cloned()
                    .map(Operand::Scalar)
                    .ok_or_else(|| error("R010", "record field out of bounds", span))
            }
            _ => {
                #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
                if let OwnerHandle::Shared(handle) = owner_snapshot(receiver, span)? {
                    return self.read_shared_field(receiver, &handle, field, span);
                }
                self.check_access(receiver, ParameterMode::In, &[field], span)?;
                let OwnerHandle::Record(handle) = owner_snapshot(receiver, span)? else {
                    return Err(error("R010", "record operand required", span));
                };
                let mut value = match handle.storage.borrow().fields.get(field) {
                    Some(OwnerField::Present(value)) => value.clone(),
                    Some(OwnerField::Hole) => {
                        return Err(error("R106", "record field is uninitialized", span));
                    }
                    None => return Err(error("R010", "record field out of bounds", span)),
                };
                if let Operand::Owned(child) = &mut value {
                    child.set_mode(handle.mode);
                }
                Ok(value)
            }
        }
    }
    fn field_action(
        &mut self,
        authority: &crate::kir::FieldActionAuthority,
        stack: &mut Vec<Operand>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        use crate::ast::FieldAction;
        let receiver = stack
            .last()
            .ok_or_else(|| error("R010", "field parent missing", span))?;
        if receiver.ty() != authority.record_type
            || matches!(receiver, Operand::Reference(_)) != authority.retained_parent
        {
            return Err(error(
                "R010",
                "field action disagrees with source authority",
                span,
            ));
        }
        let root = owner_snapshot(receiver, span)?;
        // A field action mutates the selected subtree, not the parent's control.
        self.check_access(receiver, ParameterMode::InOut, &[authority.field], span)?;
        permit_mode(&root, ParameterMode::InOut, span)?;
        let OwnerHandle::Record(parent) = &root else {
            return Err(error("R010", "owned record parent required", span));
        };
        let context = self.program.type_context();
        let crate::type_context::TypeDefinition::Record { fields, .. } = context
            .definition_of(authority.record_type)
            .map_err(|_| error("R010", "invalid field action context", span))?
        else {
            return Err(error(
                "R010",
                "field action record descriptor required",
                span,
            ));
        };
        let field_type = fields
            .get(authority.field)
            .and_then(|field| context.ground_type(field.ty).ok())
            .ok_or_else(|| error("R010", "field action outside descriptor", span))?;
        let (previous, event, revision) = {
            let storage = parent.storage.borrow();
            if storage.ty != authority.record_type || storage.fields.len() != fields.len() {
                return Err(error(
                    "R010",
                    "field storage disagrees with descriptor",
                    span,
                ));
            }
            let previous = storage.fields[authority.field].clone();
            if let OwnerField::Present(value) = &previous
                && value.ty() != field_type
            {
                return Err(error("R010", "field value disagrees with descriptor", span));
            }
            let present = matches!(previous, OwnerField::Present(_));
            if present == (authority.action == FieldAction::Init) {
                return Err(error("R106", "field initialization state mismatch", span));
            }
            let revision = storage
                .revision
                .checked_add(1)
                .ok_or_else(|| error("R105", "field revision exhausted", span))?;
            (previous, storage.owner_order, revision)
        };
        if matches!(authority.action, FieldAction::Init | FieldAction::Replace)
            && self.is_owner(field_type)
        {
            let incoming = stack
                .len()
                .checked_sub(2)
                .and_then(|index| stack.get(index))
                .ok_or_else(|| error("R010", "incoming field missing", span))?;
            self.check_access(incoming, ParameterMode::Take, &[], span)?;
        }
        let staging_limit = self.staging_limit();
        let mut work = OwnerWork {
            steps: &mut self.steps,
            max_steps: self.limits.max_steps,
            staging_bytes: 0,
            max_staging_bytes: staging_limit,
        };
        work.tick(span)?;
        match authority.action {
            FieldAction::Take => {
                let OwnerField::Present(value) = previous else {
                    unreachable!()
                };
                match &value {
                    Operand::Owned(owner) => {
                        // All validation precedes rekeying, then the hole and
                        // stack result publish without any fallible operation.
                        permit_mode(owner, ParameterMode::Take, span)?;
                        match owner {
                            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
                            OwnerHandle::Shared(handle) => {
                                handle.set_order(next_ownership_order(&self.next_order, span)?)
                            }
                            OwnerHandle::Buffer(buffer) => {
                                let event = next_ownership_order(&self.next_order, span)?;
                                buffer.storage.borrow().owner_order.set(event);
                            }
                            OwnerHandle::Record(_) => {
                                let _tree =
                                    owner_tree(owner, true, ParameterMode::Take, span, &mut work)?;
                                rekey_owners(
                                    std::slice::from_ref(owner),
                                    &self.next_order,
                                    span,
                                    &mut work,
                                )?;
                            }
                        }
                    }
                    Operand::Scalar(_) => {}
                    Operand::Reference(_) | Operand::Retired(_) => {
                        return Err(error("R106", "deferred field owner reference", span));
                    }
                }
                let mut storage = parent.storage.borrow_mut();
                storage.fields[authority.field] = OwnerField::Hole;
                storage.revision = revision;
                drop(storage);
                stack.pop();
                stack.push(value);
                // A temporary's remaining initialized fields end at this
                // action. A named parent's binding and declaration survive.
                if !authority.retained_parent && root.mode() == ParameterMode::Take {
                    retire_owner(root);
                }
            }
            FieldAction::Init | FieldAction::Replace => {
                if !authority.retained_parent {
                    return Err(error("R106", "installation requires a named parent", span));
                }
                let incoming_index = stack
                    .len()
                    .checked_sub(2)
                    .ok_or_else(|| error("R010", "incoming field missing", span))?;
                let incoming = &stack[incoming_index];
                if incoming.ty() != field_type {
                    return Err(error("R010", "incoming field type mismatch", span));
                }
                let (installed, incoming_tree) = if (self.program.profile().is_shared()
                    && context
                        .capabilities_of(field_type)
                        .is_ok_and(|caps| !caps.copy))
                    || context.executable_owner(field_type).unwrap_or(false)
                {
                    let incoming_owner = owner_snapshot(incoming, span)?;
                    permit_mode(&incoming_owner, ParameterMode::Take, span)?;
                    let incoming_tree =
                        owner_tree(&incoming_owner, true, ParameterMode::Take, span, &mut work)?;
                    let parent_tree =
                        owner_tree(&root, false, ParameterMode::InOut, span, &mut work)?;
                    distinct_owner_trees(&incoming_tree, &parent_tree, span, &mut work)?;
                    drop(parent_tree); // do not retain detached old children
                    (Operand::Owned(incoming_owner), Some(incoming_tree))
                } else {
                    let Operand::Scalar(value) = incoming else {
                        return Err(error("R010", "Copy incoming field required", span));
                    };
                    (Operand::Scalar(value.clone()), None)
                };
                // The parent declaration event survives. No sibling is
                // rekeyed, and no generation or leaf identity is changed.
                if let Some(tree) = &incoming_tree {
                    tree.adopt_event(event);
                }
                let mut storage = parent.storage.borrow_mut();
                let detached = std::mem::replace(
                    &mut storage.fields[authority.field],
                    OwnerField::Present(installed),
                );
                storage.revision = revision;
                drop(storage);
                if let Operand::Reference(binding) = &stack[incoming_index] {
                    binding.value.borrow_mut().take();
                }
                stack.truncate(incoming_index);
                drop(previous); // release the preflight alias before cleanup
                if let OwnerField::Present(Operand::Owned(owner)) = detached {
                    retire_owner(owner);
                }
            }
        }
        Ok(())
    }
    fn construct_record(
        &mut self,
        ty: Type,
        stack: &mut Vec<Operand>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let context = self.program.type_context().clone();
        let crate::type_context::TypeDefinition::Record { fields, .. } = context
            .definition_of(ty)
            .map_err(|_| error("R010", "invalid record type", span))?
        else {
            return Err(error("R010", "record descriptor required", span));
        };
        let count = fields.len();
        if count > stack.len() {
            return Err(error("R010", "record field stack underflow", span));
        }
        let start = stack.len() - count;
        for (value, field) in stack[start..].iter().zip(fields) {
            self.tick(span)?;
            if self.is_owner(value.ty()) {
                self.check_access(value, ParameterMode::Take, &[], span)?;
            }
            if context.ground_type(field.ty).ok() != Some(value.ty()) {
                return Err(error("R010", "record field type mismatch", span));
            }
        }
        let owning = self.is_owner(ty);
        let reservation = if owning {
            self.reserve_owner_record(count, span)?
        } else {
            self.reserve_record(count, span)?
        };
        if !owning {
            let mut values = Vec::new();
            values
                .try_reserve_exact(count)
                .map_err(|_| error("R105", "record field allocation failed", span))?;
            for _ in 0..count {
                self.tick(span)?;
                values.push(scalar_pop(stack, span)?);
            }
            values.reverse();
            stack.push(Operand::Scalar(self.record(
                ty,
                values,
                reservation,
                span,
            )?));
            return Ok(());
        }
        let mut values = Vec::new();
        values
            .try_reserve_exact(count)
            .map_err(|_| error("R105", "record field allocation failed", span))?;
        let staging_limit = self.staging_limit();
        let mut work = OwnerWork {
            steps: &mut self.steps,
            max_steps: self.limits.max_steps,
            staging_bytes: 0,
            max_staging_bytes: staging_limit,
        };
        let mut owners = Vec::new();
        for value in &stack[start..] {
            work.tick(span)?;
            if (self.program.profile().is_shared()
                && context
                    .capabilities_of(value.ty())
                    .is_ok_and(|caps| !caps.copy))
                || context.executable_owner(value.ty()).unwrap_or(false)
            {
                let owner = owner_snapshot(value, span)?;
                permit_mode(&owner, ParameterMode::Take, span)?;
                work.reserve(&mut owners, span)?;
                owners.push(owner.clone());
                values.push(OwnerField::Present(Operand::Owned(owner)));
            } else {
                values.push(OwnerField::Present(value.clone()));
            }
        }
        let owner_order = rekey_owners(&owners, &self.next_order, span, &mut work)?;
        for value in &stack[start..] {
            if let Operand::Reference(binding) = value {
                binding.value.borrow_mut().take();
            }
        }
        stack.truncate(start);
        stack.push(Operand::Owned(OwnerHandle::Record(OwnerRecordHandle {
            storage: Rc::new(RefCell::new(OwnerRecordStorage {
                active_variant: None,
                cleanup_parent: None,
                ty,
                fields: values,
                owner_order,
                revision: 1,
                _reservation: reservation,
            })),
            mode: ParameterMode::Take,
        })));
        Ok(())
    }
    fn construct_variant(
        &mut self,
        ty: Type,
        tag: usize,
        stack: &mut Vec<Operand>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let context = self.program.type_context().clone();
        let expected = context
            .variant_payload_type(ty, tag)
            .map_err(|_| error("R010", "invalid active variant descriptor", span))?;
        if !context.capabilities_of(ty).is_ok_and(|c| c.copy) {
            let operand = stack
                .last()
                .ok_or_else(|| error("R010", "variant payload underflow", span))?;
            if operand.ty() != expected {
                return Err(error("R010", "variant payload type mismatch", span));
            }
            let reservation = self.reserve_owner_record(1, span)?;
            let owner = if self.is_owner(expected) {
                let owner = owner_snapshot(operand, span)?;
                permit_mode(&owner, ParameterMode::Take, span)?;
                Some(owner)
            } else {
                None
            };
            let staging = self.staging_limit();
            let mut work = OwnerWork {
                steps: &mut self.steps,
                max_steps: self.limits.max_steps,
                staging_bytes: 0,
                max_staging_bytes: staging,
            };
            let mut fields = Vec::new();
            work.reserve(&mut fields, span)?;
            let order = if let Some(child) = &owner {
                rekey_owners(
                    std::slice::from_ref(child),
                    &self.next_order,
                    span,
                    &mut work,
                )?
            } else {
                next_ownership_order(&self.next_order, span)?
            };
            let payload = if let Some(owner) = owner {
                Operand::Owned(owner)
            } else {
                operand.clone()
            };
            if let Operand::Reference(binding) = operand {
                binding.value.borrow_mut().take();
            }
            stack.pop();
            fields.push(OwnerField::Present(payload));
            stack.push(Operand::Owned(OwnerHandle::Record(OwnerRecordHandle {
                storage: Rc::new(RefCell::new(OwnerRecordStorage {
                    active_variant: Some(tag),
                    ty,
                    fields,
                    cleanup_parent: None,
                    owner_order: order,
                    revision: 1,
                    _reservation: reservation,
                })),
                mode: ParameterMode::Take,
            })));
            return Ok(());
        }
        let input = stack
            .last()
            .ok_or_else(|| error("R010", "variant payload underflow", span))?;
        if input.ty() != expected {
            return Err(error("R010", "variant payload nominal type mismatch", span));
        }
        let reservation = self.reserve_record(1, span)?;
        let payload = scalar_pop(stack, span)?;
        let depth = match &payload {
            Value::Record(v) => v.storage.depth,
            Value::Variant(v) => v.storage.depth,
            _ => 0,
        } + 1;
        if depth > 128 {
            return Err(error("R101", "variant value depth budget exhausted", span));
        }
        stack.push(Operand::Scalar(Value::Variant(VariantValue {
            context,
            ty,
            tag,
            storage: Rc::new(VariantStorage {
                payload,
                depth,
                _reservation: reservation,
            }),
        })));
        Ok(())
    }

    fn take_variant_payload(
        &mut self,
        ty: Type,
        stack: &mut Vec<Operand>,
        span: Span,
    ) -> Result<(usize, Operand), Diagnostic> {
        let operand = stack
            .last()
            .ok_or_else(|| error("R010", "variant match underflow", span))?;
        if operand.ty() != ty {
            return Err(error("R010", "variant match nominal mismatch", span));
        }
        let owner = owner_snapshot(operand, span)?;
        permit_mode(&owner, ParameterMode::Take, span)?;
        let OwnerHandle::Record(record) = owner else {
            return Err(error("R010", "variant owner storage required", span));
        };
        let (tag, payload) = {
            let storage = record.storage.borrow();
            let tag = storage
                .active_variant
                .ok_or_else(|| error("R010", "variant tag missing", span))?;
            let expected = self
                .program
                .type_context()
                .variant_payload_type(ty, tag)
                .map_err(|_| error("R010", "malformed tag before payload access", span))?;
            if storage.fields.len() != 1 {
                return Err(error("R010", "variant storage layout mismatch", span));
            }
            let OwnerField::Present(payload) = &storage.fields[0] else {
                return Err(error("R106", "variant payload is absent", span));
            };
            if payload.ty() != expected {
                return Err(error("R010", "active payload type mismatch", span));
            }
            (tag, payload.clone())
        };
        if self.is_owner(payload.ty()) {
            let child = owner_snapshot(&payload, span)?;
            permit_mode(&child, ParameterMode::Take, span)?;
            let staging = self.staging_limit();
            let mut work = OwnerWork {
                steps: &mut self.steps,
                max_steps: self.limits.max_steps,
                staging_bytes: 0,
                max_staging_bytes: staging,
            };
            rekey_owners(
                std::slice::from_ref(&child),
                &self.next_order,
                span,
                &mut work,
            )?;
        }
        record.storage.borrow_mut().fields[0] = OwnerField::Hole;
        if let Operand::Reference(binding) = operand {
            binding.value.borrow_mut().take();
        }
        stack.pop();
        Ok((tag, payload))
    }
    fn reserve_owner_record(
        &self,
        count: usize,
        span: Span,
    ) -> Result<RecordReservation, Diagnostic> {
        let bytes = count
            .checked_mul(std::mem::size_of::<OwnerField>())
            .and_then(|n| n.checked_add(std::mem::size_of::<OwnerRecordStorage>()))
            .ok_or_else(|| error("R105", "owner record byte length overflow", span))?;
        if bytes
            > self
                .limits
                .max_heap_bytes
                .saturating_sub(self.heap.get())
                .saturating_sub(self.record_heap.load(Ordering::Relaxed))
        {
            return Err(error("R105", "record heap byte budget exceeded", span));
        }
        self.record_heap.fetch_add(bytes, Ordering::Relaxed);
        Ok(RecordReservation {
            heap: self.record_heap.clone(),
            bytes,
        })
    }
    fn reserve_record(&self, count: usize, span: Span) -> Result<RecordReservation, Diagnostic> {
        let bytes = count
            .checked_mul(std::mem::size_of::<Value>())
            .and_then(|n| n.checked_add(std::mem::size_of::<RecordStorage>()))
            .ok_or_else(|| error("R105", "record byte length overflow", span))?;
        if bytes
            > self
                .limits
                .max_heap_bytes
                .saturating_sub(self.heap.get())
                .saturating_sub(self.record_heap.load(Ordering::Relaxed))
        {
            return Err(error("R105", "record heap byte budget exceeded", span));
        }
        self.record_heap.fetch_add(bytes, Ordering::Relaxed);
        Ok(RecordReservation {
            heap: self.record_heap.clone(),
            bytes,
        })
    }
    fn record(
        &mut self,
        ty: Type,
        fields: Vec<Value>,
        reservation: RecordReservation,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        let context = self.program.type_context();
        let id = context
            .type_id_of(ty)
            .map_err(|_| error("R010", "invalid record type", span))?;
        let crate::type_context::TypeDefinition::Record {
            fields: definitions,
            ..
        } = context
            .type_definition(&id)
            .map_err(|_| error("R010", "invalid record descriptor", span))?
        else {
            return Err(error("R010", "record descriptor required", span));
        };
        if !context
            .capabilities(&id)
            .map_err(|_| error("R010", "foreign record type", span))?
            .copy
            || fields.len() != definitions.len()
            || fields
                .iter()
                .zip(definitions)
                .any(|(value, field)| context.ground_type(field.ty).ok() != Some(value.ty()))
        {
            return Err(error(
                "R010",
                "record fields disagree with checked descriptor",
                span,
            ));
        }
        let depth = fields
            .iter()
            .filter_map(|v| match v {
                Value::Record(record) => Some(record.storage.depth),
                _ => None,
            })
            .max()
            .unwrap_or(0)
            + 1;
        if depth > 128 {
            return Err(error("R101", "record value depth budget exhausted", span));
        }
        Ok(Value::Record(RecordValue {
            context: context.clone(),
            id,
            ty,
            storage: Rc::new(RecordStorage {
                fields,
                depth,
                _reservation: reservation,
            }),
        }))
    }
    fn import_value(
        &mut self,
        value: Value,
        depth: usize,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        if let Value::Variant(variant) = value {
            self.tick(span)?;
            if depth >= 128 {
                return Err(error(
                    "R101",
                    "variant argument depth budget exhausted",
                    span,
                ));
            }
            let context = self.program.type_context().clone();
            let id = variant
                .context
                .type_id_of(variant.ty)
                .map_err(|_| error("R010", "invalid variant argument", span))?;
            context.type_definition(&id).map_err(|_| {
                error(
                    "R010",
                    "variant argument belongs to a foreign type context",
                    span,
                )
            })?;
            let payload_type = context
                .variant_payload_type(variant.ty, variant.tag)
                .map_err(|_| error("R010", "invalid variant argument tag", span))?;
            if !context.capabilities(&id).is_ok_and(|c| c.copy)
                || variant.storage.payload.ty() != payload_type
            {
                return Err(error("R010", "invalid variant argument payload", span));
            }
            let reservation = self.reserve_record(1, span)?;
            let payload = self.import_value(variant.storage.payload.clone(), depth + 1, span)?;
            return Ok(Value::Variant(VariantValue {
                context,
                ty: variant.ty,
                tag: variant.tag,
                storage: Rc::new(VariantStorage {
                    payload,
                    depth: variant.storage.depth,
                    _reservation: reservation,
                }),
            }));
        }
        if let Value::Record(record) = value {
            self.tick(span)?;
            if depth >= 128 {
                return Err(error(
                    "R101",
                    "record argument depth budget exhausted",
                    span,
                ));
            }
            self.program
                .type_context()
                .type_definition(&record.id)
                .map_err(|_| {
                    error(
                        "R010",
                        "record argument belongs to a foreign type context",
                        span,
                    )
                })?;
            let count = record.fields().len();
            let reservation = self.reserve_record(count, span)?;
            let mut fields = Vec::new();
            fields
                .try_reserve_exact(count)
                .map_err(|_| error("R105", "record argument allocation failed", span))?;
            for field in record.fields() {
                self.tick(span)?;
                fields.push(self.import_value(field.clone(), depth + 1, span)?);
            }
            self.record(record.ty, fields, reservation, span)
        } else {
            Ok(value)
        }
    }
    fn octet_work(&mut self, bytes: usize, span: Span) -> Result<(), Diagnostic> {
        let next = self
            .steps
            .checked_add(bytes)
            .filter(|n| *n <= self.limits.max_steps)
            .ok_or_else(|| error("R100", "text/bytes work budget exhausted", span))?;
        self.steps = next;
        Ok(())
    }
    fn allocate_octets(
        &mut self,
        data: &crate::octets::Data,
        ty: Type,
        span: Span,
    ) -> Result<BufferHandle, Diagnostic> {
        self.allocate_octet_range(data, ty, 0, data.bytes().len(), span)
    }
    fn allocate_octet_range(
        &mut self,
        data: &crate::octets::Data,
        ty: Type,
        start: usize,
        end: usize,
        span: Span,
    ) -> Result<BufferHandle, Diagnostic> {
        let view = data
            .bytes()
            .get(start..end)
            .ok_or_else(|| error("TX101", "byte range out of bounds", span))?;
        self.allocate_octet_bytes(view, ty, data.is_text(), span)
    }
    fn octet_extent(
        &self,
        handle: &BufferHandle,
        span: Span,
    ) -> Result<(Rc<RefCell<BufferStorage>>, usize, usize), Diagnostic> {
        let storage = handle.storage.borrow();
        if let Some(view) = &storage.view {
            return Ok((view.origin.clone(), view.start, view.end));
        }
        let length = storage
            .octets
            .as_ref()
            .ok_or_else(|| error("R010", "missing octet payload", span))?
            .bytes()
            .len();
        Ok((handle.storage.clone(), 0, length))
    }
    fn octet_projection(
        &mut self,
        text: bool,
        body: &Block,
        stack: &mut Vec<Operand>,
        locals: &BTreeMap<String, Operand>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let end = index_pop(stack, span)?;
        let start = index_pop(stack, span)?;
        let start =
            usize::try_from(start).map_err(|_| error("TX101", "negative byte range", span))?;
        let end = usize::try_from(end).map_err(|_| error("TX101", "negative byte range", span))?;
        let receiver = operand_pop(stack, span)?;
        #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
        if matches!(owner_snapshot(&receiver, span)?, OwnerHandle::Shared(_)) {
            return self.shared_octet_projection(
                receiver,
                (text, [start, end]),
                body,
                stack,
                locals,
                span,
            );
        }
        let prepared = (|| -> Result<BufferHandle, Diagnostic> {
            self.check_access(&receiver, ParameterMode::In, &[], span)?;
            let root = owner_snapshot(&receiver, span)?;
            permit_mode(&root, ParameterMode::In, span)?;
            let OwnerHandle::Buffer(handle) = root else {
                return Err(error("R010", "octet view requires an octet leaf", span));
            };
            let (origin, base, limit) = self.octet_extent(&handle, span)?;
            let storage = origin.borrow();
            let data = storage
                .octets
                .as_ref()
                .ok_or_else(|| error("R010", "octet view payload missing", span))?;
            if !crate::check::source_octet_matches(
                self.program.type_context(),
                storage.ty,
                text,
                self.program.profile().is_shared(),
            ) {
                return Err(error("R010", "octet view family mismatch", span));
            }
            let length = limit
                .checked_sub(base)
                .ok_or_else(|| error("R010", "invalid view extent", span))?;
            if start > end || end > length {
                return Err(error("TX101", "byte range out of bounds", span));
            }
            let start = base
                .checked_add(start)
                .ok_or_else(|| error("TX101", "byte range overflow", span))?;
            let end = base
                .checked_add(end)
                .ok_or_else(|| error("TX101", "byte range overflow", span))?;
            if let crate::octets::Data::Text(text) = data
                && text.get(start..end).is_none()
            {
                return Err(error("TX103", "text view splits a Unicode scalar", span));
            }
            // Borrowed control storage has a separate bounded allowance: at
            // most max_stack_values active objects, <=256 logical bytes each.
            // It adds no payload reservation and no owning heap/drop event.
            const _: () = assert!(
                std::mem::size_of::<BufferStorage>()
                    + std::mem::size_of::<OwnerBinding>()
                    + 4 * std::mem::size_of::<usize>()
                    <= 256
            );
            self.octet_work(1, span)?;
            self.limits
                .max_stack_values
                .checked_mul(256)
                .ok_or_else(|| error("R105", "octet view metadata budget overflow", span))?;
            let count = self
                .active_octet_views
                .get()
                .checked_add(1)
                .filter(|n| *n <= self.limits.max_stack_values)
                .ok_or_else(|| error("R105", "octet view metadata budget exhausted", span))?;
            let ty = storage.ty;
            let heap = storage.heap.clone();
            let order = storage.owner_order.get();
            let next = storage.next_order.clone();
            drop(storage);
            self.active_octet_views.set(count);
            Ok(BufferHandle {
                storage: Rc::new(RefCell::new(BufferStorage {
                    view: Some(OctetExtent {
                        origin,
                        start,
                        end,
                        active: self.active_octet_views.clone(),
                    }),
                    values: Vec::new(),
                    octets: None,
                    ty,
                    heap,
                    bytes: 0,
                    owner_order: Cell::new(order),
                    next_order: next,
                    trace: None,
                })),
                mode: ParameterMode::In,
            })
        })();
        let handle = match prepared {
            Ok(handle) => handle,
            Err(diagnostic) => {
                if matches!(&receiver,Operand::Owned(handle)if handle.mode()==ParameterMode::Take) {
                    restore_projection_guard(stack, receiver);
                }
                return Err(diagnostic);
            }
        };
        let guard = self.create_view(&receiver, &[], ParameterMode::In, false, span)?;
        let binding = Rc::new(OwnerBinding {
            ty: handle.storage.borrow().ty,
            value: RefCell::new(Some(OwnerHandle::Buffer(handle.clone()))),
            loan: guard.loan.clone(),
            temporary: false,
            affine: Cell::new(true),
        });
        stack.push(Operand::Reference(binding.clone()));
        let result = self.block(body, stack, &mut locals.clone());
        binding.value.borrow_mut().take();
        if result.is_ok() {
            guard.loan.as_ref().unwrap().end(span)?;
            guard.value.borrow_mut().take();
            self.end_temporary_view(&receiver, span)?;
        } else {
            guard.loan.as_ref().unwrap().finish();
            guard.value.borrow_mut().take();
        }
        if let Err(diagnostic) = result {
            if matches!(&receiver,Operand::Owned(handle)if handle.mode()==ParameterMode::Take) {
                restore_projection_guard(stack, receiver);
            }
            return Err(diagnostic);
        }
        drop(receiver);
        Ok(())
    }
    pub(super) fn read_octet_bytes(
        &mut self,
        op: crate::octets::Operation,
        bytes: &[u8],
        ty: Type,
        indices: [usize; 2],
        span: Span,
    ) -> Result<Option<Operand>, Diagnostic> {
        use crate::octets::Operation as O;
        let scalar = |value| Some(Operand::Scalar(Value::I64(value)));
        Ok(match op {
            O::TextLen | O::BytesLen => scalar(bytes.len() as i64),
            O::TextByte | O::BytesByte => scalar(
                *bytes
                    .get(indices[0])
                    .ok_or_else(|| error("TX101", "byte index out of range", span))?
                    as i64,
            ),
            O::TextScalars | O::TextScalar => {
                self.octet_work(bytes.len(), span)?;
                let text = std::str::from_utf8(bytes)
                    .map_err(|_| error("R010", "invalid checked text payload", span))?;
                scalar(if op == O::TextScalars {
                    text.chars().count() as i64
                } else {
                    text.chars()
                        .nth(indices[0])
                        .ok_or_else(|| error("TX101", "scalar index out of range", span))?
                        as u32 as i64
                })
            }
            O::TextCopy | O::BytesCopy | O::TextSlice | O::BytesSlice => {
                let (start, end) = if matches!(op, O::TextSlice | O::BytesSlice) {
                    (indices[0], indices[1])
                } else {
                    (0, bytes.len())
                };
                let view = bytes
                    .get(start..end)
                    .ok_or_else(|| error("TX101", "byte range out of bounds", span))?;
                Some(Operand::Owned(OwnerHandle::Buffer(
                    self.allocate_octet_bytes(view, ty, op.text_input(), span)?,
                )))
            }
            O::TextPrint => {
                let text = std::str::from_utf8(bytes)
                    .map_err(|_| error("TX103", "text slice splits a Unicode scalar", span))?;
                self.octet_work(text.len(), span)?;
                if text.len()
                    > self
                        .limits
                        .max_output_bytes
                        .saturating_sub(self.output_bytes)
                {
                    return Err(error("R104", "output byte budget exceeded", span));
                }
                if self.capture_output {
                    self.output
                        .try_reserve(text.len())
                        .map_err(|_| error("R104", "output allocation failed", span))?;
                }
                if let Some(writer) = self.writer.as_mut() {
                    writer.emit(text, span, true)?;
                }
                self.output_bytes += text.len();
                if self.capture_output {
                    self.output.push_str(text);
                }
                None
            }
            O::Decode | O::Encode => {
                return Err(error(
                    "R106",
                    "immutable octet view cannot be consumed",
                    span,
                ));
            }
        })
    }
    pub(super) fn allocate_octet_bytes(
        &mut self,
        value: &[u8],
        ty: Type,
        text: bool,
        span: Span,
    ) -> Result<BufferHandle, Diagnostic> {
        if !crate::check::source_octet_matches(
            self.program.type_context(),
            ty,
            text,
            self.program.profile().is_shared(),
        ) {
            return Err(error("R010", "octet descriptor mismatch", span));
        }
        let bytes = value
            .len()
            .checked_add(192)
            .ok_or_else(|| error("R105", "octet allocation overflow", span))?;
        if bytes > self.staging_limit() {
            return Err(error("R105", "heap byte budget exceeded", span));
        }
        self.octet_work(value.len(), span)?;
        let data = if text {
            let source = std::str::from_utf8(value)
                .map_err(|_| error("TX103", "text slice splits a Unicode scalar", span))?;
            let mut result = String::new();
            result
                .try_reserve_exact(value.len())
                .map_err(|_| error("R105", "text allocation failed", span))?;
            result.push_str(source);
            crate::octets::Data::Text(result)
        } else {
            let mut result = Vec::new();
            result
                .try_reserve_exact(value.len())
                .map_err(|_| error("R105", "bytes allocation failed", span))?;
            result.extend_from_slice(value);
            crate::octets::Data::Bytes(result)
        };
        let order = next_ownership_order(&self.next_order, span)?;
        self.heap.set(self.heap.get() + bytes);
        Ok(BufferHandle {
            storage: Rc::new(RefCell::new(BufferStorage {
                view: None,
                values: Vec::new(),
                octets: Some(data),
                ty,
                heap: self.heap.clone(),
                bytes,
                owner_order: Cell::new(order),
                next_order: self.next_order.clone(),
                trace: self.trace.clone(),
            })),
            mode: ParameterMode::Take,
        })
    }
    fn octet_operation(
        &mut self,
        op: crate::octets::Operation,
        stack: &mut Vec<Operand>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        use crate::octets::Data;
        let mut indices = [0usize; 2];
        for slot in (0..op.indices()).rev() {
            indices[slot] = usize::try_from(index_pop(stack, span)?)
                .map_err(|_| error("TX101", "negative byte/scalar index", span))?;
        }
        let receiver = operand_pop(stack, span)?;
        self.check_access(
            &receiver,
            if op.consumes() {
                ParameterMode::Take
            } else {
                ParameterMode::In
            },
            &[],
            span,
        )?;
        let handle = owner_snapshot(&receiver, span)?;
        #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
        if let OwnerHandle::Shared(handle) = &handle {
            let result = self.shared_octet_operation(handle, op, indices, span);
            if result.is_ok() {
                self.end_temporary_view(&receiver, span)?;
            }
            if let Some(value) = result? {
                stack.push(value);
            }
            return Ok(());
        }
        if !crate::check::source_octet_matches(
            self.program.type_context(),
            handle.ty(),
            op.text_input(),
            self.program.profile().is_shared(),
        ) {
            return Err(error("R010", "incorrect octet operand", span));
        }
        let OwnerHandle::Buffer(handle) = handle else {
            return Err(error("R010", "incorrect storage shape", span));
        };
        if op.consumes() {
            let next = handle.storage.borrow().next_order.clone();
            let OwnerHandle::Buffer(handle) =
                prepare_owner(receiver, ParameterMode::Take, &next, span, None)?
            else {
                unreachable!()
            };
            let mut storage = handle.storage.borrow_mut();
            self.octet_work(storage.octets.as_ref().unwrap().bytes().len(), span)?;
            let data = storage.octets.take().unwrap();
            let data = match data {
                Data::Text(text) => Data::Bytes(text.into_bytes()),
                Data::Bytes(bytes) => Data::Text(String::from_utf8(bytes).map_err(|e| {
                    error(
                        "TX102",
                        format!("invalid UTF-8 at byte {}", e.utf8_error().valid_up_to()),
                        span,
                    )
                })?),
            };
            storage.ty = crate::check::source_octet_type(
                self.program.type_context(),
                data.is_text(),
                self.program.profile().is_shared(),
            )?;
            storage.octets = Some(data);
            drop(storage);
            stack.push(Operand::Owned(OwnerHandle::Buffer(handle)));
            return Ok(());
        }
        // Operation-scoped immutable loan through the same prepare_owner checks
        // used by buffer access and record projections.
        let next = handle.storage.borrow().next_order.clone();
        let OwnerHandle::Buffer(handle) =
            prepare_owner(receiver.clone(), ParameterMode::In, &next, span, None)?
        else {
            unreachable!()
        };
        let (origin, start, end) = self.octet_extent(&handle, span)?;
        let storage = origin.borrow();
        let data = storage
            .octets
            .as_ref()
            .ok_or_else(|| error("R010", "missing octet payload", span))?;
        let bytes = data
            .bytes()
            .get(start..end)
            .ok_or_else(|| error("R010", "invalid borrowed octet extent", span))?;
        let out = self.read_octet_bytes(op, bytes, storage.ty, indices, span)?;
        drop(storage);
        self.end_temporary_view(&receiver, span)?;
        if let Some(out) = out {
            stack.push(out)
        }
        Ok(())
    }
    fn tick(&mut self, span: Span) -> Result<(), Diagnostic> {
        if self.steps >= self.limits.max_steps {
            return Err(error(
                "R100",
                "execution instruction budget exhausted",
                span,
            ));
        }
        self.steps += 1;
        Ok(())
    }
    fn observe_node(
        &mut self,
        span: Span,
        stack: &[Operand],
        locals: &Locals,
    ) -> Result<(), Diagnostic> {
        match self.observer.as_deref_mut() {
            Some(observer) => observer.node(span, debug::FrameView { stack, locals }),
            None => Ok(()),
        }
    }
    fn observe_call_site(&mut self, stack: &[Operand], locals: &Locals) {
        if let Some(observer) = self.observer.as_deref_mut() {
            observer.call_site(debug::FrameView { stack, locals });
        }
    }
    fn allocate(&mut self, values: Vec<i64>, span: Span) -> Result<BufferHandle, Diagnostic> {
        let bytes = values
            .len()
            .checked_mul(8)
            .ok_or_else(|| error("R105", "buffer byte length overflow", span))?;
        if bytes
            > self
                .limits
                .max_heap_bytes
                .saturating_sub(self.heap.get())
                .saturating_sub(self.record_heap.load(Ordering::Relaxed))
        {
            return Err(error("R105", "heap byte budget exceeded", span));
        }
        let owner_order = next_ownership_order(&self.next_order, span)?;
        self.heap.set(self.heap.get() + bytes);
        Ok(BufferHandle {
            storage: Rc::new(RefCell::new(BufferStorage {
                view: None,
                octets: None,
                ty: Type::BufferI64,
                values,
                heap: self.heap.clone(),
                bytes,
                owner_order: Cell::new(owner_order),
                next_order: self.next_order.clone(),
                trace: self.trace.clone(),
            })),
            mode: ParameterMode::Take,
        })
    }
    fn reference_metadata_bytes(&self, span: Span) -> Result<usize, Diagnostic> {
        self.join_moves
            .len()
            .checked_add(self.field_actions.len())
            .and_then(|n| {
                n.checked_mul(
                    std::mem::size_of::<(usize, &[usize])>()
                        + std::mem::size_of::<(usize, &crate::kir::FieldActionAuthority)>(),
                )
            })
            .and_then(|n| {
                self.join_indexed
                    .len()
                    .checked_mul(64)
                    .and_then(|keys| n.checked_add(keys))
            })
            .ok_or_else(|| error("R105", "reference metadata length overflow", span))
    }
    fn call(
        &mut self,
        name: &str,
        args: &mut Vec<Operand>,
        span: Span,
    ) -> Result<Vec<Operand>, Diagnostic> {
        let bytes = args
            .len()
            .checked_mul(
                std::mem::size_of::<Operand>()
                    + std::mem::size_of::<OwnerHandle>()
                    + std::mem::size_of::<(usize, ParameterMode)>(),
            )
            .ok_or_else(|| error("R105", "call metadata length overflow", span))?;
        let lookup_bytes = self.reference_metadata_bytes(span)?;
        let retained = self
            .argument_staging_bytes
            .checked_add(bytes)
            .filter(|n| {
                n.checked_add(lookup_bytes)
                    .is_some_and(|total| total <= 1_048_576)
            })
            .ok_or_else(|| error("R105", "call metadata budget exhausted", span))?;
        self.argument_staging_bytes = retained;
        let loan_floor = self.next_order.get();
        let result = self.call_inner(name, args, span);
        if result.is_err() {
            self.unwind_loans(loan_floor);
        }
        self.argument_staging_bytes -= bytes;
        if result.is_ok() {
            // These are private unwind aliases, not guest obligations. The
            // callee either consumed each owner or handed it to its results.
            args.clear();
        }
        // Error guards already occupy args' original capacity. The caller
        // restores that storage without allocation and merges its actual floor.
        result
    }
    fn validate_call_relationships(
        &mut self,
        signature: &crate::check::Signature,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if signature.result_loans.len() != signature.outputs.len() {
            return Err(error(
                "R106",
                "result relationship inventory is incomplete",
                span,
            ));
        }
        let returned = self.program.profile().is_returned_loans();
        let slot_work = signature
            .result_loans
            .len()
            .checked_mul(if returned { 1 } else { 2 })
            .ok_or_else(|| error("R100", "result contract work overflow", span))?;
        self.steps = self
            .steps
            .checked_add(slot_work)
            .filter(|steps| *steps <= self.limits.max_steps)
            .ok_or_else(|| error("R100", "result contract work budget exhausted", span))?;
        if !returned && signature.result_loans.iter().any(Option::is_some) {
            return Err(error(
                "R106",
                "returned loans require their explicit source profile",
                span,
            ));
        }
        for relation in signature.result_loans.iter().flatten() {
            self.steps = self
                .steps
                .checked_add(relation.path.len().saturating_add(1))
                .filter(|steps| *steps <= self.limits.max_steps)
                .ok_or_else(|| error("R100", "result contract work budget exhausted", span))?;
            if relation.path.len() > 128 {
                return Err(error("R105", "result path depth exceeded", span));
            }
            if !self.program.profile().is_shared()
                && relation
                    .path
                    .iter()
                    .any(|step| !matches!(step, crate::ast::LoanPathStep::RecordField(_)))
            {
                return Err(error(
                    "R106",
                    "shared payload returned paths need original shared source",
                    span,
                ));
            }
        }
        Ok(())
    }
    // Keep call entry/exit working sets off the recursive body frame.
    #[inline(never)]
    fn call_inner(
        &mut self,
        name: &str,
        args: &mut [Operand],
        span: Span,
    ) -> Result<Vec<Operand>, Diagnostic> {
        let call_floor = self.next_order.get();
        self.tick(span)?;
        if self.depth >= self.limits.max_call_depth.min(128) {
            return Err(error("R101", "call depth budget exhausted", span));
        }
        let program = self.program;
        let (function_index, function) = program
            .program
            .functions
            .iter()
            .enumerate()
            .find(|(_, f)| f.name == name)
            .ok_or_else(|| error("R010", format!("unknown function {name}"), span))?;
        let signature = &program.signatures[name];
        let (mut stack, mut locals, input_views) =
            self.stage_call_frame(function_index, function, signature, args, span)?;
        if let Some(observer) = self.observer.as_deref_mut() {
            observer.enter(&function.name, span);
        }
        self.depth += 1;
        let result = self.block_mode(&function.body, &mut stack, &mut locals, true);
        if let Some(observer) = self.observer.as_deref_mut() {
            observer.leave();
        }
        self.depth -= 1;
        if let Err(error) = result {
            self.unwind_loans(call_floor);
            cleanup_owned(&mut stack, &mut locals, call_floor, &mut Vec::new());
            return Err(error);
        }
        self.finish_call_frame(
            function,
            signature,
            args,
            stack,
            locals,
            input_views,
            call_floor,
        )
    }
    // Only the small live stack/local containers survive recursive execution.
    // Entry validation and result/drop work run on separate, nonrecursive frames.
    #[inline(never)]
    fn stage_call_frame(
        &mut self,
        function_index: usize,
        function: &crate::ast::Function,
        signature: &crate::check::Signature,
        args: &mut [Operand],
        span: Span,
    ) -> Result<CallFrame, Diagnostic> {
        let program = self.program;
        let name = &function.name;
        self.validate_call_relationships(signature, span)?;
        if !args
            .iter()
            .map(|operand| crate::ast::InterfaceSort::Data(operand.ty()))
            .eq(signature.inputs.iter().copied())
        {
            return Err(error(
                "R010",
                format!("arguments do not match {name}'s signature"),
                span,
            ));
        }
        if args.len() > self.limits.max_stack_values {
            return Err(error("R103", "stack value budget exhausted", span));
        }
        if !self.join_indexed.contains(&function_index)
            && (program
                .join_transfers()
                .range((function_index, 0)..=(function_index, usize::MAX))
                .next()
                .is_some()
                || program
                    .field_actions()
                    .range((function_index, 0)..=(function_index, usize::MAX))
                    .next()
                    .is_some())
        {
            let (lookup, field_lookup) = reference_join_lookup(
                program,
                function_index,
                &mut self.steps,
                self.limits.max_steps,
            )?;
            let count = self
                .join_moves
                .len()
                .checked_add(lookup.len())
                .and_then(|n| n.checked_add(self.field_actions.len()))
                .and_then(|n| n.checked_add(field_lookup.len()))
                .ok_or_else(|| error("R105", "join index size overflow", span))?;
            let bytes = count
                .checked_mul(
                    std::mem::size_of::<(usize, &[usize])>()
                        + std::mem::size_of::<(usize, &crate::kir::FieldActionAuthority)>(),
                )
                .and_then(|n| n.checked_add((self.join_indexed.len() + 1) * 64))
                .and_then(|n| n.checked_add(self.argument_staging_bytes))
                .filter(|n| *n <= 1_048_576)
                .ok_or_else(|| error("R105", "reference join index budget exceeded", span))?;
            let _ = bytes; // logical retained lookup/key metadata, independent of payload heap
            let work = count.saturating_mul(count.max(1).ilog2() as usize + 2);
            if work > self.limits.max_steps.saturating_sub(self.steps) {
                return Err(error(
                    "R100",
                    "reference join index sort budget exhausted",
                    span,
                ));
            }
            self.join_moves
                .try_reserve_exact(lookup.len())
                .map_err(|_| error("R105", "reference join index allocation failed", span))?;
            self.field_actions
                .try_reserve_exact(field_lookup.len())
                .map_err(|_| error("R105", "reference field index allocation failed", span))?;
            self.steps += work;
            self.join_moves.extend(lookup);
            self.field_actions.extend(field_lookup);
            self.field_actions
                .sort_unstable_by_key(|(address, _)| *address);
            self.join_moves
                .sort_unstable_by_key(|(address, _)| *address);
            self.join_indexed.insert(function_index);
        }
        let (prepared, input_views) = self.stage_call_arguments(function, signature, args, span)?;
        let mut locals = Locals::new();
        let mut stack = Vec::new();
        if function.kind == FunctionKind::Word {
            stack = prepared;
        } else {
            for (param, arg) in function.params.iter().zip(prepared) {
                locals.insert(
                    param.name.clone(),
                    match arg {
                        Operand::Owned(handle) => Operand::Reference(bind_owner(handle)),
                        other => other,
                    },
                );
            }
        }
        Ok((stack, locals, input_views))
    }
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn finish_call_frame(
        &mut self,
        function: &crate::ast::Function,
        signature: &crate::check::Signature,
        args: &mut [Operand],
        mut stack: Vec<Operand>,
        mut locals: Locals,
        input_views: Vec<Option<Binding>>,
        call_floor: u64,
    ) -> Result<Vec<Operand>, Diagnostic> {
        if !stack
            .iter()
            .map(|operand| crate::ast::InterfaceSort::Data(operand.ty()))
            .eq(function.outputs.iter().copied())
        {
            let diagnostic = error("R011", "result signature mismatch", function.span);
            self.unwind_loans(call_floor);
            cleanup_owned(&mut stack, &mut locals, call_floor, &mut Vec::new());
            return Err(diagnostic);
        }
        let results = match self.stage_call_results(
            function,
            signature,
            &mut stack,
            &input_views,
            call_floor,
        ) {
            Ok(results) => results,
            Err(diagnostic) => {
                self.unwind_loans(call_floor);
                cleanup_owned(&mut stack, &mut locals, call_floor, &mut Vec::new());
                return Err(diagnostic);
            }
        };
        // Match the verifier's reverse-order drop flags for owned parameters.
        for parameter in function.params.iter().rev() {
            if parameter.mode == ParameterMode::Take
                && let Some(Operand::Reference(binding)) = locals.get(&parameter.name)
                && let Some(handle) = binding.value.borrow_mut().take()
            {
                retire_owner(handle);
            }
        }
        for (arg, mode) in args.iter_mut().zip(&signature.modes) {
            if matches!(mode, ParameterMode::In | ParameterMode::InOut) {
                if let Operand::Reference(binding) = arg
                    && binding.temporary
                {
                    if let Some(loan) = &binding.loan {
                        loan.auto_end.set(true);
                        if loan.children.get() == 0 {
                            loan.finish();
                        }
                    }
                    binding.value.borrow_mut().take();
                }
                *arg = Operand::Retired(arg.ty());
            }
        }
        for value in locals.values() {
            if let Operand::Reference(binding) = value
                && binding
                    .loan
                    .as_ref()
                    .is_some_and(|loan| loan.order >= call_floor)
            {
                binding.value.borrow_mut().take();
            }
        }
        Ok(results)
    }
    // Result preflight must not occupy every recursive call frame. This helper
    // runs only after the body returns; publication and cleanup order are unchanged.
    #[inline(never)]
    fn stage_call_results(
        &mut self,
        function: &crate::ast::Function,
        signature: &crate::check::Signature,
        stack: &mut [Operand],
        input_views: &[Option<Binding>],
        call_floor: u64,
    ) -> Result<Vec<Operand>, Diagnostic> {
        let mut results = Vec::new();
        let preparation = (|| -> Result<(), Diagnostic> {
            let lookup_bytes = self.reference_metadata_bytes(function.span)?;
            let bytes = stack
                .len()
                .checked_mul(std::mem::size_of::<Operand>() + std::mem::size_of::<OwnerHandle>())
                .and_then(|bytes| bytes.checked_add(self.argument_staging_bytes))
                .and_then(|bytes| bytes.checked_add(lookup_bytes))
                .filter(|bytes| *bytes <= 1_048_576)
                .ok_or_else(|| {
                    error(
                        "R105",
                        "call result metadata budget exhausted",
                        function.span,
                    )
                })?;
            let _ = bytes;
            results.try_reserve_exact(stack.len()).map_err(|_| {
                error(
                    "R105",
                    "call result staging allocation failed",
                    function.span,
                )
            })?;
            let mut roots = Vec::new();
            roots
                .try_reserve_exact(stack.len())
                .map_err(|_| error("R105", "call result owner allocation failed", function.span))?;
            let mut views: Vec<Option<Binding>> = Vec::new();
            views.try_reserve_exact(stack.len()).map_err(|_| {
                error(
                    "R105",
                    "result view staging allocation failed",
                    function.span,
                )
            })?;
            let view_count = signature.result_loans.iter().flatten().count();
            if self
                .loans
                .len()
                .checked_add(view_count)
                .is_none_or(|count| count > self.limits.max_stack_values.min(4096))
            {
                return Err(error(
                    "R105",
                    "result control reservation budget exceeded",
                    function.span,
                ));
            }
            self.loans
                .try_reserve_exact(view_count)
                .map_err(|_| error("R105", "result control reservation failed", function.span))?;
            self.steps = self
                .steps
                .checked_add(self.loans.len())
                .filter(|steps| *steps <= self.limits.max_steps)
                .ok_or_else(|| {
                    error(
                        "R100",
                        "result control work budget exhausted",
                        function.span,
                    )
                })?;
            let mut metadata_bytes = self
                .loans
                .iter()
                .filter_map(Weak::upgrade)
                .try_fold(0usize, |total, loan| {
                    loan.path
                        .len()
                        .checked_mul(std::mem::size_of::<usize>())
                        .and_then(|bytes| total.checked_add(bytes))
                        .and_then(|n| {
                            loan.footprint_nodes
                                .checked_mul(std::mem::size_of::<(u8, usize)>())
                                .and_then(|bytes| n.checked_add(bytes))
                        })
                        .and_then(|n| n.checked_add(256))
                        .and_then(|n| n.checked_add(loan.extra_bytes))
                })
                .ok_or_else(|| error("R105", "result control metadata overflow", function.span))?;
            for (value, relation) in stack.iter().zip(&signature.result_loans) {
                if let Some(relation) = relation {
                    let input = input_views
                        .get(relation.input)
                        .and_then(Option::as_ref)
                        .ok_or_else(|| {
                            error("R106", "invalid result input relationship", function.span)
                        })?;
                    let binding = self.prepare_return_view(
                        value,
                        input,
                        relation,
                        &mut metadata_bytes,
                        function.span,
                    )?;
                    let loan = binding.loan.as_ref().unwrap();
                    for previous in views.iter().flatten() {
                        self.tick(function.span)?;
                        let previous = previous.loan.as_ref().unwrap();
                        if previous.root == loan.root
                            && (previous.path.starts_with(&loan.path)
                                || loan.path.starts_with(&previous.path))
                            && (previous.mode.get() != ParameterMode::In
                                || loan.mode.get() != ParameterMode::In)
                        {
                            return Err(error(
                                "R106",
                                "returned result footprints conflict",
                                function.span,
                            ));
                        }
                    }
                    views.push(Some(binding));
                } else {
                    if self.is_owner(value.ty()) {
                        self.check_access(value, ParameterMode::Take, &[], function.span)?;
                        roots.push(owner_snapshot(value, function.span)?);
                    }
                    views.push(None);
                }
            }
            // Every candidate is authenticated and every destination reserved.
            // End transient descendants before activating caller-parent edges.
            self.take_call_roots(&roots, function.span)?;
            self.unwind_loans(call_floor);
            for (value, view) in stack.iter_mut().zip(views) {
                let result = if let Some(binding) = view {
                    let loan = binding.loan.as_ref().unwrap();
                    if let Some(parent) = &loan.parent {
                        parent.children.set(parent.children.get() + 1);
                    }
                    loan.active.set(true);
                    self.loans.push(Rc::downgrade(loan));
                    Operand::Reference(binding)
                } else if self.is_owner(value.ty()) {
                    let handle =
                        owner_snapshot(value, function.span).expect("preflight owner remains live");
                    if let Operand::Reference(binding) = value {
                        binding.value.borrow_mut().take();
                    }
                    Operand::Owned(handle)
                } else {
                    value.clone()
                };
                let ty = value.ty();
                *value = Operand::Retired(ty);
                results.push(result);
            }
            Ok(())
        })();
        preparation?;
        Ok(results)
    }
    // Argument preflight completes before recursive body execution. Its staging
    // containers and temporary root aliases need not survive on that call frame.
    #[inline(never)]
    fn stage_call_arguments(
        &mut self,
        function: &crate::ast::Function,
        signature: &crate::check::Signature,
        args: &mut [Operand],
        span: Span,
    ) -> Result<(Vec<Operand>, Vec<Option<Binding>>), Diagnostic> {
        let mut prepared = Vec::new();
        prepared
            .try_reserve_exact(args.len())
            .map_err(|_| error("R105", "call argument staging allocation failed", span))?;
        let owner_count = args.iter().filter(|arg| self.is_owner(arg.ty())).count();
        let mut aliases = Vec::new();
        aliases
            .try_reserve_exact(owner_count)
            .map_err(|_| error("R105", "call alias staging allocation failed", span))?;
        let mut taking = Vec::new();
        taking
            .try_reserve_exact(owner_count)
            .map_err(|_| error("R105", "call owner staging allocation failed", span))?;
        // Every fallible permission, alias, work and batch reservation precedes
        // any binding tombstone or event mutation.
        for (arg, mode) in args.iter().zip(&signature.modes) {
            if self.is_owner(arg.ty()) {
                self.tick(span)?;
                self.check_access(arg, *mode, &[], span)?;
                let handle = owner_snapshot(arg, span)?;
                permit_mode(&handle, *mode, span)?;
                let identity = match &handle {
                    OwnerHandle::Buffer(h) => Rc::as_ptr(&h.storage) as usize,
                    OwnerHandle::Record(h) => Rc::as_ptr(&h.storage) as usize,
                    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
                    OwnerHandle::Shared(h) => h.identity(),
                };
                aliases.push((identity, *mode));
                if *mode == ParameterMode::Take {
                    taking.push(handle.clone());
                }
                prepared.push(Operand::Owned(handle));
            } else {
                prepared.push(arg.clone());
            }
        }
        let sorting = aliases
            .len()
            .saturating_mul(aliases.len().max(1).ilog2() as usize + 1);
        if sorting > self.limits.max_steps.saturating_sub(self.steps) {
            return Err(error("R100", "call alias work budget exhausted", span));
        }
        self.steps += sorting;
        aliases.sort_unstable_by_key(|(identity, _)| *identity);
        if aliases.windows(2).any(|pair| {
            pair[0].0 == pair[1].0
                && (pair[0].1 != ParameterMode::In || pair[1].1 != ParameterMode::In)
        }) {
            return Err(error(
                "R106",
                "aliased exclusive or consuming call arguments",
                span,
            ));
        }
        let mut input_views = Vec::new();
        input_views
            .try_reserve_exact(args.len())
            .map_err(|_| error("R105", "input loan staging allocation failed", span))?;
        for (index, (arg, mode)) in args.iter().zip(&signature.modes).enumerate() {
            if self.is_owner(arg.ty()) && matches!(mode, ParameterMode::In | ParameterMode::InOut) {
                if signature
                    .result_loans
                    .iter()
                    .flatten()
                    .any(|loan| loan.input == index)
                    && !matches!(arg, Operand::Reference(_))
                {
                    return Err(error(
                        "R106",
                        "returned loan requires a surviving named owner or view",
                        span,
                    ));
                }
                let binding =
                    self.create_view(arg, &[], *mode, function.kind == FunctionKind::Word, span)?;
                binding.affine.set(function.kind == FunctionKind::Word);
                prepared[index] = Operand::Reference(binding.clone());
                input_views.push(Some(binding));
            } else {
                input_views.push(None);
            }
        }
        for (arg, mode) in args.iter().zip(&signature.modes) {
            if *mode == ParameterMode::Take && self.is_owner(arg.ty()) {
                self.check_access(arg, ParameterMode::Take, &[], span)?;
            }
        }
        self.take_call_roots(&taking, span)?;
        for ((original, value), mode) in args
            .iter_mut()
            .zip(prepared.iter_mut())
            .zip(&signature.modes)
        {
            if let Operand::Owned(handle) = value {
                if *mode == ParameterMode::Take
                    && let Operand::Reference(binding) = original
                {
                    binding.value.borrow_mut().take();
                }
                *original = Operand::Owned(handle.clone());
                handle.set_mode(*mode);
            } else if !self.is_owner(original.ty()) {
                *original = Operand::Retired(original.ty());
            }
        }
        Ok((prepared, input_views))
    }
    fn block(
        &mut self,
        block: &Block,
        stack: &mut Vec<Operand>,
        locals: &mut Locals,
    ) -> Result<(), Diagnostic> {
        self.block_mode(block, stack, locals, false)
    }
    fn block_mode(
        &mut self,
        block: &Block,
        stack: &mut Vec<Operand>,
        locals: &mut Locals,
        result_handoff: bool,
    ) -> Result<(), Diagnostic> {
        if self.frames >= self.limits.max_control_frames.min(128) {
            return Err(error(
                "R101",
                "combined control/call frame budget exhausted",
                block.first().map_or(Span::default(), |n| n.span),
            ));
        }
        let floor = self.next_order.get();
        self.frames += 1;
        let result = self.block_inner(block, stack, locals, result_handoff);
        self.frames -= 1;
        if result.is_err() {
            self.unwind_loans(floor);
            cleanup_owned(stack, locals, floor, &mut Vec::new());
        }
        result
    }
    #[inline(never)]
    fn variant_match_control(
        &mut self,
        node: &crate::ast::Node,
        stack: &mut Vec<Operand>,
        locals: &mut Locals,
    ) -> Result<(), Diagnostic> {
        let body = self.stage_variant_match(node, stack)?;
        self.block(body, stack, &mut locals.clone())?;
        self.consume_join_outputs(node, stack)?;
        Ok(())
    }
    #[inline(never)]
    fn stage_variant_match<'b>(
        &mut self,
        node: &'b crate::ast::Node,
        stack: &mut Vec<Operand>,
    ) -> Result<&'b Block, Diagnostic> {
        let NodeKind::VariantMatch { union_type, arms } = &node.kind else {
            unreachable!()
        };
        #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
        if stack
            .last()
            .is_some_and(|value| operand_loan(value).is_some())
            && matches!(
                owner_snapshot(stack.last().unwrap(), node.span)?,
                OwnerHandle::Shared(_)
            )
        {
            return self.stage_shared_variant_match(node, stack);
        }
        let (tag, payload) = self.take_variant_payload(*union_type, stack, node.span)?;
        let body = arms
            .iter()
            .find(|(case, _)| *case == tag)
            .map(|(_, body)| body)
            .ok_or_else(|| error("R010", "missing exhaustive arm", node.span))?;
        stack.push(payload);
        Ok(body)
    }
    #[inline(never)]
    fn copy_variant_operation(
        &mut self,
        node: &crate::ast::Node,
        stack: &mut Vec<Operand>,
    ) -> Result<(), Diagnostic> {
        let (union_type, variant) = match &node.kind {
            NodeKind::VariantTest {
                union_type,
                variant,
            }
            | NodeKind::VariantPayload {
                union_type,
                variant,
            } => (*union_type, *variant),
            _ => unreachable!(),
        };
        let Value::Variant(value) = scalar_pop(stack, node.span)? else {
            return Err(error("R010", "tagged value required", node.span));
        };
        let context = self.program.type_context();
        if value.ty != union_type
            || value.context != *context
            || context.variant_payload_type(value.ty, value.tag).is_err()
        {
            return Err(error("R010", "foreign or malformed variant", node.span));
        }
        if matches!(node.kind, NodeKind::VariantTest { .. }) {
            stack.push(Operand::Scalar(Value::Bool(value.tag == variant)));
        } else {
            if value.tag != variant {
                return Err(error(
                    "R010",
                    "wrong active tag before payload access",
                    node.span,
                ));
            }
            stack.push(Operand::Scalar(value.storage.payload.clone()));
        }
        Ok(())
    }
    #[inline(never)]
    fn reference_word(
        &mut self,
        name: &str,
        span: Span,
        stack: &mut Vec<Operand>,
        locals: &Locals,
    ) -> Result<(), Diagnostic> {
        if let Some(value) = locals.get(name) {
            stack.push(value.clone());
        } else if !self.builtin(name, stack, span)? {
            self.observe_call_site(stack, locals);
            let count = self
                .program
                .signatures
                .get(name)
                .ok_or_else(|| error("R010", "unknown word", span))?
                .inputs
                .len();
            if stack.len() < count {
                return Err(error("R010", "call stack underflow", span));
            }
            let start = stack.len() - count;
            let output_len = start
                .checked_add(self.program.signatures[name].outputs.len())
                .filter(|n| *n <= self.limits.max_stack_values)
                .ok_or_else(|| error("R103", "call output stack budget exhausted", span))?;
            stack
                .try_reserve_exact(output_len.saturating_sub(stack.len()))
                .map_err(|_| error("R105", "call output stack allocation failed", span))?;
            let mut args = Vec::new();
            args.try_reserve_exact(count)
                .map_err(|_| error("R105", "call input stack allocation failed", span))?;
            args.extend(stack.drain(start..));
            match self.call(name, &mut args, span) {
                Ok(results) => stack.extend(results),
                Err(diagnostic) => {
                    // split_off retained the caller's original capacity.
                    stack.append(&mut args);
                    return Err(diagnostic);
                }
            }
        }
        Ok(())
    }
    #[inline(never)]
    fn reference_field_with(
        &mut self,
        node: &crate::ast::Node,
        stack: &mut Vec<Operand>,
        locals: &Locals,
    ) -> Result<(), Diagnostic> {
        let NodeKind::FieldWith {
            record_type,
            field,
            mode,
            body,
        } = &node.kind
        else {
            unreachable!()
        };
        let receiver = operand_pop(stack, node.span)?;
        if receiver.ty() != *record_type {
            return Err(error("R010", "record projection type mismatch", node.span));
        }
        let binding = self.create_view(&receiver, &[*field], *mode, false, node.span)?;
        stack.push(Operand::Reference(binding.clone()));
        let result = self.block(body, stack, &mut locals.clone());
        if result.is_ok() {
            self.end_operand_view(&Operand::Reference(binding.clone()), node.span)?;
            self.end_temporary_view(&receiver, node.span)?;
        } else {
            binding.loan.as_ref().unwrap().finish();
            binding.value.borrow_mut().take();
        }
        if let Err(error) = result {
            // An older temporary receiver must participate in the
            // surrounding terminal chronology rather than drop
            // before newer owners still held in stack/locals.
            if matches!(&receiver, Operand::Owned(handle) if handle.mode() == ParameterMode::Take) {
                restore_projection_guard(stack, receiver);
            }
            return Err(error);
        }
        if let Operand::Owned(handle) = receiver
            && handle.mode() == ParameterMode::Take
        {
            retire_owner(handle);
        }
        Ok(())
    }
    // Leaf operations never recurse into a source block or function. Keep their
    // temporary working set out of the bounded recursive control/call frames.
    #[inline(never)]
    fn reference_leaf(
        &mut self,
        node: &crate::ast::Node,
        stack: &mut Vec<Operand>,
        locals: &mut Locals,
        declared: &mut Vec<Binding>,
    ) -> Result<(), Diagnostic> {
        match &node.kind {
            NodeKind::Cpu(_) => {
                return Err(error(
                    "R010",
                    "CPU operations cannot execute in the legacy reference evaluator",
                    node.span,
                ));
            }
            NodeKind::SharedOperation {
                operation,
                family,
                payload,
            } => {
                #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
                self.shared_operation(*operation, *family, payload, stack, node.span)?;
                #[cfg(not(all(not(target_family = "wasm"), target_has_atomic = "ptr")))]
                return Err(error(
                    "R010",
                    "shared reference storage unavailable on this host",
                    node.span,
                ));
            }
            NodeKind::VariantNew {
                union_type,
                variant,
            } => self.construct_variant(*union_type, *variant, stack, node.span)?,
            NodeKind::VariantTest { .. } | NodeKind::VariantPayload { .. } => {
                self.copy_variant_operation(node, stack)?
            }
            NodeKind::GenericCall { .. }
            | NodeKind::RecordNewExpr(_)
            | NodeKind::VariantNewExpr { .. }
            | NodeKind::VariantMatchExpr { .. }
            | NodeKind::RecordGetExpr { .. }
            | NodeKind::FieldWithExpr { .. }
            | NodeKind::FieldBorrowExpr { .. }
            | NodeKind::FieldActionExpr { .. } => {
                return Err(error(
                    "G901",
                    "source generic operations must be elaborated before reference execution",
                    node.span,
                ));
            }
            NodeKind::Trap => return Err(error("R012", "explicit trap", node.span)),
            NodeKind::ForeignCall(_) => {
                return Err(Diagnostic::new(
                    "F004",
                    "reference foreign calls unsupported",
                    node.span,
                ));
            }
            NodeKind::OctetLiteral { ty, data } => {
                let handle = self.allocate_octets(data, *ty, node.span)?;
                stack.push(Operand::Owned(OwnerHandle::Buffer(handle)));
            }
            NodeKind::OctetOperation(operation) => {
                self.octet_operation(*operation, stack, node.span)?
            }
            NodeKind::Push(value) => stack.push(Operand::Scalar((*value).into())),
            NodeKind::RecordNew(ty) => self.construct_record(*ty, stack, node.span)?,
            NodeKind::FieldAction { .. } => {
                let address = node as *const crate::ast::Node as usize;
                let index = self
                    .field_actions
                    .binary_search_by_key(&address, |(address, _)| *address)
                    .map_err(|_| {
                        error(
                            "R010",
                            "missing authenticated source field action",
                            node.span,
                        )
                    })?;
                let authority = self.field_actions[index].1;
                self.field_action(authority, stack, node.span)?;
            }
            NodeKind::RecordGet { record_type, field } => {
                let receiver = operand_pop(stack, node.span)?;
                if receiver.ty() != *record_type {
                    return Err(error("R010", "record projection type mismatch", node.span));
                }
                let value = self.read_record_field(&receiver, *field, node.span)?;
                let Operand::Scalar(value) = value else {
                    return Err(error(
                        "R106",
                        "owned fields require a scoped projection",
                        node.span,
                    ));
                };
                if let Operand::Owned(handle) = receiver
                    && handle.mode() == ParameterMode::Take
                {
                    retire_owner(handle);
                }
                stack.push(Operand::Scalar(value));
            }
            NodeKind::FieldBorrow {
                record_type,
                field,
                mode,
            } => {
                if !self.program.profile().is_returned_loans() {
                    return Err(error(
                        "R106",
                        "field.borrow requires the returned-loans source profile",
                        node.span,
                    ));
                }
                if !matches!(stack.last(), Some(Operand::Reference(_))) {
                    return Err(error(
                        "R106",
                        "field.borrow requires a surviving owner binding or authentic view",
                        node.span,
                    ));
                }
                let receiver = stack
                    .last()
                    .ok_or_else(|| error("R010", "field.borrow receiver missing", node.span))?;
                if receiver.ty() != *record_type {
                    return Err(error(
                        "R106",
                        "field.borrow nominal type mismatch",
                        node.span,
                    ));
                }
                let binding = self.create_view(receiver, &[*field], *mode, true, node.span)?;
                if let Operand::Reference(parent) = receiver
                    && parent.temporary
                {
                    if let Some(loan) = &parent.loan {
                        loan.auto_end.set(true);
                    }
                    parent.value.borrow_mut().take();
                }
                stack.pop();
                stack.push(Operand::Reference(binding));
            }
            NodeKind::Let(name) => {
                let mut value = operand_pop(stack, node.span)?;
                let value = if operand_loan(&value).is_some() {
                    let binding = self.move_view(&value, false, node.span)?;
                    declared.push(binding.clone());
                    Operand::Reference(binding)
                } else if self.is_owner(value.ty()) {
                    let handle =
                        match self.owner_argument(&mut value, ParameterMode::Take, node.span) {
                            Ok(handle) => handle,
                            Err(diagnostic) => {
                                stack.push(value);
                                return Err(diagnostic);
                            }
                        };
                    let binding = bind_owner(handle);
                    declared.push(binding.clone());
                    Operand::Reference(binding)
                } else {
                    value
                };
                if locals.insert(name.clone(), value).is_some() {
                    return Err(error("R010", "duplicate binding", node.span));
                }
            }
            _ => {
                return Err(error(
                    "R010",
                    "control node reached leaf evaluator",
                    node.span,
                ));
            }
        }
        Ok(())
    }
    #[inline(never)]
    fn reference_if(
        &mut self,
        node: &crate::ast::Node,
        stack: &mut Vec<Operand>,
        locals: &Locals,
    ) -> Result<(), Diagnostic> {
        let NodeKind::If {
            then_body,
            else_body,
        } = &node.kind
        else {
            unreachable!()
        };
        let test = boolean_pop(stack, node.span)?;
        self.block(
            if test { then_body } else { else_body },
            stack,
            &mut locals.clone(),
        )?;
        self.consume_join_outputs(node, stack)
    }
    #[inline(never)]
    fn reference_while(
        &mut self,
        node: &crate::ast::Node,
        stack: &mut Vec<Operand>,
        locals: &Locals,
    ) -> Result<(), Diagnostic> {
        let NodeKind::While { condition, body } = &node.kind else {
            unreachable!()
        };
        loop {
            self.tick(node.span)?;
            self.block(condition, stack, &mut locals.clone())?;
            if !boolean_pop(stack, node.span)? {
                return Ok(());
            }
            self.block(body, stack, &mut locals.clone())?;
        }
    }
    #[inline(never)]
    fn block_inner(
        &mut self,
        block: &Block,
        stack: &mut Vec<Operand>,
        locals: &mut Locals,
        result_handoff: bool,
    ) -> Result<(), Diagnostic> {
        let mut declared = Vec::new();
        for node in block {
            self.observe_node(node.span, stack, locals)?;
            self.tick(node.span)?;
            match &node.kind {
                NodeKind::SharedMatch { .. } => {
                    #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
                    {
                        self.shared_match_control(node, stack, locals)
                    }
                    #[cfg(not(all(not(target_family = "wasm"), target_has_atomic = "ptr")))]
                    {
                        Err(error(
                            "R010",
                            "shared reference storage unavailable on this host",
                            node.span,
                        ))
                    }
                }
                NodeKind::VariantMatch { .. } => self.variant_match_control(node, stack, locals),
                NodeKind::OctetWith { text, body } => {
                    self.octet_projection(*text, body, stack, locals, node.span)
                }
                NodeKind::FieldWith { .. } => self.reference_field_with(node, stack, locals),
                NodeKind::If { .. } => self.reference_if(node, stack, locals),
                NodeKind::While { .. } => self.reference_while(node, stack, locals),
                NodeKind::Word(name) => self.reference_word(name, node.span, stack, locals),
                _ => self.reference_leaf(node, stack, locals, &mut declared),
            }?;
            if stack.len() > self.limits.max_stack_values {
                return Err(error("R103", "stack value budget exhausted", node.span));
            }
        }
        self.finish_block(stack, declared, result_handoff)
    }
    // Drop/publication temporaries must not inflate every recursive block.
    #[inline(never)]
    fn finish_block(
        &mut self,
        stack: &mut [Operand],
        declared: Vec<Binding>,
        result_handoff: bool,
    ) -> Result<(), Diagnostic> {
        // Materialize a lexical local's escaping owner before drop flags run.
        for operand in stack.iter_mut() {
            let escapes = match operand {
                Operand::Reference(binding) => {
                    declared.iter().any(|local| Rc::ptr_eq(local, binding))
                }
                _ => false,
            };
            if escapes {
                *operand = if operand_loan(operand).is_some() {
                    Operand::Reference(self.move_view(operand, true, Span::default())?)
                } else {
                    Operand::Owned(self.owner_argument(
                        operand,
                        ParameterMode::Take,
                        Span::default(),
                    )?)
                };
            }
        }
        for binding in declared.into_iter().rev() {
            if let Some(loan) = &binding.loan {
                // The function exit authenticates and collapses these local
                // ancestors before ending them. Lexical blocks cannot do so.
                if result_handoff && loan.active.get() && loan.children.get() != 0 {
                    continue;
                }
                if binding.value.borrow().is_some() && loan.active.get() {
                    loan.end(Span::default())?;
                }
            }
            if binding.loan.is_none() && binding.value.borrow().is_some() {
                self.check_access(
                    &Operand::Reference(binding.clone()),
                    ParameterMode::Take,
                    &[],
                    Span::default(),
                )?;
            }
            if let Some(handle) = binding.value.borrow_mut().take()
                && binding.loan.is_none()
            {
                retire_owner(handle);
            }
        }
        Ok(())
    }
    fn builtin(
        &mut self,
        name: &str,
        stack: &mut Vec<Operand>,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        match name {
            "buffer.new" => {
                let length = index_pop(stack, span)?;
                let length = usize::try_from(length)
                    .map_err(|_| error("R105", "negative buffer length", span))?;
                let bytes = length
                    .checked_mul(8)
                    .ok_or_else(|| error("R105", "buffer byte length overflow", span))?;
                if bytes
                    > self
                        .limits
                        .max_heap_bytes
                        .saturating_sub(self.heap.get())
                        .saturating_sub(self.record_heap.load(Ordering::Relaxed))
                {
                    return Err(error("R105", "heap byte budget exceeded", span));
                }
                let mut values = Vec::new();
                values
                    .try_reserve_exact(length)
                    .map_err(|_| error("R105", "buffer allocation failed", span))?;
                values.resize(length, 0);
                stack.push(Operand::Owned(OwnerHandle::Buffer(
                    self.allocate(values, span)?,
                )));
            }
            "buffer.len" => {
                let receiver = stack
                    .last()
                    .ok_or_else(|| error("R010", "stack underflow", span))?;
                self.check_access(receiver, ParameterMode::In, &[], span)?;
                #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
                if let OwnerHandle::Shared(handle) = owner_snapshot(receiver, span)? {
                    let length = self.shared_buffer_operation(&handle, None, span)?;
                    self.end_temporary_view(receiver, span)?;
                    stack.pop();
                    stack.push(Operand::Scalar(Value::I64(length)));
                    return Ok(true);
                }
                let buffer = buffer_argument(receiver.clone(), ParameterMode::In, span)?;
                let length = buffer.storage.borrow().values.len();
                self.end_temporary_view(receiver, span)?;
                stack.pop();
                stack.push(Operand::Scalar(Value::I64(length as i64)));
            }
            "buffer.get" | "buffer.set" => {
                let count = if name == "buffer.set" { 3 } else { 2 };
                let start = stack
                    .len()
                    .checked_sub(count)
                    .ok_or_else(|| error("R010", "stack underflow", span))?;
                let integer = |value: &Operand| match value {
                    Operand::Scalar(Value::I64(value)) => Ok(*value),
                    _ => Err(error("R010", "expected i64 index/value", span)),
                };
                let index = integer(&stack[start + 1])?;
                let value = if count == 3 {
                    Some(integer(&stack[start + 2])?)
                } else {
                    None
                };
                self.check_access(
                    &stack[start],
                    if value.is_some() {
                        ParameterMode::InOut
                    } else {
                        ParameterMode::In
                    },
                    &[],
                    span,
                )?;
                #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
                if let OwnerHandle::Shared(handle) = owner_snapshot(&stack[start], span)? {
                    if value.is_some() {
                        return Err(error("R106", "shared payload storage is immutable", span));
                    }
                    let result = self.shared_buffer_operation(&handle, Some(index), span)?;
                    self.end_temporary_view(&stack[start], span)?;
                    stack.truncate(start);
                    stack.push(Operand::Scalar(Value::I64(result)));
                    return Ok(true);
                }
                let buffer = buffer_argument(
                    stack[start].clone(),
                    if value.is_some() {
                        ParameterMode::InOut
                    } else {
                        ParameterMode::In
                    },
                    span,
                )?;
                let result = {
                    let mut storage = buffer.storage.borrow_mut();
                    let index = usize::try_from(index)
                        .ok()
                        .filter(|n| *n < storage.values.len())
                        .ok_or_else(|| error("R005", "buffer index out of bounds", span))?;
                    if let Some(value) = value {
                        storage.values[index] = value;
                        None
                    } else {
                        Some(storage.values[index])
                    }
                };
                drop(buffer);
                self.end_temporary_view(&stack[start], span)?;
                stack.truncate(start);
                if let Some(value) = result {
                    stack.push(Operand::Scalar(Value::I64(value)));
                }
            }
            "drop" | "buffer.drop" => {
                let mut value = operand_pop(stack, span)?;
                if matches!(&value, Operand::Reference(binding) if binding.loan.is_some() && binding.affine.get())
                    && name == "drop"
                {
                    if let Err(diagnostic) = self.end_operand_view(&value, span) {
                        stack.push(value);
                        return Err(diagnostic);
                    }
                } else if self.is_owner(value.ty()) {
                    match self.owner_argument(&mut value, ParameterMode::Take, span) {
                        Ok(handle) => retire_owner(handle),
                        Err(diagnostic) => {
                            stack.push(value);
                            return Err(diagnostic);
                        }
                    }
                }
            }
            "dup" => {
                let value = scalar_pop(stack, span)?;
                if !self
                    .program
                    .type_context()
                    .capabilities_of(value.ty())
                    .is_ok_and(|caps| caps.copy)
                {
                    return Err(error("R106", "value is not Copy", span));
                }
                stack.extend([Operand::Scalar(value.clone()), Operand::Scalar(value)]);
            }
            "swap" => {
                let b = operand_pop(stack, span)?;
                let a = operand_pop(stack, span)?;
                stack.extend([b, a]);
            }
            "over" => {
                if stack.len() < 2 {
                    return Err(error("R010", "stack underflow", span));
                }
                let value = stack[stack.len() - 2].clone();
                if !self
                    .program
                    .type_context()
                    .capabilities_of(value.ty())
                    .is_ok_and(|caps| caps.copy)
                {
                    return Err(error("R106", "value is not Copy", span));
                }
                stack.push(value);
            }
            "rot" => {
                let c = operand_pop(stack, span)?;
                let b = operand_pop(stack, span)?;
                let a = operand_pop(stack, span)?;
                stack.extend([b, c, a]);
            }
            "print" | "println" => {
                let value = scalar_pop(stack, span)?;
                if !value.ty().is_scalar() {
                    return Err(error("R010", "print requires a scalar value", span));
                }
                let mut text = value.to_string();
                if name == "println" {
                    text.push('\n');
                }
                if text.len()
                    > self
                        .limits
                        .max_output_bytes
                        .saturating_sub(self.output_bytes)
                {
                    return Err(error("R102", "output byte budget exhausted", span));
                }
                if let Some(writer) = &mut self.writer {
                    writer.emit(&text, span, false)?;
                }
                self.output_bytes += text.len();
                if self.capture_output {
                    self.output.push_str(&text);
                }
            }
            "and" | "or" => {
                let b = boolean(scalar_pop(stack, span)?, span)?;
                let a = boolean(scalar_pop(stack, span)?, span)?;
                stack.push(Operand::Scalar(Value::Bool(if name == "and" {
                    a && b
                } else {
                    a || b
                })));
            }
            "not" => {
                let a = boolean(scalar_pop(stack, span)?, span)?;
                stack.push(Operand::Scalar(Value::Bool(!a)));
            }
            "neg" => {
                let value = scalar_pop(stack, span)?;
                stack.push(Operand::Scalar(match value {
                    Value::I64(v) => Value::I64(v.wrapping_neg()),
                    Value::I32(v) => Value::I32(v.wrapping_neg()),
                    Value::F32(v) => Value::F32(-v),
                    Value::F64(v) => Value::F64(-v),
                    _ => return Err(error("R010", "numeric operand required", span)),
                }));
            }
            "i32.cast" | "i64.cast" | "f32.cast" | "f64.cast" => {
                let value = scalar_pop(stack, span)?;
                stack.push(Operand::Scalar(cast(value, name, span)?));
            }
            "+" | "-" | "*" | "/" | "%" | "<<" | ">>" | "&" | "|" | "^" | "==" | "!=" | "<"
            | "<=" | ">" | ">=" => {
                let b = scalar_pop(stack, span)?;
                let a = scalar_pop(stack, span)?;
                stack.push(Operand::Scalar(binary(a, b, name, span)?));
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

fn error(code: &'static str, message: impl Into<String>, span: Span) -> Diagnostic {
    let diagnostic = Diagnostic::new(code, message, span);
    #[cfg(test)]
    allocation_free_cleanup_tests::diagnostic_published();
    diagnostic
}
fn boolean(value: Value, span: Span) -> Result<bool, Diagnostic> {
    if let Value::Bool(v) = value {
        Ok(v)
    } else {
        Err(error("R010", "condition requires bool", span))
    }
}

pub(crate) fn binary(a: Value, b: Value, op: &str, span: Span) -> Result<Value, Diagnostic> {
    macro_rules! integer {
        ($a:expr,$b:expr,$variant:ident,$bits:expr,$min:expr) => {{
            let a = $a;
            let b = $b;
            match op {
                "+" => Value::$variant(a.wrapping_add(b)),
                "-" => Value::$variant(a.wrapping_sub(b)),
                "*" => Value::$variant(a.wrapping_mul(b)),
                "/" | "%" => {
                    if b == 0 {
                        return Err(error("R001", "division or remainder by zero", span));
                    }
                    if a == $min && b == -1 {
                        return Err(error("R002", "signed division or remainder overflow", span));
                    }
                    Value::$variant(if op == "/" { a / b } else { a % b })
                }
                "<<" | ">>" => {
                    if !(0..$bits).contains(&b) {
                        return Err(error("R003", "shift count outside operand width", span));
                    }
                    Value::$variant(if op == "<<" {
                        a.wrapping_shl(b as u32)
                    } else {
                        a.wrapping_shr(b as u32)
                    })
                }
                "&" => Value::$variant(a & b),
                "|" => Value::$variant(a | b),
                "^" => Value::$variant(a ^ b),
                "==" => Value::Bool(a == b),
                "!=" => Value::Bool(a != b),
                "<" => Value::Bool(a < b),
                "<=" => Value::Bool(a <= b),
                ">" => Value::Bool(a > b),
                ">=" => Value::Bool(a >= b),
                _ => return Err(error("R010", "invalid integer operation", span)),
            }
        }};
    }
    macro_rules! float {
        ($a:expr,$b:expr,$variant:ident) => {{
            let a = $a;
            let b = $b;
            match op {
                "+" => Value::$variant(a + b),
                "-" => Value::$variant(a - b),
                "*" => Value::$variant(a * b),
                "/" => Value::$variant(a / b),
                "==" => Value::Bool(a == b),
                "!=" => Value::Bool(a != b),
                "<" => Value::Bool(a < b),
                "<=" => Value::Bool(a <= b),
                ">" => Value::Bool(a > b),
                ">=" => Value::Bool(a >= b),
                _ => return Err(error("R010", "invalid floating-point operation", span)),
            }
        }};
    }
    Ok(match (a, b) {
        (Value::I64(a), Value::I64(b)) => integer!(a, b, I64, 64, i64::MIN),
        (Value::I32(a), Value::I32(b)) => integer!(a, b, I32, 32, i32::MIN),
        (Value::F32(a), Value::F32(b)) => float!(a, b, F32),
        (Value::F64(a), Value::F64(b)) => float!(a, b, F64),
        (Value::Bool(a), Value::Bool(b)) => match op {
            "==" => Value::Bool(a == b),
            "!=" => Value::Bool(a != b),
            _ => return Err(error("R010", "invalid boolean operation", span)),
        },
        _ => return Err(error("R010", "operand types do not match", span)),
    })
}
pub(crate) fn cast(value: Value, name: &str, span: Span) -> Result<Value, Diagnostic> {
    let fail = || error("R004", "numeric conversion outside target range", span);
    if value.ty() == Type::Bool {
        return Err(error("R010", "numeric conversion requires number", span));
    }
    Ok(match name {
        "i32.cast" => Value::I32(match value {
            Value::I32(v) => v,
            Value::I64(v) => i32::try_from(v).map_err(|_| fail())?,
            Value::F32(v) => {
                let n = v as f64;
                if !n.is_finite() || !(-2147483648.0..2147483648.0).contains(&n.trunc()) {
                    return Err(fail());
                }
                v as i32
            }
            Value::F64(v) => {
                if !v.is_finite() || !(-2147483648.0..2147483648.0).contains(&v.trunc()) {
                    return Err(fail());
                }
                v as i32
            }
            _ => return Err(fail()),
        }),
        "i64.cast" => Value::I64(match value {
            Value::I64(v) => v,
            Value::I32(v) => v as i64,
            Value::F32(v) => {
                let n = v as f64;
                if !n.is_finite()
                    || !(-9223372036854775808.0..9223372036854775808.0).contains(&n.trunc())
                {
                    return Err(fail());
                }
                v as i64
            }
            Value::F64(v) => {
                if !v.is_finite()
                    || !(-9223372036854775808.0..9223372036854775808.0).contains(&v.trunc())
                {
                    return Err(fail());
                }
                v as i64
            }
            _ => return Err(fail()),
        }),
        "f32.cast" => Value::F32(match value {
            Value::I64(v) => v as f32,
            Value::I32(v) => v as f32,
            Value::F32(v) => v,
            Value::F64(v) => {
                if v.is_finite() && v.abs() > f32::MAX as f64 {
                    return Err(fail());
                }
                v as f32
            }
            _ => return Err(fail()),
        }),
        "f64.cast" => Value::F64(match value {
            Value::I64(v) => v as f64,
            Value::I32(v) => v as f64,
            Value::F32(v) => v as f64,
            Value::F64(v) => v,
            _ => return Err(fail()),
        }),
        _ => return Err(error("R010", "unknown conversion", span)),
    })
}

#[cfg(test)]
mod owning_preflight_budget_tests {
    use super::*;

    #[test]
    fn duplicate_zero_leaf_partial_roots_reject_before_rekey() {
        let next = Cell::new(100);
        let record = OwnerRecordHandle {
            storage: Rc::new(RefCell::new(OwnerRecordStorage {
                active_variant: None,
                cleanup_parent: None,
                ty: Type::Defined(6),
                fields: vec![OwnerField::Hole],
                owner_order: 30,
                revision: 2,
                _reservation: RecordReservation {
                    heap: Arc::new(AtomicUsize::new(0)),
                    bytes: 0,
                },
            })),
            mode: ParameterMode::Take,
        };
        let mut steps = 0;
        let mut work = OwnerWork {
            steps: &mut steps,
            max_steps: 1000,
            staging_bytes: 0,
            max_staging_bytes: 4096,
        };
        let roots = [
            OwnerHandle::Record(record.clone()),
            OwnerHandle::Record(record.clone()),
        ];
        assert_eq!(
            rekey_owners(&roots, &next, Span::default(), &mut work)
                .unwrap_err()
                .code,
            "R106"
        );
        assert_eq!(next.get(), 100);
        assert_eq!(record.storage.borrow().owner_order, 30);
        assert_eq!(record.storage.borrow().revision, 2);
        assert!(matches!(
            record.storage.borrow().fields[0],
            OwnerField::Hole
        ));
    }

    #[test]
    fn field_replacement_second_leaf_failure_preserves_readable_inputs() {
        let checked = crate::compile_with_profile(
            "record Pair {left Buffer<i64>,right Buffer<i64>} record Outer {pair Pair,marker i64} fn main() effects [] {}",
            &crate::Limits::default(), crate::check::LanguageProfile::DataTypesExperiment0,
        ).unwrap();
        let pair_ty = checked
            .program()
            .type_origins
            .iter()
            .find(|ty| ty.name == "Pair")
            .unwrap()
            .ty;
        let outer_ty = checked
            .program()
            .type_origins
            .iter()
            .find(|ty| ty.name == "Outer")
            .unwrap()
            .ty;
        for (max_steps, max_bytes, code, alias, hole, wrap) in [
            (6, 4096, "R100", false, false, false),
            (1000, 80, "R105", false, false, false),
            (1000, 4096, "R106", true, false, false),
            (1000, 4096, "R106", false, true, false),
            (1000, 4096, "R105", false, false, true),
        ] {
            let limits = RunLimits {
                max_steps,
                max_heap_bytes: max_bytes,
                ..Default::default()
            };
            let heap = Rc::new(Cell::new(80));
            let next = Rc::new(Cell::new(100));
            let trace = Rc::new(RefCell::new(ResourceTrace::new(16).unwrap()));
            let buffer = |length: usize, order| BufferHandle {
                storage: Rc::new(RefCell::new(BufferStorage {
                    view: None,
                    octets: None,
                    ty: Type::BufferI64,
                    values: vec![order as i64; length],
                    heap: heap.clone(),
                    bytes: length * 8,
                    owner_order: Cell::new(order),
                    next_order: next.clone(),
                    trace: Some(trace.clone()),
                })),
                mode: ParameterMode::Take,
            };
            let old_left = buffer(1, 10);
            let old_right = buffer(2, 20);
            let new_left = buffer(3, 40);
            let new_right = buffer(4, 50);
            let record = |ty, fields, order| OwnerRecordHandle {
                storage: Rc::new(RefCell::new(OwnerRecordStorage {
                    active_variant: None,
                    cleanup_parent: None,
                    ty,
                    fields,
                    owner_order: order,
                    revision: 1,
                    _reservation: RecordReservation {
                        heap: Arc::new(AtomicUsize::new(0)),
                        bytes: 0,
                    },
                })),
                mode: ParameterMode::Take,
            };
            let old_pair = record(
                pair_ty,
                vec![
                    OwnerField::Present(Operand::Owned(OwnerHandle::Buffer(old_left.clone()))),
                    OwnerField::Present(Operand::Owned(OwnerHandle::Buffer(old_right.clone()))),
                ],
                30,
            );
            let incoming_pair = record(
                pair_ty,
                vec![
                    OwnerField::Present(Operand::Owned(OwnerHandle::Buffer(new_left.clone()))),
                    OwnerField::Present(Operand::Owned(OwnerHandle::Buffer(new_right.clone()))),
                ],
                60,
            );
            let parent = record(
                outer_ty,
                vec![
                    OwnerField::Present(Operand::Owned(OwnerHandle::Record(old_pair.clone()))),
                    OwnerField::Present(Operand::Scalar(Value::I64(77))),
                ],
                35,
            );
            if hole {
                incoming_pair.storage.borrow_mut().fields[1] = OwnerField::Hole;
            }
            if wrap {
                parent.storage.borrow_mut().revision = u64::MAX;
            }
            let incoming_binding = bind_owner(OwnerHandle::Record(if alias {
                old_pair.clone()
            } else {
                incoming_pair.clone()
            }));
            let parent_binding = bind_owner(OwnerHandle::Record(parent.clone()));
            let mut stack = vec![
                Operand::Reference(incoming_binding.clone()),
                Operand::Reference(parent_binding.clone()),
            ];
            let mut runtime = Runtime {
                active_octet_views: Rc::new(Cell::new(0)),
                loans: Vec::new(),
                program: (&checked).into(),
                limits: &limits,
                steps: 0,
                depth: 0,
                frames: 0,
                output: String::new(),
                output_bytes: 0,
                capture_output: true,
                writer: None,
                observer: None,
                heap: heap.clone(),
                record_heap: Arc::new(AtomicUsize::new(0)),
                next_order: next.clone(),
                trace: Some(trace.clone()),
                argument_staging_bytes: 0,
                join_moves: vec![],
                field_actions: vec![],
                join_indexed: BTreeSet::new(),
                #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
                shared_schemas: None,
                #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
                shared_imports: Vec::new(),
            };
            let authority = crate::kir::FieldActionAuthority {
                record_type: outer_ty,
                field: 0,
                action: crate::ast::FieldAction::Replace,
                retained_parent: true,
            };
            assert_eq!(
                runtime
                    .field_action(&authority, &mut stack, Span::default())
                    .unwrap_err()
                    .code,
                code
            );
            assert_eq!(stack.len(), 2);
            assert!(incoming_binding.value.borrow().is_some());
            assert!(parent_binding.value.borrow().is_some());
            assert_eq!(
                parent.storage.borrow().revision,
                if wrap { u64::MAX } else { 1 }
            );
            assert_eq!(parent.storage.borrow().owner_order, 35);
            assert_eq!(next.get(), 100);
            for (buffer, length, order) in [
                (&old_left, 1, 10),
                (&old_right, 2, 20),
                (&new_left, 3, 40),
                (&new_right, 4, 50),
            ] {
                assert_eq!(buffer.storage.borrow().values, vec![order as i64; length]);
                assert_eq!(buffer.storage.borrow().owner_order.get(), order);
            }
            let marker = runtime
                .read_record_field(&Operand::Reference(parent_binding), 1, Span::default())
                .unwrap();
            assert!(matches!(marker, Operand::Scalar(Value::I64(77))));
            let old = runtime
                .read_record_field(&stack[1], 0, Span::default())
                .unwrap();
            let left = runtime.read_record_field(&old, 0, Span::default()).unwrap();
            assert!(
                matches!(left, Operand::Owned(OwnerHandle::Buffer(ref buffer)) if buffer.storage.borrow().values == vec![10])
            );
            assert!(trace.borrow().releases().is_empty());
            assert_eq!(heap.get(), 80);
        }
    }

    #[test]
    fn second_leaf_work_failure_and_staging_failure_leave_entire_owner_live() {
        let next = Rc::new(Cell::new(100));
        let heap = Rc::new(Cell::new(24));
        let buffer = |length: usize, order| BufferHandle {
            storage: Rc::new(RefCell::new(BufferStorage {
                view: None,
                octets: None,
                ty: Type::BufferI64,
                values: vec![7; length],
                heap: heap.clone(),
                bytes: length * 8,
                owner_order: Cell::new(order),
                next_order: next.clone(),
                trace: None,
            })),
            mode: ParameterMode::Take,
        };
        let left = buffer(1, 10);
        let right = buffer(2, 20);
        let record = OwnerRecordHandle {
            storage: Rc::new(RefCell::new(OwnerRecordStorage {
                active_variant: None,
                cleanup_parent: None,
                ty: Type::Defined(6),
                fields: vec![
                    OwnerField::Present(Operand::Owned(OwnerHandle::Buffer(left.clone()))),
                    OwnerField::Present(Operand::Owned(OwnerHandle::Buffer(right.clone()))),
                ],
                owner_order: 30,
                revision: 1,
                _reservation: RecordReservation {
                    heap: Arc::new(AtomicUsize::new(0)),
                    bytes: 0,
                },
            })),
            mode: ParameterMode::Take,
        };
        let binding = bind_owner(OwnerHandle::Record(record.clone()));
        for (max_steps, max_bytes, code) in [(4, 4096, "R100"), (100, 0, "R105")] {
            let mut steps = 0;
            let mut work = OwnerWork {
                steps: &mut steps,
                max_steps,
                staging_bytes: 0,
                max_staging_bytes: max_bytes,
            };
            let error = prepare_owner(
                Operand::Reference(binding.clone()),
                ParameterMode::Take,
                &next,
                Span::default(),
                Some(&mut work),
            )
            .err()
            .unwrap();
            assert_eq!(error.code, code);
            assert_eq!(next.get(), 100);
            assert_eq!(left.storage.borrow().owner_order.get(), 10);
            assert_eq!(right.storage.borrow().owner_order.get(), 20);
            assert_eq!(record.storage.borrow().owner_order, 30);
            assert!(binding.value.borrow().is_some());
            assert_eq!(heap.get(), 24);
            if code == "R100" {
                assert_eq!(steps, 4);
            }
        }
    }
}

#[cfg(test)]
mod allocation_free_cleanup_tests {
    use super::*;
    use crate::test_allocator::{ALLOCATIONS, FAIL_NEXT, TRACK};

    thread_local! {
        static ARM_AT_ERROR: Cell<bool> = const { Cell::new(false) };
        static FAIL_HOST_RESULTS: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn host_results_ready() {
        if FAIL_HOST_RESULTS.with(|flag| flag.replace(false)) {
            FAIL_NEXT.with(|flag| flag.set(true));
        }
    }
    pub(super) fn diagnostic_published() {
        if ARM_AT_ERROR.with(|flag| flag.replace(false)) {
            ALLOCATIONS.with(|count| count.set(0));
            TRACK.with(|flag| flag.set(true));
        }
    }
    fn count_error_cleanup(action: impl FnOnce()) -> usize {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                TRACK.with(|flag| flag.set(false));
                ARM_AT_ERROR.with(|flag| flag.set(false));
                FAIL_NEXT.with(|flag| flag.set(false));
                FAIL_HOST_RESULTS.with(|flag| flag.set(false));
            }
        }
        ALLOCATIONS.with(|count| count.set(0));
        ARM_AT_ERROR.with(|flag| flag.set(true));
        let reset = Reset;
        action();
        drop(reset);
        ALLOCATIONS.with(Cell::get)
    }
    fn count_allocations(action: impl FnOnce()) -> usize {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                TRACK.with(|flag| flag.set(false));
            }
        }
        ALLOCATIONS.with(|count| count.set(0));
        TRACK.with(|flag| flag.set(true));
        let reset = Reset;
        action();
        drop(reset);
        ALLOCATIONS.with(Cell::get)
    }
    fn buffer(
        length: usize,
        order: u64,
        heap: &Rc<Cell<usize>>,
        trace: &Rc<RefCell<ResourceTrace>>,
    ) -> OwnerHandle {
        let bytes = length * 8;
        heap.set(heap.get() + bytes);
        OwnerHandle::Buffer(BufferHandle {
            storage: Rc::new(RefCell::new(BufferStorage {
                view: None,
                octets: None,
                ty: Type::BufferI64,
                values: vec![0; length],
                heap: heap.clone(),
                bytes,
                owner_order: Cell::new(order),
                next_order: Rc::new(Cell::new(100)),
                trace: Some(trace.clone()),
            })),
            mode: ParameterMode::Take,
        })
    }
    fn record(fields: Vec<OwnerField>, order: u64, heap: &Arc<AtomicUsize>) -> OwnerHandle {
        let bytes = std::mem::size_of::<OwnerRecordStorage>()
            + fields.len() * std::mem::size_of::<OwnerField>();
        heap.fetch_add(bytes, Ordering::Relaxed);
        OwnerHandle::Record(OwnerRecordHandle {
            storage: Rc::new(RefCell::new(OwnerRecordStorage {
                active_variant: None,
                cleanup_parent: None,
                ty: Type::Defined(6),
                fields,
                owner_order: order,
                revision: 1,
                _reservation: RecordReservation {
                    heap: heap.clone(),
                    bytes,
                },
            })),
            mode: ParameterMode::Take,
        })
    }
    fn present(handle: OwnerHandle) -> OwnerField {
        OwnerField::Present(Operand::Owned(handle))
    }

    #[test]
    fn record_destruction_does_not_allocate_when_a_child_is_wider_than_its_parent() {
        let heap = Rc::new(Cell::new(0));
        let records = Arc::new(AtomicUsize::new(0));
        let trace = Rc::new(RefCell::new(ResourceTrace::new(8).unwrap()));
        let child = record(
            vec![
                present(buffer(1, 1, &heap, &trace)),
                OwnerField::Hole,
                present(buffer(2, 1, &heap, &trace)),
                present(buffer(3, 1, &heap, &trace)),
            ],
            1,
            &records,
        );
        let parent = record(vec![present(child)], 1, &records);
        assert_eq!(
            count_allocations(|| drop(parent)),
            0,
            "destruction allocated"
        );
        assert_eq!(trace.borrow().releases(), &[24, 16, 8]);
        assert_eq!(heap.get(), 0);
        assert_eq!(records.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn scope_cleanup_allocates_nothing_and_preserves_aliases_floor_and_chronology() {
        let heap = Rc::new(Cell::new(0));
        let records = Arc::new(AtomicUsize::new(0));
        let trace = Rc::new(RefCell::new(ResourceTrace::new(8).unwrap()));
        let parent = record(
            vec![
                present(buffer(1, 10, &heap, &trace)),
                present(buffer(2, 10, &heap, &trace)),
            ],
            10,
            &records,
        );
        let mut deferred = vec![buffer(4, 0, &heap, &trace), parent.clone()];
        let binding = bind_owner(parent);
        let mut stack = vec![
            Operand::Reference(binding.clone()),
            Operand::Reference(binding.clone()),
            Operand::Owned(buffer(3, 20, &heap, &trace)),
        ];
        let mut locals = Locals::from([("p".into(), Operand::Reference(binding))]);
        assert_eq!(
            count_allocations(|| cleanup_owned(&mut stack, &mut locals, 1, &mut deferred)),
            0,
            "scope cleanup allocated"
        );
        assert_eq!(trace.borrow().releases(), &[24, 16, 8]);
        assert_eq!(deferred.len(), 1);
        assert_eq!(heap.get(), 32);
        assert_eq!(records.load(Ordering::Relaxed), 0);
        assert_eq!(
            count_allocations(|| cleanup_owned(&mut stack, &mut locals, 0, &mut deferred)),
            0
        );
        assert_eq!(trace.borrow().releases(), &[24, 16, 8, 32]);
        assert_eq!(heap.get(), 0);
    }
    #[test]
    fn deep_partial_record_destruction_uses_no_allocation_or_recursive_host_stack() {
        let heap = Rc::new(Cell::new(0));
        let records = Arc::new(AtomicUsize::new(0));
        let trace = Rc::new(RefCell::new(ResourceTrace::new(2).unwrap()));
        let mut root = buffer(1, 1, &heap, &trace);
        // Defensive internal storage fixture, not source admission beyond the
        // language's sealed descriptor depth limit.
        for _ in 0..1024 {
            root = record(
                vec![
                    OwnerField::Present(Operand::Scalar(Value::Bool(true))),
                    OwnerField::Hole,
                    present(root),
                ],
                1,
                &records,
            );
        }
        assert_eq!(
            count_allocations(|| drop(root)),
            0,
            "deep destruction allocated"
        );
        assert_eq!(trace.borrow().releases(), &[8]);
        assert_eq!(heap.get(), 0);
        assert_eq!(records.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn aliased_subtree_is_drained_only_at_its_last_reference_even_with_a_weak_handle() {
        let heap = Rc::new(Cell::new(0));
        let records = Arc::new(AtomicUsize::new(0));
        let trace = Rc::new(RefCell::new(ResourceTrace::new(4).unwrap()));
        let child = record(vec![present(buffer(2, 10, &heap, &trace))], 10, &records);
        let OwnerHandle::Record(handle) = &child else {
            unreachable!()
        };
        let weak = Rc::downgrade(&handle.storage);
        let parent = record(vec![present(child.clone())], 20, &records);
        assert_eq!(count_allocations(|| drop(parent)), 0);
        assert!(trace.borrow().releases().is_empty());
        assert!(records.load(Ordering::Relaxed) > 0);
        assert_eq!(count_allocations(|| drop(child)), 0);
        assert_eq!(trace.borrow().releases(), &[16]);
        assert!(weak.upgrade().is_none());
        assert_eq!(heap.get(), 0);
        assert_eq!(records.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn trace_reservation_precedes_effects_and_release_truncation_allocates_nothing() {
        let mut trace = ResourceTrace::new(2).unwrap();
        assert_eq!(
            count_allocations(|| {
                trace.released(8);
                trace.released(16);
                trace.released(24);
            }),
            0
        );
        assert_eq!(trace.releases(), &[8, 16]);
        assert!(trace.truncated());
    }
    fn runtime<'a>(
        program: &'a CheckedProgram,
        limits: &'a RunLimits,
        heap: Rc<Cell<usize>>,
        record_heap: Arc<AtomicUsize>,
        trace: Rc<RefCell<ResourceTrace>>,
    ) -> Runtime<'a, 'a> {
        Runtime {
            active_octet_views: Rc::new(Cell::new(0)),
            loans: Vec::new(),
            program: program.into(),
            limits,
            steps: 0,
            depth: 0,
            frames: 0,
            output: String::new(),
            output_bytes: 0,
            capture_output: true,
            writer: None,
            observer: None,
            heap,
            record_heap,
            next_order: Rc::new(Cell::new(100)),
            trace: Some(trace),
            argument_staging_bytes: 0,
            join_moves: Vec::new(),
            field_actions: Vec::new(),
            join_indexed: BTreeSet::new(),
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            shared_schemas: None,
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            shared_imports: Vec::new(),
        }
    }
    #[test]
    fn call_entry_failure_publishes_and_drains_guards_without_allocating() {
        let checked = crate::compile_with_profile("record R {b Buffer<i64>} fn fail(take a R,take b R) effects [] {} fn main() effects [] {}", &Default::default(), crate::check::LanguageProfile::DataTypesExperiment0).unwrap();
        let limits = RunLimits {
            max_steps: 0,
            ..Default::default()
        };
        let heap = Rc::new(Cell::new(0));
        let records = Arc::new(AtomicUsize::new(0));
        let trace = Rc::new(RefCell::new(ResourceTrace::new(8).unwrap()));
        let left = bind_owner(record(
            vec![present(buffer(1, 10, &heap, &trace))],
            10,
            &records,
        ));
        let right = bind_owner(record(
            vec![present(buffer(2, 20, &heap, &trace))],
            20,
            &records,
        ));
        let mut args = vec![
            Operand::Reference(left.clone()),
            Operand::Reference(right.clone()),
        ];
        let mut stack = Vec::with_capacity(3);
        stack.push(Operand::Owned(buffer(3, 30, &heap, &trace)));
        let mut locals = Locals::from([
            ("left".into(), Operand::Reference(left)),
            ("right".into(), Operand::Reference(right)),
        ]);
        let mut rt = runtime(
            &checked,
            &limits,
            heap.clone(),
            records.clone(),
            trace.clone(),
        );
        let allocations = count_error_cleanup(|| {
            assert_eq!(
                rt.call("fail", &mut args, Span::default())
                    .err()
                    .unwrap()
                    .code,
                "R100"
            );
            // Private fixture reserves the caller restoration capacity before error.
            stack.append(&mut args);
            cleanup_owned(&mut stack, &mut locals, 0, &mut Vec::new());
        });
        assert_eq!(
            allocations, 0,
            "guard publication allocated after the diagnostic existed"
        );
        assert_eq!(trace.borrow().releases(), &[24, 16, 8]);
        assert_eq!(heap.get(), 0);
        assert_eq!(records.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn second_argument_budget_failure_never_consumes_the_first_binding() {
        let checked = crate::compile_with_profile("record R {b Buffer<i64>} fn fail(take a R,take b R) effects [] {} fn main() effects [] {}", &Default::default(), crate::check::LanguageProfile::DataTypesExperiment0).unwrap();
        for maximum in 1..30 {
            let limits = RunLimits {
                max_steps: maximum,
                ..Default::default()
            };
            let heap = Rc::new(Cell::new(0));
            let records = Arc::new(AtomicUsize::new(0));
            let trace = Rc::new(RefCell::new(ResourceTrace::new(8).unwrap()));
            let left = bind_owner(record(
                vec![present(buffer(1, 10, &heap, &trace))],
                10,
                &records,
            ));
            let right = bind_owner(record(
                vec![present(buffer(2, 20, &heap, &trace))],
                20,
                &records,
            ));
            let mut args = vec![
                Operand::Reference(left.clone()),
                Operand::Reference(right.clone()),
            ];
            let mut rt = runtime(&checked, &limits, heap, records, trace);
            if let Err(diagnostic) = rt.call("fail", &mut args, Span::default())
                && diagnostic.code == "R100"
                && diagnostic.span == Span::default()
            {
                assert!(
                    left.value.borrow().is_some(),
                    "first binding consumed at budget {maximum}"
                );
                assert!(
                    right.value.borrow().is_some(),
                    "second binding consumed at budget {maximum}"
                );
                assert_eq!(left.value.borrow().as_ref().unwrap().order(), 10);
                assert_eq!(right.value.borrow().as_ref().unwrap().order(), 20);
                assert_eq!(rt.next_order.get(), 100);
            }
        }
    }
    #[test]
    fn public_import_failure_drains_initialized_prefix_in_reverse_order_without_allocation() {
        let checked = crate::compile(
            "fn inputs(take a Buffer<i64>,take b Buffer<i64>,take c Buffer<i64>) {} fn main() {} ",
        )
        .unwrap();
        let args = vec![
            Value::Buffer(OwnedBuffer::from_vec(vec![0; 1])),
            Value::Buffer(OwnedBuffer::from_vec(vec![0; 2])),
            Value::Buffer(OwnedBuffer::from_vec(vec![0; 3])),
        ];
        let limits = RunLimits {
            max_heap_bytes: 24,
            ..Default::default()
        };
        let mut trace = ResourceTrace::new(8).unwrap();
        let allocations = count_error_cleanup(|| {
            let diagnostic =
                execute_with_resource_trace(&checked, "inputs", args, &limits, &mut trace)
                    .unwrap_err();
            assert_eq!(diagnostic.code, "R105");
        });
        assert_eq!(allocations, 0, "public error trace transfer allocated");
        assert_eq!(trace.releases(), &[16, 8]);
    }
    #[test]
    fn failed_result_batch_keeps_all_untransferred_roots_in_their_previous_events() {
        let checked=crate::compile_with_profile("record R {b Buffer<i64>} fn make()->(R,R) effects [allocation trap] {1 buffer.new record.new R 2 buffer.new record.new R} fn main() effects [] {}",&Default::default(),crate::check::LanguageProfile::DataTypesExperiment0).unwrap();
        let result_span = checked
            .program()
            .functions
            .iter()
            .find(|f| f.name == "make")
            .unwrap()
            .span;
        let mut observed = 0;
        for maximum in 1..100 {
            let limits = RunLimits {
                max_steps: maximum,
                ..Default::default()
            };
            let heap = Rc::new(Cell::new(0));
            let records = Arc::new(AtomicUsize::new(0));
            let trace = Rc::new(RefCell::new(ResourceTrace::new(8).unwrap()));
            let mut rt = runtime(
                &checked,
                &limits,
                heap.clone(),
                records.clone(),
                trace.clone(),
            );
            let mut args = Vec::new();
            let mut result_error = None;
            let allocations =
                count_error_cleanup(|| match rt.call("make", &mut args, Span::default()) {
                    Ok(mut outputs) => {
                        cleanup_owned(&mut outputs, &mut Locals::new(), 0, &mut Vec::new())
                    }
                    Err(diagnostic) => {
                        cleanup_owned(&mut args, &mut Locals::new(), 0, &mut Vec::new());
                        result_error = Some(diagnostic);
                    }
                });
            assert_eq!(
                allocations, 0,
                "post-diagnostic allocator calls at limit {maximum}"
            );
            if result_error.is_some_and(|e| e.code == "R100" && e.span == result_span) {
                observed += 1;
                assert_eq!(
                    trace.borrow().releases(),
                    &[16, 8],
                    "partial output commit at budget {maximum}"
                );
            }
            assert_eq!(heap.get(), 0);
            assert_eq!(records.load(Ordering::Relaxed), 0);
        }
        assert!(
            observed > 0,
            "the result preparation failure boundary must execute"
        );
    }
    #[test]
    fn published_field_installation_failure_preserves_stack_binding_and_chronology() {
        let checked = crate::compile_with_profile(
            "record R {b Buffer<i64>} fn main() effects [] {}",
            &Default::default(),
            crate::check::LanguageProfile::DataTypesExperiment0,
        )
        .unwrap();
        let limits = RunLimits {
            max_heap_bytes: 24,
            ..Default::default()
        };
        let heap = Rc::new(Cell::new(0));
        let records = Arc::new(AtomicUsize::new(0));
        let trace = Rc::new(RefCell::new(ResourceTrace::new(8).unwrap()));
        let parent = bind_owner(record(
            vec![present(buffer(1, 10, &heap, &trace))],
            10,
            &records,
        ));
        let mut stack = vec![
            Operand::Owned(buffer(2, 20, &heap, &trace)),
            Operand::Reference(parent.clone()),
        ];
        let mut locals = Locals::from([("parent".into(), Operand::Reference(parent.clone()))]);
        let mut rt = runtime(
            &checked,
            &limits,
            heap.clone(),
            records.clone(),
            trace.clone(),
        );
        let authority = crate::kir::FieldActionAuthority {
            record_type: Type::Defined(6),
            field: 0,
            action: crate::ast::FieldAction::Replace,
            retained_parent: true,
        };
        let allocations = count_error_cleanup(|| {
            assert_eq!(
                rt.field_action(&authority, &mut stack, Span::default())
                    .unwrap_err()
                    .code,
                "R105"
            );
            assert_eq!(stack.len(), 2);
            assert!(parent.value.borrow().is_some());
            assert_eq!(parent.value.borrow().as_ref().unwrap().order(), 10);
            assert_eq!(rt.next_order.get(), 100);
            cleanup_owned(&mut stack, &mut locals, 0, &mut Vec::new());
        });
        assert_eq!(allocations, 0);
        assert_eq!(trace.borrow().releases(), &[16, 8]);
        assert_eq!(heap.get(), 0);
        assert_eq!(records.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn actual_input_staging_allocator_failure_preserves_named_arguments_before_publication() {
        let checked=crate::compile_with_profile("record R {b Buffer<i64>} fn fail(take a R,take b R) effects [] {} fn main() effects [] {}",&Default::default(),crate::check::LanguageProfile::DataTypesExperiment0).unwrap();
        let limits = RunLimits::default();
        let heap = Rc::new(Cell::new(0));
        let records = Arc::new(AtomicUsize::new(0));
        let trace = Rc::new(RefCell::new(ResourceTrace::new(8).unwrap()));
        let left = bind_owner(record(
            vec![present(buffer(1, 10, &heap, &trace))],
            10,
            &records,
        ));
        let right = bind_owner(record(
            vec![present(buffer(2, 20, &heap, &trace))],
            20,
            &records,
        ));
        let mut args = vec![
            Operand::Reference(left.clone()),
            Operand::Reference(right.clone()),
        ];
        let mut locals = Locals::from([
            ("left".into(), Operand::Reference(left.clone())),
            ("right".into(), Operand::Reference(right.clone())),
            ("newer".into(), Operand::Owned(buffer(3, 30, &heap, &trace))),
        ]);
        let mut rt = runtime(
            &checked,
            &limits,
            heap.clone(),
            records.clone(),
            trace.clone(),
        );
        let allocations = count_error_cleanup(|| {
            FAIL_NEXT.with(|flag| flag.set(true));
            let diagnostic = rt.call("fail", &mut args, Span::default()).err().unwrap();
            assert_eq!(diagnostic.code, "R105");
            assert!(diagnostic.message.contains("argument staging allocation"));
            assert!(matches!(&args[0],Operand::Reference(binding) if Rc::ptr_eq(binding,&left)));
            assert!(matches!(&args[1],Operand::Reference(binding) if Rc::ptr_eq(binding,&right)));
            assert_eq!(left.value.borrow().as_ref().unwrap().order(), 10);
            assert_eq!(right.value.borrow().as_ref().unwrap().order(), 20);
            assert_eq!(rt.next_order.get(), 100);
            cleanup_owned(&mut args, &mut locals, 0, &mut Vec::new());
        });
        assert_eq!(allocations, 0);
        assert_eq!(trace.borrow().releases(), &[24, 16, 8]);
        assert_eq!(heap.get(), 0);
        assert_eq!(records.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn actual_result_staging_allocator_failure_drains_untransferred_outputs_after_prior_io() {
        struct ArmResultFailure;
        impl Write for ArmResultFailure {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                FAIL_NEXT.with(|flag| flag.set(true));
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let checked=crate::compile_with_profile("record R {b Buffer<i64>} fn make()->(R,R) effects [allocation trap host-io] {1 buffer.new record.new R 2 buffer.new record.new R 0 println} fn main() effects [] {}",&Default::default(),crate::check::LanguageProfile::DataTypesExperiment0).unwrap();
        let limits = RunLimits::default();
        let heap = Rc::new(Cell::new(0));
        let records = Arc::new(AtomicUsize::new(0));
        let trace = Rc::new(RefCell::new(ResourceTrace::new(8).unwrap()));
        let mut writer = ArmResultFailure;
        let mut rt = runtime(
            &checked,
            &limits,
            heap.clone(),
            records.clone(),
            trace.clone(),
        );
        rt.writer = Some(ReferenceWriter::Writer(&mut writer));
        rt.output.reserve(16);
        let mut args = Vec::new();
        let allocations = count_error_cleanup(|| {
            let diagnostic = rt.call("make", &mut args, Span::default()).err().unwrap();
            assert_eq!(diagnostic.code, "R105");
            assert!(diagnostic.message.contains("result staging allocation"));
            cleanup_owned(&mut args, &mut Locals::new(), 0, &mut Vec::new());
        });
        assert_eq!(allocations, 0);
        assert_eq!(rt.output, "0\n");
        assert_eq!(trace.borrow().releases(), &[16, 8]);
        assert_eq!(heap.get(), 0);
        assert_eq!(records.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn buffer_only_call_preserves_the_full_payload_quota() {
        let checked=crate::compile("fn consume(take a Buffer<i64>,take b Buffer<i64>) {} fn main() {1 buffer.new 1 buffer.new consume}").unwrap();
        let limits = RunLimits {
            max_heap_bytes: 16,
            ..Default::default()
        };
        let mut trace = ResourceTrace::new(8).unwrap();
        execute_with_resource_trace(&checked, "main", vec![], &limits, &mut trace).unwrap();
        assert_eq!(trace.releases(), &[8, 8]);
    }
    #[test]
    fn failed_extraction_keeps_a_real_parent_until_allocation_free_cleanup() {
        let checked = crate::compile_with_profile(
            "record R {b Buffer<i64>} fn main() effects [] {}",
            &Default::default(),
            crate::check::LanguageProfile::DataTypesExperiment0,
        )
        .unwrap();
        let limits = RunLimits {
            max_steps: 0,
            ..Default::default()
        };
        let heap = Rc::new(Cell::new(0));
        let records = Arc::new(AtomicUsize::new(0));
        let trace = Rc::new(RefCell::new(ResourceTrace::new(8).unwrap()));
        let binding = bind_owner(record(
            vec![present(buffer(1, 10, &heap, &trace))],
            10,
            &records,
        ));
        let mut stack = vec![Operand::Reference(binding.clone())];
        let mut locals = Locals::from([
            ("parent".into(), Operand::Reference(binding.clone())),
            ("newer".into(), Operand::Owned(buffer(2, 20, &heap, &trace))),
        ]);
        let mut rt = runtime(
            &checked,
            &limits,
            heap.clone(),
            records.clone(),
            trace.clone(),
        );
        let authority = crate::kir::FieldActionAuthority {
            record_type: Type::Defined(6),
            field: 0,
            action: crate::ast::FieldAction::Take,
            retained_parent: true,
        };
        let allocations = count_error_cleanup(|| {
            assert_eq!(
                rt.field_action(&authority, &mut stack, Span::default())
                    .unwrap_err()
                    .code,
                "R100"
            );
            assert_eq!(stack.len(), 1);
            let value = binding.value.borrow();
            let Some(OwnerHandle::Record(parent)) = value.as_ref() else {
                panic!("real parent lost")
            };
            assert!(matches!(
                parent.storage.borrow().fields[0],
                OwnerField::Present(_)
            ));
            assert_eq!(parent.storage.borrow().revision, 1);
            drop(value);
            cleanup_owned(&mut stack, &mut locals, 0, &mut Vec::new());
        });
        assert_eq!(allocations, 0);
        assert_eq!(trace.borrow().releases(), &[16, 8]);
        assert_eq!(heap.get(), 0);
        assert_eq!(records.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn public_output_allocator_failure_precedes_every_owner_transfer() {
        let checked = crate::compile(
            "fn make()->(Buffer<i64>,Buffer<i64>) {1 buffer.new 2 buffer.new} fn main() {}",
        )
        .unwrap();
        let mut trace = ResourceTrace::new(8).unwrap();
        let allocations = count_error_cleanup(|| {
            FAIL_HOST_RESULTS.with(|flag| flag.set(true));
            let diagnostic = execute_with_resource_trace(
                &checked,
                "make",
                vec![],
                &RunLimits::default(),
                &mut trace,
            )
            .unwrap_err();
            assert_eq!(diagnostic.code, "R105");
            assert!(
                diagnostic
                    .message
                    .contains("host result staging allocation")
            );
        });
        assert_eq!(allocations, 0);
        assert_eq!(trace.releases(), &[16, 8]);
    }
    #[test]
    fn temporary_projection_failure_restores_its_owner_without_growing_a_full_stack() {
        let checked=crate::compile_with_profile("record R {b Buffer<i64>} fn main() effects [allocation trap] {1 buffer.new record.new R field.with R b in {buffer.len drop 0 0 0 0 trap}}",&Default::default(),crate::check::LanguageProfile::DataTypesExperiment0).unwrap();
        let mut trace = ResourceTrace::new(8).unwrap();
        let allocations = count_error_cleanup(|| {
            assert_eq!(
                execute_with_resource_trace(
                    &checked,
                    "main",
                    vec![],
                    &RunLimits::default(),
                    &mut trace
                )
                .unwrap_err()
                .code,
                "R012"
            );
        });
        assert_eq!(
            allocations, 0,
            "temporary projection error publication grew the stack"
        );
        assert_eq!(trace.releases(), &[8]);
    }
}

#[cfg(test)]
mod returned_loan_control_tests {
    use super::*;
    use crate::test_allocator::{ALLOCATIONS, TRACK};

    fn with_runtime(action: impl FnOnce(&mut Runtime<'_, '_>)) {
        with_limits(&RunLimits::default(), action);
    }
    fn with_limits(limits: &RunLimits, action: impl FnOnce(&mut Runtime<'_, '_>)) {
        let program = crate::compile_with_profile(
            "fn bad(inout b Buffer<i64>) -> inout b Buffer<i64> effects [trap host-io] { b 0 9 buffer.set 7 println b 2 buffer.get drop b } fn both(inout a Buffer<i64>, in b Buffer<i64>) effects [] {} fn pair(in b Buffer<i64>) -> (in b Buffer<i64>, in b Buffer<i64>) effects [] { b b } fn main() effects [] {}",
            &Default::default(),
            crate::check::LanguageProfile::ReturnedLoansExperiment0,
        ).unwrap();
        let mut runtime = Runtime {
            active_octet_views: Rc::new(Cell::new(0)),
            loans: Vec::new(),
            program: (&program).into(),
            limits,
            steps: 0,
            depth: 0,
            frames: 0,
            output: String::new(),
            output_bytes: 0,
            capture_output: true,
            writer: None,
            observer: None,
            heap: Rc::new(Cell::new(0)),
            record_heap: Arc::new(AtomicUsize::new(0)),
            next_order: Rc::new(Cell::new(1)),
            trace: Some(Rc::new(RefCell::new(ResourceTrace::new(16).unwrap()))),
            argument_staging_bytes: 0,
            join_moves: Vec::new(),
            field_actions: Vec::new(),
            join_indexed: BTreeSet::new(),
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            shared_schemas: None,
            #[cfg(all(not(target_family = "wasm"), target_has_atomic = "ptr"))]
            shared_imports: Vec::new(),
        };
        action(&mut runtime);
    }
    fn owner(runtime: &mut Runtime<'_, '_>) -> Operand {
        Operand::Reference(bind_owner(OwnerHandle::Buffer(
            runtime.allocate(vec![7], Span::default()).unwrap(),
        )))
    }
    fn allocations(action: impl FnOnce()) -> usize {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                TRACK.with(|flag| flag.set(false));
            }
        }
        ALLOCATIONS.with(|count| count.set(0));
        TRACK.with(|flag| flag.set(true));
        let reset = Reset;
        action();
        drop(reset);
        ALLOCATIONS.with(Cell::get)
    }
    #[test]
    fn affine_move_tombstones_old_binding_and_view_end_allocates_nothing() {
        with_runtime(|runtime| {
            let mut owner = owner(runtime);
            let view = Operand::Reference(
                runtime
                    .create_view(&owner, &[], ParameterMode::In, false, Span::default())
                    .unwrap(),
            );
            let moved =
                Operand::Reference(runtime.move_view(&view, false, Span::default()).unwrap());
            assert!(owner_snapshot(&view, Span::default()).is_err());
            assert!(owner_snapshot(&moved, Span::default()).is_ok());
            assert_eq!(
                allocations(|| runtime.end_operand_view(&moved, Span::default()).unwrap()),
                0
            );
            assert!(owner_snapshot(&moved, Span::default()).is_err());
            assert_eq!(runtime.heap.get(), 8);
            assert!(
                runtime
                    .trace
                    .as_ref()
                    .unwrap()
                    .borrow()
                    .releases()
                    .is_empty()
            );
            drop(
                runtime
                    .owner_argument(&mut owner, ParameterMode::Take, Span::default())
                    .unwrap(),
            );
            assert_eq!(runtime.trace.as_ref().unwrap().borrow().releases(), &[8]);
        });
    }
    #[test]
    fn shared_child_suspends_mutation_move_and_end_but_restores_original_permission() {
        with_runtime(|runtime| {
            let owner = owner(runtime);
            let parent = Operand::Reference(
                runtime
                    .create_view(&owner, &[], ParameterMode::InOut, false, Span::default())
                    .unwrap(),
            );
            let child = Operand::Reference(
                runtime
                    .create_view(&parent, &[], ParameterMode::In, false, Span::default())
                    .unwrap(),
            );
            runtime
                .check_access(&parent, ParameterMode::In, &[], Span::default())
                .unwrap();
            assert!(
                runtime
                    .check_access(&parent, ParameterMode::InOut, &[], Span::default())
                    .is_err()
            );
            assert!(runtime.move_view(&parent, false, Span::default()).is_err());
            assert!(runtime.end_operand_view(&parent, Span::default()).is_err());
            assert!(
                runtime
                    .check_access(&owner, ParameterMode::Take, &[], Span::default())
                    .is_err()
            );
            assert_eq!(
                allocations(|| runtime.end_operand_view(&child, Span::default()).unwrap()),
                0
            );
            runtime
                .check_access(&parent, ParameterMode::InOut, &[], Span::default())
                .unwrap();
            runtime.end_operand_view(&parent, Span::default()).unwrap();
            runtime
                .check_access(&owner, ParameterMode::Take, &[], Span::default())
                .unwrap();
        });
    }
    #[test]
    fn exclusive_child_blocks_even_parent_reads_and_owner_specific_drop_rejects_views() {
        with_runtime(|runtime| {
            let owner = owner(runtime);
            let parent = Operand::Reference(
                runtime
                    .create_view(&owner, &[], ParameterMode::InOut, false, Span::default())
                    .unwrap(),
            );
            let child = Operand::Reference(
                runtime
                    .create_view(&parent, &[], ParameterMode::InOut, false, Span::default())
                    .unwrap(),
            );
            assert!(
                runtime
                    .check_access(&parent, ParameterMode::In, &[], Span::default())
                    .is_err()
            );
            let mut stack = vec![child.clone()];
            assert_eq!(
                runtime
                    .builtin("buffer.drop", &mut stack, Span::default())
                    .unwrap_err()
                    .code,
                "R106"
            );
            assert_eq!(stack.len(), 1);
            assert!(owner_snapshot(&child, Span::default()).is_ok());
            runtime.end_operand_view(&child, Span::default()).unwrap();
            runtime
                .check_access(&parent, ParameterMode::InOut, &[], Span::default())
                .unwrap();
            runtime.end_operand_view(&parent, Span::default()).unwrap();
        });
    }
    #[test]
    fn preflight_alias_failure_changes_no_binding_or_parent_control() {
        with_runtime(|runtime| {
            let owner = owner(runtime);
            let order = runtime.next_order.get();
            let mut args = vec![owner.clone(), owner.clone()];
            assert_eq!(
                runtime
                    .call("both", &mut args, Span::default())
                    .err()
                    .unwrap()
                    .code,
                "R106"
            );
            assert!(owner_snapshot(&owner, Span::default()).is_ok());
            assert_eq!(runtime.next_order.get(), order);
            assert!(
                runtime
                    .loans
                    .iter()
                    .all(|weak| weak.upgrade().is_none_or(|loan| !loan.active.get()))
            );
            assert!(
                runtime
                    .trace
                    .as_ref()
                    .unwrap()
                    .borrow()
                    .releases()
                    .is_empty()
            );
        });
    }
    #[test]
    fn nested_bounds_failure_restores_caller_parent_and_preserves_written_data_and_output() {
        with_runtime(|runtime| {
            let owner = owner(runtime);
            let parent = Operand::Reference(
                runtime
                    .create_view(&owner, &[], ParameterMode::InOut, false, Span::default())
                    .unwrap(),
            );
            let mut args = vec![parent.clone()];
            assert_eq!(
                runtime
                    .call("bad", &mut args, Span::default())
                    .err()
                    .unwrap()
                    .code,
                "R005"
            );
            runtime
                .check_access(&parent, ParameterMode::InOut, &[], Span::default())
                .unwrap();
            assert_eq!(operand_loan(&parent).unwrap().children.get(), 0);
            let OwnerHandle::Buffer(buffer) = owner_snapshot(&parent, Span::default()).unwrap()
            else {
                unreachable!()
            };
            assert_eq!(buffer.storage.borrow().values, &[9]);
            assert_eq!(runtime.output, "7\n");
            assert!(
                runtime
                    .trace
                    .as_ref()
                    .unwrap()
                    .borrow()
                    .releases()
                    .is_empty()
            );
            runtime.end_operand_view(&parent, Span::default()).unwrap();
        });
    }
    #[test]
    fn same_root_and_path_do_not_authenticate_an_unrelated_input_control() {
        with_runtime(|runtime| {
            let owner = owner(runtime);
            let input = runtime
                .create_view(&owner, &[], ParameterMode::In, false, Span::default())
                .unwrap();
            let unrelated = Operand::Reference(
                runtime
                    .create_view(&owner, &[], ParameterMode::In, false, Span::default())
                    .unwrap(),
            );
            let relation = crate::ast::ResultLoan {
                input: 0,
                path: vec![],
                mode: ParameterMode::In,
            };
            assert_eq!(
                runtime
                    .prepare_return_view(&unrelated, &input, &relation, &mut 0, Span::default())
                    .err()
                    .unwrap()
                    .code,
                "R106"
            );
            assert_eq!(input.loan.as_ref().unwrap().children.get(), 0);
            assert!(input.loan.as_ref().unwrap().active.get());
            assert!(operand_loan(&unrelated).unwrap().active.get());
        });
    }
    #[test]
    fn tagged_payload_paths_reject_before_return_control_or_owner_changes() {
        use crate::ast::LoanPathStep;
        use crate::type_context::SharedHandleFamily;
        for family in [
            SharedHandleFamily::LocalStrong,
            SharedHandleFamily::LocalWeak,
            SharedHandleFamily::AtomicStrong,
            SharedHandleFamily::AtomicWeak,
        ] {
            with_runtime(|runtime| {
                let owner = owner(runtime);
                let input = runtime
                    .create_view(&owner, &[], ParameterMode::In, false, Span::default())
                    .unwrap();
                let value = Operand::Reference(input.clone());
                let order = runtime.next_order.get();
                let children = input.loan.as_ref().unwrap().children.get();
                let relation = crate::ast::ResultLoan {
                    input: 0,
                    path: vec![LoanPathStep::SharedPayload { family }],
                    mode: ParameterMode::In,
                };
                let mut metadata = 0;
                assert_eq!(
                    runtime
                        .prepare_return_view(
                            &value,
                            &input,
                            &relation,
                            &mut metadata,
                            Span::default(),
                        )
                        .err()
                        .unwrap()
                        .code,
                    "R106"
                );
                assert_eq!(metadata, 0);
                assert_eq!(runtime.next_order.get(), order);
                assert_eq!(input.loan.as_ref().unwrap().children.get(), children);
                assert!(input.loan.as_ref().unwrap().active.get());
                assert!(owner_snapshot(&owner, Span::default()).is_ok());
            });
        }
    }
    #[test]
    fn returned_control_metadata_failure_precedes_allocation_and_publication() {
        with_runtime(|runtime| {
            let owner = owner(runtime);
            let input = runtime
                .create_view(&owner, &[], ParameterMode::In, false, Span::default())
                .unwrap();
            let value = Operand::Reference(input.clone());
            let relation = crate::ast::ResultLoan {
                input: 0,
                path: vec![],
                mode: ParameterMode::In,
            };
            let order = runtime.next_order.get();
            let mut full = usize::MAX;
            assert_eq!(
                runtime
                    .prepare_return_view(&value, &input, &relation, &mut full, Span::default(),)
                    .err()
                    .unwrap()
                    .code,
                "R105"
            );
            assert_eq!(full, usize::MAX);
            assert_eq!(runtime.next_order.get(), order);
            let mut bytes = 0;
            let prepared = runtime
                .prepare_return_view(&value, &input, &relation, &mut bytes, Span::default())
                .unwrap();
            assert!(
                bytes
                    >= std::mem::size_of::<LoanControl>()
                        + std::mem::size_of::<OwnerBinding>()
                        + input.loan.as_ref().unwrap().footprint_nodes
                            * std::mem::size_of::<(u8, usize)>()
            );
            assert!(!prepared.loan.as_ref().unwrap().active.get());
            assert_eq!(input.loan.as_ref().unwrap().children.get(), 0);
        });
    }
    #[test]
    fn result_reservation_failure_publishes_nothing_and_restores_parent() {
        let limits = RunLimits {
            max_stack_values: 3,
            ..RunLimits::default()
        };
        with_limits(&limits, |runtime| {
            let owner = owner(runtime);
            let parent = Operand::Reference(
                runtime
                    .create_view(&owner, &[], ParameterMode::InOut, false, Span::default())
                    .unwrap(),
            );
            let mut args = vec![parent.clone()];
            assert_eq!(
                runtime
                    .call("pair", &mut args, Span::default())
                    .err()
                    .unwrap()
                    .code,
                "R105"
            );
            assert_eq!(args.len(), 1);
            assert!(owner_snapshot(&parent, Span::default()).is_ok());
            assert_eq!(operand_loan(&parent).unwrap().children.get(), 0);
            runtime
                .check_access(&parent, ParameterMode::InOut, &[], Span::default())
                .unwrap();
            assert!(
                runtime
                    .trace
                    .as_ref()
                    .unwrap()
                    .borrow()
                    .releases()
                    .is_empty()
            );
            runtime.end_operand_view(&parent, Span::default()).unwrap();
        });
    }
    #[test]
    fn ending_one_shared_view_does_not_release_another_control() {
        with_runtime(|runtime| {
            let owner = owner(runtime);
            let first = Operand::Reference(
                runtime
                    .create_view(&owner, &[], ParameterMode::In, false, Span::default())
                    .unwrap(),
            );
            let second = Operand::Reference(
                runtime
                    .create_view(&owner, &[], ParameterMode::In, false, Span::default())
                    .unwrap(),
            );
            runtime.end_operand_view(&first, Span::default()).unwrap();
            assert!(
                runtime
                    .check_access(&owner, ParameterMode::InOut, &[], Span::default())
                    .is_err()
            );
            runtime
                .check_access(&second, ParameterMode::In, &[], Span::default())
                .unwrap();
            runtime.end_operand_view(&second, Span::default()).unwrap();
            runtime
                .check_access(&owner, ParameterMode::InOut, &[], Span::default())
                .unwrap();
        });
    }
    #[test]
    fn terminal_cleanup_ends_children_before_parents_and_releases_owner_once_without_allocating() {
        with_runtime(|runtime| {
            let owner = owner(runtime);
            let parent = Operand::Reference(
                runtime
                    .create_view(&owner, &[], ParameterMode::InOut, false, Span::default())
                    .unwrap(),
            );
            let child = Operand::Reference(
                runtime
                    .create_view(&parent, &[], ParameterMode::In, false, Span::default())
                    .unwrap(),
            );
            let mut stack = vec![owner.clone(), parent.clone(), child.clone()];
            let mut locals = Locals::new();
            let mut deferred = Vec::new();
            assert_eq!(
                allocations(|| cleanup_owned(&mut stack, &mut locals, 0, &mut deferred)),
                0
            );
            assert!(!operand_loan(&parent).unwrap().active.get());
            assert!(!operand_loan(&child).unwrap().active.get());
            assert_eq!(runtime.heap.get(), 0);
            assert_eq!(runtime.trace.as_ref().unwrap().borrow().releases(), &[8]);
            assert_eq!(
                allocations(|| cleanup_owned(&mut stack, &mut locals, 0, &mut deferred)),
                0
            );
            assert_eq!(runtime.trace.as_ref().unwrap().borrow().releases(), &[8]);
        });
    }
}
