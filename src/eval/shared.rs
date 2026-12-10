//! Thread-confined reference storage backed by the real affine payload carriers.
use super::*;
use crate::ast::{SharedMatchOperation, SharedOperation, TypeExpr};
use crate::shared_payload::{
    AtomicLocalStrong, AtomicLocalWeak, Confined, ConfinedEdge, Leaf, LocalPayload, LocalStrong,
    LocalWeak, PayloadRef, PayloadType, ScalarValue,
};
use crate::type_context::{SharedHandleFamily, TypeDefinition};

pub(super) const PAYLOAD_STEP: usize = usize::MAX;

pub(super) fn handle_parts(
    context: &crate::type_context::TypeContext,
    ty: Type,
) -> Option<(SharedHandleFamily, Type)> {
    let (family, payload) = match context.definition_of(ty).ok()? {
        TypeDefinition::LocalShared { payload } => (SharedHandleFamily::LocalStrong, *payload),
        TypeDefinition::LocalWeak { payload } => (SharedHandleFamily::LocalWeak, *payload),
        TypeDefinition::AtomicShared { payload } => (SharedHandleFamily::AtomicStrong, *payload),
        TypeDefinition::AtomicWeak { payload } => (SharedHandleFamily::AtomicWeak, *payload),
        _ => return None,
    };
    Some((family, context.ground_type(payload).ok()?))
}

/// Host clones are observation aliases of one obligation, never guest retains.
#[derive(Clone)]
pub struct SharedValue {
    pub(super) context: crate::type_context::TypeContext,
    pub(super) handle: SharedHandle,
}
impl fmt::Debug for SharedValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SharedValue")
            .field("type", &self.handle.ty)
            .field("live", &self.handle.storage.borrow().edge.is_some())
            .finish()
    }
}
impl PartialEq for SharedValue {
    fn eq(&self, other: &Self) -> bool {
        self.context == other.context
            && self.handle.ty == other.handle.ty
            && Rc::ptr_eq(&self.handle.storage, &other.handle.storage)
    }
}
impl SharedValue {
    pub(super) fn ty(&self) -> Type {
        self.handle.ty
    }
}

#[derive(Clone)]
pub(super) struct SharedHandle {
    state: Rc<SharedHandleState>,
    pub(super) mode: ParameterMode,
}
pub(super) struct SharedHandleState {
    storage: Rc<RefCell<SharedStorage>>,
    pub(super) ty: Type,
    // None is the actual root handle; Some is a checked immutable storage view.
    projection: Option<Rc<Vec<usize>>>,
    extent: Option<(usize, usize)>,
}
impl std::ops::Deref for SharedHandle {
    type Target = SharedHandleState;
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}
const _: () = assert!(std::mem::size_of::<SharedHandle>() <= std::mem::size_of::<BufferHandle>());
struct SharedStorage {
    edge: Option<ConfinedEdge>,
    accounting: EdgeAccounting,
    order: Cell<u64>,
    control: Option<RecordReservation>,
}
#[derive(Clone, Default)]
struct EdgeAccounting {
    strong: Option<Rc<SharedAccounting>>,
    weak: Weak<SharedAccounting>,
    lease: Option<Rc<RecordReservation>>,
    weak_lease: Weak<RecordReservation>,
}
struct SharedAccounting {
    _reservation: RecordReservation,
    // Actual nested edge obligations, in conversion traversal order. This is
    // accounting only: real carriers alone implement all strong/weak counts.
    edges: RefCell<Vec<EdgeAccounting>>,
    cleanup_parent: RefCell<Option<Rc<SharedAccounting>>>,
}

pub(super) struct SharedImport {
    root: Weak<SharedAccounting>,
    lease: Weak<RecordReservation>,
}
impl Drop for SharedAccounting {
    fn drop(&mut self) {
        while let Some(mut edge) = self.edges.get_mut().pop() {
            if let Some(child) = edge.strong.take() {
                drain_accounting(child);
            }
        }
    }
}
fn drain_accounting(mut current: Rc<SharedAccounting>) {
    if Rc::strong_count(&current) != 1 {
        return;
    }
    loop {
        let next = current.edges.borrow_mut().pop();
        if let Some(mut edge) = next {
            if let Some(child) = edge.strong.take()
                && Rc::strong_count(&child) == 1
            {
                *child.cleanup_parent.borrow_mut() = Some(current);
                current = child;
            }
        } else {
            let parent = current.cleanup_parent.borrow_mut().take();
            drop(current);
            match parent {
                Some(next) => current = next,
                None => return,
            }
        }
    }
}
impl SharedHandle {
    pub(super) fn identity(&self) -> usize {
        Rc::as_ptr(&self.storage) as usize
    }
    pub(super) fn order(&self) -> u64 {
        self.storage.borrow().order.get()
    }
    pub(super) fn set_order(&self, order: u64) {
        self.storage.borrow().order.set(order);
    }
    pub(super) fn retire(&self) {
        if self.projection.is_none() {
            let mut storage = self.storage.borrow_mut();
            // Retire the real guest obligation even when a host Value::clone or
            // compiler-private handle still observes this tombstoned storage.
            drop(storage.edge.take());
            storage.accounting = EdgeAccounting::default();
            storage.control.take();
        }
    }
    fn new(ty: Type, order: u64, control: RecordReservation) -> Self {
        Self {
            mode: ParameterMode::Take,
            state: Rc::new(SharedHandleState {
                ty,
                projection: None,
                extent: None,
                storage: Rc::new(RefCell::new(SharedStorage {
                    edge: None,
                    accounting: EdgeAccounting::default(),
                    order: Cell::new(order),
                    control: Some(control),
                })),
            }),
        }
    }
    fn project(&self, step: usize, ty: Type, span: Span) -> Result<Self, Diagnostic> {
        let previous = self.projection.as_deref().map_or(&[][..], Vec::as_slice);
        if previous.len() >= 128 {
            return Err(error("R105", "shared payload path depth exceeded", span));
        }
        let mut path = Vec::new();
        path.try_reserve_exact(previous.len() + 1)
            .map_err(|_| error("R105", "shared payload path allocation failed", span))?;
        path.extend_from_slice(previous);
        path.push(step);
        Ok(Self {
            mode: ParameterMode::In,
            state: Rc::new(SharedHandleState {
                storage: self.storage.clone(),
                ty,
                projection: Some(Rc::new(path)),
                extent: None,
            }),
        })
    }
    fn with_extent(&self, extent: (usize, usize)) -> Self {
        Self {
            mode: ParameterMode::In,
            state: Rc::new(SharedHandleState {
                storage: self.storage.clone(),
                ty: self.ty,
                projection: self.projection.clone(),
                extent: Some(extent),
            }),
        }
    }
    pub(super) fn metadata_bytes(&self) -> usize {
        std::mem::size_of::<SharedHandleState>()
            + 2 * std::mem::size_of::<usize>()
            + self.projection.as_ref().map_or(0, |path| {
                std::mem::size_of::<Vec<usize>>()
                    + 2 * std::mem::size_of::<usize>()
                    + path.capacity() * std::mem::size_of::<usize>()
            })
    }
    fn with_edge<R>(
        &self,
        span: Span,
        f: impl FnOnce(&ConfinedEdge) -> Result<R, Diagnostic>,
    ) -> Result<R, Diagnostic> {
        if self.projection.is_some() {
            self.with_view(span, |view| {
                f(view
                    .edge()
                    .ok_or_else(|| error("R010", "shared edge storage required", span))?)
            })
        } else {
            let storage = self.storage.borrow();
            f(storage
                .edge
                .as_ref()
                .ok_or_else(|| error("R010", "shared owner was moved or dropped", span))?)
        }
    }
    fn with_view<R>(
        &self,
        span: Span,
        f: impl FnOnce(PayloadRef<'_, Confined>) -> Result<R, Diagnostic>,
    ) -> Result<R, Diagnostic> {
        let storage = self.storage.borrow();
        let mut edge = storage
            .edge
            .as_ref()
            .ok_or_else(|| error("R010", "shared owner was moved or dropped", span))?;
        let path = self
            .projection
            .as_ref()
            .ok_or_else(|| error("R106", "shared payload projection required", span))?;
        let mut view: Option<PayloadRef<'_, Confined>> = None;
        for &step in path.iter() {
            if step == PAYLOAD_STEP {
                if let Some(previous) = view {
                    edge = previous.edge().ok_or_else(|| {
                        error("R106", "payload path requires a strong shared edge", span)
                    })?;
                }
                view = Some(edge_payload(edge, span)?.view());
            } else {
                view =
                    Some(view.and_then(|value| value.field(step)).ok_or_else(|| {
                        error("R106", "shared payload field path is invalid", span)
                    })?);
            }
        }
        f(view.ok_or_else(|| error("R106", "empty shared payload path", span))?)
    }
    pub(super) fn is_projection(&self) -> bool {
        self.projection.is_some()
    }
    pub(super) fn loan_target(&self) -> SharedTarget {
        SharedTarget(Rc::downgrade(&self.storage))
    }
}
pub(super) struct SharedTarget(Weak<RefCell<SharedStorage>>);
impl SharedTarget {
    pub(super) fn contains(&self, identity: (u8, usize)) -> bool {
        identity.0 == 2
            && self.0.upgrade().is_some_and(|storage| {
                storage.borrow().edge.is_some() && Rc::as_ptr(&storage) as usize == identity.1
            })
    }
}
fn edge_payload(edge: &ConfinedEdge, span: Span) -> Result<&LocalPayload, Diagnostic> {
    match edge {
        ConfinedEdge::LocalStrong(owner) => Ok(owner.payload()),
        ConfinedEdge::AtomicStrong(owner) => Ok(owner.payload()),
        _ => Err(error("R106", "weak handles have no payload access", span)),
    }
}
fn carrier_error(value: crate::shared_payload::Error, span: Span) -> Diagnostic {
    error(
        "R105",
        format!("shared payload admission failed: {value:?}"),
        span,
    )
}
fn scalar_value(value: ScalarValue, span: Span) -> Result<Value, Diagnostic> {
    Ok(match value {
        ScalarValue::Bool(v) => Value::Bool(v),
        ScalarValue::I32(v) => Value::I32(v),
        ScalarValue::I64(v) => Value::I64(v),
        ScalarValue::F32(v) => Value::F32(v),
        ScalarValue::F64(v) => Value::F64(v),
        ScalarValue::Unit => return Err(error("R010", "unit has no source value", span)),
    })
}
fn scalar_leaf(value: &Value) -> Option<ScalarValue> {
    Some(match value {
        Value::Bool(v) => ScalarValue::Bool(*v),
        Value::I32(v) => ScalarValue::I32(*v),
        Value::I64(v) => ScalarValue::I64(*v),
        Value::F32(v) => ScalarValue::F32(*v),
        Value::F64(v) => ScalarValue::F64(*v),
        _ => return None,
    })
}

/// One generative adapter invocation covers all used payload and handle roots.
/// Actual value conversion below follows initialized storage, not a second schema walker.
#[derive(Debug)]
pub(crate) struct SharedSchemas {
    values: Vec<(Type, PayloadType)>,
}
impl SharedSchemas {
    pub(super) fn prepare(
        program: ReferenceFacts<'_>,
        limits: &RunLimits,
    ) -> Result<Self, Diagnostic> {
        let context = program.type_context();
        let mut types = Vec::new();
        let mut roots = Vec::new();
        // Descriptor count already has a bounded validated context. Root count
        // and adapter work use existing admission ceilings, never higher defaults.
        let mut work = 0usize;
        for index in 0..context.len() {
            work = work
                .checked_add(types.len() + 1)
                .filter(|n| *n <= limits.max_steps)
                .ok_or_else(|| {
                    error(
                        "R100",
                        "shared root lookup work budget exceeded",
                        Span::default(),
                    )
                })?;
            let ty = context
                .ground_type(index)
                .map_err(|_| error("R010", "invalid shared root", Span::default()))?;
            let Some((_, payload)) = handle_parts(context, ty) else {
                continue;
            };
            for root in [ty, payload] {
                if types.contains(&root) {
                    continue;
                }
                if roots.len() >= 4096 {
                    return Err(error(
                        "R105",
                        "shared adapter root budget exceeded",
                        Span::default(),
                    ));
                }
                roots
                    .try_reserve(1)
                    .map_err(|_| error("R105", "shared root allocation failed", Span::default()))?;
                types
                    .try_reserve(1)
                    .map_err(|_| error("R105", "shared root allocation failed", Span::default()))?;
                roots.push(
                    context.type_id_of(root).map_err(|_| {
                        error("R010", "invalid shared root identity", Span::default())
                    })?,
                );
                types.push(root);
            }
        }
        let sort_work = types
            .len()
            .checked_mul(types.len().max(1).ilog2() as usize + 2)
            .and_then(|n| n.checked_add(work))
            .filter(|n| *n < limits.max_steps)
            .ok_or_else(|| {
                error(
                    "R100",
                    "shared schema lookup work budget exceeded",
                    Span::default(),
                )
            })?;
        let mut adapter = crate::shared_payload_adapter::AdapterLimits::default();
        adapter.max_bytes = adapter.max_bytes.min(limits.max_heap_bytes);
        adapter.max_work = adapter.max_work.min(limits.max_steps - sort_work);
        let schemas =
            crate::shared_payload_adapter::adapt_many(context, &roots, adapter).map_err(|e| {
                error(
                    "R105",
                    format!("shared schema admission failed: {e}"),
                    Span::default(),
                )
            })?;
        let mut values = Vec::new();
        values.try_reserve_exact(types.len()).map_err(|_| {
            error(
                "R105",
                "shared schema result allocation failed",
                Span::default(),
            )
        })?;
        values.extend(types.into_iter().zip(schemas));
        values.sort_unstable_by_key(|(ty, _)| *ty);
        Ok(Self { values })
    }
    fn get(&self, ty: Type, span: Span) -> Result<PayloadType, Diagnostic> {
        self.values
            .binary_search_by_key(&ty, |(actual, _)| *actual)
            .map(|index| self.values[index].1.clone())
            .map_err(|_| {
                error(
                    "R010",
                    "shared source type has no admitted payload schema",
                    span,
                )
            })
    }
}

#[derive(Clone, Default, Debug)]
pub(crate) struct SharedSchemaCache(Arc<std::sync::OnceLock<SharedSchemas>>);
impl PartialEq for SharedSchemaCache {
    fn eq(&self, _: &Self) -> bool {
        // Cache population is not checked-program semantic identity.
        true
    }
}
impl SharedSchemaCache {
    pub(crate) fn prepare_source(
        &self,
        program: &CheckedProgram,
        limits: &crate::source::Limits,
    ) -> Result<(), Diagnostic> {
        let runtime = RunLimits {
            max_steps: limits.max_steps.min(RunLimits::default().max_steps),
            max_stack_values: limits
                .max_stack_items
                .min(RunLimits::default().max_stack_values),
            max_heap_bytes: crate::shared_payload_adapter::AdapterLimits::default().max_bytes,
            ..RunLimits::default()
        };
        self.prepare(program.into(), &runtime)
    }
    pub(crate) fn prepare(
        &self,
        program: ReferenceFacts<'_>,
        limits: &RunLimits,
    ) -> Result<(), Diagnostic> {
        if self.0.get().is_none() {
            let schemas = SharedSchemas::prepare(program, limits)?;
            // A simultaneous reference invocation may win; both adapted the
            // exact same source context. Only the winning arena is published.
            let _ = self.0.set(schemas);
        }
        Ok(())
    }
    fn get(&self, ty: Type, span: Span) -> Result<PayloadType, Diagnostic> {
        self.0
            .get()
            .ok_or_else(|| error("R010", "shared schema cache is not admitted", span))?
            .get(ty, span)
    }
}

// Each prepared move leaf has a preallocated payload shell. Preparing an
// aggregate uses the carrier's exact existing shape/footprint checks.
struct MovePlan {
    source: Operand,
    destination: Vec<usize>,
}
struct ExportPlan {
    payload: LocalPayload,
    moves: Vec<MovePlan>,
    accounting: Vec<EdgeAccounting>,
}

impl Runtime<'_, '_> {
    fn shared_limits(&self) -> crate::shared_payload::Limits {
        crate::shared_payload::Limits {
            max_nodes: self.limits.max_stack_values.min(4096),
            max_bytes: self.limits.max_heap_bytes,
            max_type_nodes: crate::shared_payload::Limits::default().max_type_nodes,
        }
    }
    fn shared_schema(&self, ty: Type, span: Span) -> Result<PayloadType, Diagnostic> {
        self.shared_schemas
            .as_ref()
            .ok_or_else(|| {
                error(
                    "R010",
                    "shared execution lacks source schema admission",
                    span,
                )
            })?
            .get(ty, span)
    }
    fn shared_type(
        &mut self,
        family: SharedHandleFamily,
        payload: Type,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        let program = self.program;
        let context = program.type_context();
        for index in 0..context.len() {
            self.tick(span)?;
            let ty = context
                .ground_type(index)
                .map_err(|_| error("R010", "invalid shared type", span))?;
            if handle_parts(context, ty)
                .is_some_and(|(actual, inner)| actual == family && inner == payload)
            {
                return Ok(ty);
            }
        }
        Err(error(
            "R010",
            "shared operation has no exact source descriptor",
            span,
        ))
    }
    fn shared_handle(
        &mut self,
        operand: &Operand,
        family: SharedHandleFamily,
        payload: Type,
        mode: ParameterMode,
        span: Span,
    ) -> Result<SharedHandle, Diagnostic> {
        self.check_access(operand, mode, &[], span)?;
        if handle_parts(self.program.type_context(), operand.ty()) != Some((family, payload)) {
            return Err(error("R010", "shared family or payload mismatch", span));
        }
        let OwnerHandle::Shared(handle) = owner_snapshot(operand, span)? else {
            return Err(error("R010", "real shared owner storage required", span));
        };
        handle.with_edge(span, |_| Ok(()))?;
        Ok(handle)
    }
    fn reserve_shared_charge(
        &self,
        bytes: usize,
        span: Span,
    ) -> Result<RecordReservation, Diagnostic> {
        if bytes > self.staging_limit() {
            return Err(error("R105", "shared heap byte budget exceeded", span));
        }
        self.record_heap.fetch_add(bytes, Ordering::Relaxed);
        Ok(RecordReservation {
            heap: self.record_heap.clone(),
            bytes,
        })
    }
    fn new_shared_handle(
        &self,
        ty: Type,
        order: u64,
        span: Span,
    ) -> Result<SharedHandle, Diagnostic> {
        let control = self.reserve_shared_charge(512, span)?;
        Ok(SharedHandle::new(ty, order, control))
    }
    fn shared_import_lease(
        &mut self,
        account: &Rc<SharedAccounting>,
        span: Span,
    ) -> Result<Option<Rc<RecordReservation>>, Diagnostic> {
        if Arc::ptr_eq(&account._reservation.heap, &self.record_heap) {
            return Ok(None);
        }
        self.steps = self
            .steps
            .checked_add(self.shared_imports.len())
            .filter(|n| *n <= self.limits.max_steps)
            .ok_or_else(|| error("R100", "shared input lease lookup budget exceeded", span))?;
        self.shared_imports
            .retain(|entry| entry.lease.strong_count() != 0);
        for entry in &self.shared_imports {
            if entry.root.as_ptr() == Rc::as_ptr(account)
                && let Some(lease) = entry.lease.upgrade()
            {
                return Ok(Some(lease));
            }
        }
        if self.shared_imports.len() >= self.limits.max_stack_values.min(4096) {
            return Err(error(
                "R105",
                "shared input lease root budget exceeded",
                span,
            ));
        }
        let maximum = self.staging_limit().min(1_048_576);
        let bytes = {
            let mut work = OwnerWork {
                steps: &mut self.steps,
                max_steps: self.limits.max_steps,
                staging_bytes: 0,
                max_staging_bytes: maximum,
            };
            let mut pending = Vec::new();
            let mut seen = Vec::new();
            let mut bytes = 0usize;
            work.reserve(&mut pending, span)?;
            pending.push(account.clone());
            while let Some(current) = pending.pop() {
                work.tick(span)?;
                let identity = Rc::as_ptr(&current) as usize;
                let mut duplicate = false;
                for &previous in &seen {
                    work.tick(span)?;
                    if previous == identity {
                        duplicate = true;
                        break;
                    }
                }
                if duplicate {
                    continue;
                }
                if seen.len() >= 4096 {
                    return Err(error(
                        "R105",
                        "shared input graph allocation budget exceeded",
                        span,
                    ));
                }
                work.reserve(&mut seen, span)?;
                seen.push(identity);
                bytes = bytes
                    .checked_add(current._reservation.bytes)
                    .filter(|n| *n <= self.limits.max_heap_bytes)
                    .ok_or_else(|| {
                        error("R105", "shared input graph byte budget exceeded", span)
                    })?;
                for edge in current.edges.borrow().iter() {
                    work.tick(span)?;
                    if let Some(child) = &edge.strong {
                        work.reserve(&mut pending, span)?;
                        pending.push(child.clone());
                    }
                }
            }
            bytes
        };
        self.shared_imports.try_reserve(1).map_err(|_| {
            error(
                "R105",
                "shared input lease registry allocation failed",
                span,
            )
        })?;
        let lease = Rc::new(self.reserve_shared_charge(bytes, span)?);
        self.shared_imports.push(SharedImport {
            root: Rc::downgrade(account),
            lease: Rc::downgrade(&lease),
        });
        Ok(Some(lease))
    }
    fn reserve_shared_result(
        &self,
        stack: &mut Vec<Operand>,
        growing: bool,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if stack
            .len()
            .checked_add(usize::from(growing))
            .is_none_or(|n| n > self.limits.max_stack_values)
        {
            return Err(error("R103", "shared result stack budget exceeded", span));
        }
        if growing {
            stack
                .try_reserve(1)
                .map_err(|_| error("R105", "shared result staging allocation failed", span))?;
        }
        Ok(())
    }
    fn prepare_export(&mut self, input: &Operand, span: Span) -> Result<ExportPlan, Diagnostic> {
        if self.is_owner(input.ty()) {
            let root = owner_snapshot(input, span)?;
            let limit = self.staging_limit().min(1_048_576);
            let mut work = OwnerWork {
                steps: &mut self.steps,
                max_steps: self.limits.max_steps,
                staging_bytes: 0,
                max_staging_bytes: limit,
            };
            let _tree = owner_tree(&root, true, ParameterMode::Take, span, &mut work)?;
        }
        let mut moves = Vec::new();
        let mut accounting = Vec::new();
        let mut path = Vec::new();
        path.try_reserve_exact(128)
            .map_err(|_| error("R105", "shared conversion path allocation failed", span))?;
        let mut nodes = 0usize;
        let schema = self.shared_schema(input.ty(), span)?;
        let payload = self.prepare_export_node(
            input,
            schema,
            &mut path,
            &mut moves,
            &mut accounting,
            &mut nodes,
            span,
        )?;
        Ok(ExportPlan {
            payload,
            moves,
            accounting,
        })
    }
    #[allow(clippy::too_many_arguments)]
    fn prepare_export_node(
        &mut self,
        input: &Operand,
        schema: PayloadType,
        path: &mut Vec<usize>,
        moves: &mut Vec<MovePlan>,
        accounting: &mut Vec<EdgeAccounting>,
        nodes: &mut usize,
        span: Span,
    ) -> Result<LocalPayload, Diagnostic> {
        self.tick(span)?;
        *nodes += 1;
        if *nodes > self.limits.max_stack_values.min(4096) || path.len() >= 128 {
            return Err(error(
                "R105",
                "shared conversion shape budget exceeded",
                span,
            ));
        }
        let limits = self.shared_limits();
        if let Operand::Scalar(value) = input
            && let Some(value) = scalar_leaf(value)
        {
            return LocalPayload::scalar(value, limits).map_err(|e| carrier_error(e.error, span));
        }
        let (tag, children) = match input {
            Operand::Scalar(Value::Record(record)) => {
                let mut children = Vec::new();
                self.reserve_export_fields(record.fields().len(), *nodes, span)?;
                children
                    .try_reserve_exact(record.fields().len())
                    .map_err(|_| error("R105", "shared Copy field allocation failed", span))?;
                children.extend(record.fields().iter().cloned().map(Operand::Scalar));
                (None, Some(children))
            }
            Operand::Scalar(Value::Variant(value)) => {
                let mut children = Vec::new();
                children
                    .try_reserve_exact(1)
                    .map_err(|_| error("R105", "shared Copy variant allocation failed", span))?;
                children.push(Operand::Scalar(value.storage.payload.clone()));
                (Some(value.tag), Some(children))
            }
            _ => {
                let owner = owner_snapshot(input, span)?;
                permit_mode(&owner, ParameterMode::Take, span)?;
                match owner {
                    OwnerHandle::Record(record) => {
                        let storage = record.storage.borrow();
                        self.reserve_export_fields(storage.fields.len(), *nodes, span)?;
                        let mut children = Vec::new();
                        children
                            .try_reserve_exact(storage.fields.len())
                            .map_err(|_| {
                                error("R105", "shared field staging allocation failed", span)
                            })?;
                        for field in &storage.fields {
                            let OwnerField::Present(value) = field else {
                                return Err(error(
                                    "R106",
                                    "shared payload requires initialized fields",
                                    span,
                                ));
                            };
                            children.push(value.clone());
                        }
                        (storage.active_variant, Some(children))
                    }
                    OwnerHandle::Buffer(buffer) => {
                        let storage = buffer.storage.borrow();
                        let bytes = match &storage.octets {
                            Some(crate::octets::Data::Text(value)) => value.capacity(),
                            Some(crate::octets::Data::Bytes(value)) => value.capacity(),
                            None if storage.ty == Type::BufferI64 => storage
                                .values
                                .capacity()
                                .checked_mul(std::mem::size_of::<i64>())
                                .ok_or_else(|| {
                                    error("R105", "shared buffer byte length overflow", span)
                                })?,
                            None => {
                                return Err(error("R010", "shared payload storage missing", span));
                            }
                        };
                        if storage.view.is_some() {
                            return Err(error(
                                "R106",
                                "borrowed storage cannot move into a shared payload",
                                span,
                            ));
                        }
                        self.stage_export_move(input, path, moves, span)?;
                        return LocalPayload::reserve_leaf(schema, bytes, limits)
                            .map_err(|e| carrier_error(e, span));
                    }
                    OwnerHandle::Shared(handle) => {
                        if handle.projection.is_some() {
                            return Err(error("R106", "borrowed shared edge cannot move", span));
                        }
                        self.stage_export_move(input, path, moves, span)?;
                        accounting.try_reserve(1).map_err(|_| {
                            error("R105", "nested edge accounting allocation failed", span)
                        })?;
                        accounting.push(handle.storage.borrow().accounting.clone());
                        return LocalPayload::reserve_leaf(schema, 0, limits)
                            .map_err(|e| carrier_error(e, span));
                    }
                }
            }
        };
        let children =
            children.ok_or_else(|| error("R010", "unsupported shared payload storage", span))?;
        let mut fields = Vec::new();
        fields
            .try_reserve_exact(children.len())
            .map_err(|_| error("R105", "shared payload field allocation failed", span))?;
        for (index, child) in children.iter().enumerate() {
            path.push(index);
            let child_schema = schema
                .field_types(tag)
                .and_then(|fields| fields.get(index))
                .ok_or_else(|| error("R010", "prepared payload field schema mismatch", span))?
                .to_owned();
            fields.push(self.prepare_export_node(
                child,
                child_schema,
                path,
                moves,
                accounting,
                nodes,
                span,
            )?);
            path.pop();
        }
        if let Some(tag) = tag {
            LocalPayload::variant(schema, tag, fields, limits)
        } else {
            LocalPayload::record(schema, fields, limits)
        }
        .map_err(|e| carrier_error(e.error, span))
    }
    fn reserve_export_fields(
        &self,
        count: usize,
        nodes: usize,
        span: Span,
    ) -> Result<(), Diagnostic> {
        if count > self.limits.max_stack_values.min(4096).saturating_sub(nodes)
            || count
                .checked_mul(std::mem::size_of::<Operand>() + std::mem::size_of::<LocalPayload>())
                .is_none_or(|bytes| bytes > self.staging_limit().min(1_048_576))
        {
            return Err(error(
                "R105",
                "shared field conversion metadata budget exceeded",
                span,
            ));
        }
        Ok(())
    }
    fn stage_export_move(
        &self,
        input: &Operand,
        path: &[usize],
        moves: &mut Vec<MovePlan>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let bytes = (moves.len() + 1)
            .checked_mul(std::mem::size_of::<MovePlan>() + 128 * std::mem::size_of::<usize>())
            .filter(|bytes| *bytes <= self.staging_limit().min(1_048_576))
            .ok_or_else(|| error("R105", "shared move metadata budget exceeded", span))?;
        let _ = bytes;
        moves
            .try_reserve(1)
            .map_err(|_| error("R105", "shared move staging allocation failed", span))?;
        let mut destination = Vec::new();
        destination
            .try_reserve_exact(path.len())
            .map_err(|_| error("R105", "shared move path allocation failed", span))?;
        destination.extend_from_slice(path);
        moves.push(MovePlan {
            source: input.clone(),
            destination,
        });
        Ok(())
    }
    fn commit_export(payload: &mut LocalPayload, moves: Vec<MovePlan>) {
        for movement in moves {
            let mut destination = &mut *payload;
            for index in movement.destination {
                destination = destination.reserved_field_mut(index);
            }
            let owner = owner_snapshot(&movement.source, Span::default())
                .expect("preflight source remains live");
            let leaf = match owner {
                OwnerHandle::Buffer(buffer) => {
                    let mut storage = buffer.storage.borrow_mut();
                    match storage.octets.take() {
                        Some(crate::octets::Data::Text(value)) => Leaf::Text(value),
                        Some(crate::octets::Data::Bytes(value)) => Leaf::Bytes(value),
                        None if storage.ty == Type::BufferI64 => {
                            Leaf::Buffer(std::mem::take(&mut storage.values))
                        }
                        None => unreachable!("preflight owned payload storage"),
                    }
                }
                OwnerHandle::Shared(handle) => {
                    let mut storage = handle.storage.borrow_mut();
                    let edge = storage
                        .edge
                        .take()
                        .expect("preflight shared edge remains live");
                    storage.accounting = EdgeAccounting::default();
                    storage.control.take();
                    Leaf::Edge(edge)
                }
                OwnerHandle::Record(_) => unreachable!("aggregate has prepared field leaves"),
            };
            destination.fill_reserved_leaf(leaf);
        }
    }
    pub(super) fn shared_operation(
        &mut self,
        operation: SharedOperation,
        family: SharedHandleFamily,
        payload: &TypeExpr,
        stack: &mut Vec<Operand>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let TypeExpr::Ground(payload) = payload else {
            return Err(error(
                "G901",
                "shared operation needs ground source payload",
                span,
            ));
        };
        let payload = *payload;
        if operation == SharedOperation::Drop {
            let input = stack
                .last()
                .ok_or_else(|| error("R010", "shared drop underflow", span))?;
            self.shared_handle(input, family, payload, ParameterMode::Take, span)?;
            let owner =
                self.owner_argument(stack.last_mut().unwrap(), ParameterMode::Take, span)?;
            stack.pop();
            retire_owner(owner);
            return Ok(());
        }
        if operation == SharedOperation::Payload {
            return self.shared_payload_operation(family, payload, stack, span);
        }
        self.reserve_shared_result(stack, operation == SharedOperation::Empty, span)?;
        let result_family = if operation == SharedOperation::Downgrade {
            match family {
                SharedHandleFamily::LocalStrong => SharedHandleFamily::LocalWeak,
                SharedHandleFamily::AtomicStrong => SharedHandleFamily::AtomicWeak,
                _ => return Err(error("R010", "downgrade requires a strong family", span)),
            }
        } else {
            family
        };
        let ty = self.shared_type(result_family, payload, span)?;
        let order = next_ownership_order(&self.next_order, span)?;
        let result = self.new_shared_handle(ty, order, span)?;
        match operation {
            SharedOperation::New => {
                let input = stack
                    .last()
                    .ok_or_else(|| error("R010", "shared new underflow", span))?;
                if input.ty() != payload {
                    return Err(error("R010", "shared new payload mismatch", span));
                }
                if self.is_owner(payload) {
                    self.check_access(input, ParameterMode::Take, &[], span)?;
                }
                let ExportPlan {
                    payload: prepared,
                    moves,
                    accounting,
                } = self.prepare_export(input, span)?;
                let bytes = accounting
                    .capacity()
                    .checked_mul(std::mem::size_of::<EdgeAccounting>())
                    .and_then(|bytes| bytes.checked_add(prepared.reserved_bytes()))
                    .and_then(|bytes| bytes.checked_add(512))
                    .ok_or_else(|| error("R105", "shared allocation byte overflow", span))?;
                let charge = self.reserve_shared_charge(bytes, span)?;
                let account = Rc::new(SharedAccounting {
                    _reservation: charge,
                    edges: RefCell::new(accounting),
                    cleanup_parent: RefCell::new(None),
                });
                let limits = self.shared_limits();
                let edge = match family {
                    SharedHandleFamily::LocalStrong => {
                        LocalStrong::new_prepared(prepared, limits, |value| {
                            Self::commit_export(value, moves)
                        })
                        .map(ConfinedEdge::LocalStrong)
                    }
                    SharedHandleFamily::AtomicStrong => {
                        AtomicLocalStrong::new_prepared(prepared, limits, |value| {
                            Self::commit_export(value, moves)
                        })
                        .map(ConfinedEdge::AtomicStrong)
                    }
                    _ => return Err(error("R010", "new requires a strong family", span)),
                }
                .map_err(|e| carrier_error(e.error, span))?;
                let mut storage = result.storage.borrow_mut();
                storage.edge = Some(edge);
                storage.accounting.weak = Rc::downgrade(&account);
                storage.accounting.strong = Some(account);
                if let Some(Operand::Reference(binding)) = stack.last() {
                    binding.value.borrow_mut().take();
                }
                stack.pop();
            }
            SharedOperation::Empty => {
                let schema = self.shared_schema(payload, span)?;
                result.storage.borrow_mut().edge = Some(match family {
                    SharedHandleFamily::LocalWeak => ConfinedEdge::LocalWeak(
                        LocalWeak::empty(schema).map_err(|e| carrier_error(e.error, span))?,
                    ),
                    SharedHandleFamily::AtomicWeak => ConfinedEdge::AtomicWeak(
                        AtomicLocalWeak::empty(schema).map_err(|e| carrier_error(e.error, span))?,
                    ),
                    _ => return Err(error("R010", "empty requires a weak family", span)),
                });
            }
            SharedOperation::Retain | SharedOperation::Downgrade => {
                let input = stack
                    .last()
                    .ok_or_else(|| error("R010", "shared borrow underflow", span))?;
                let handle = self.shared_handle(input, family, payload, ParameterMode::In, span)?;
                let account = self.edge_accounting(&handle, span)?;
                let (edge, account) = if operation == SharedOperation::Retain {
                    let edge = handle.with_edge(span, |edge| {
                        Ok(match edge {
                            ConfinedEdge::LocalStrong(v) => ConfinedEdge::LocalStrong(v.retain()),
                            ConfinedEdge::AtomicStrong(v) => ConfinedEdge::AtomicStrong(v.retain()),
                            ConfinedEdge::LocalWeak(v) => ConfinedEdge::LocalWeak(v.retain()),
                            ConfinedEdge::AtomicWeak(v) => ConfinedEdge::AtomicWeak(v.retain()),
                            _ => {
                                return Err(error(
                                    "R010",
                                    "foreign transferable carrier in reference storage",
                                    span,
                                ));
                            }
                        })
                    })?;
                    (edge, account)
                } else {
                    let edge = handle.with_edge(span, |edge| {
                        Ok(match edge {
                            ConfinedEdge::LocalStrong(v) => ConfinedEdge::LocalWeak(v.downgrade()),
                            ConfinedEdge::AtomicStrong(v) => {
                                ConfinedEdge::AtomicWeak(v.downgrade())
                            }
                            _ => {
                                return Err(error(
                                    "R010",
                                    "downgrade requires strong storage",
                                    span,
                                ));
                            }
                        })
                    })?;
                    let weak_lease = account.lease.as_ref().map_or_else(Weak::new, Rc::downgrade);
                    (
                        edge,
                        EdgeAccounting {
                            strong: None,
                            weak: account.weak,
                            lease: None,
                            weak_lease,
                        },
                    )
                };
                {
                    let mut storage = result.storage.borrow_mut();
                    storage.edge = Some(edge);
                    storage.accounting = account;
                }
                self.end_temporary_view(input, span)?;
                if matches!(input, Operand::Owned(_)) {
                    handle.retire();
                }
                stack.pop();
                stack.push(Operand::Owned(OwnerHandle::Shared(result)));
                return Ok(());
            }
            SharedOperation::Payload | SharedOperation::Drop => {
                unreachable!("non-allocating operations handled before owner staging")
            }
        }
        stack.push(Operand::Owned(OwnerHandle::Shared(result)));
        Ok(())
    }
    fn shared_payload_operation(
        &mut self,
        family: SharedHandleFamily,
        payload: Type,
        stack: &mut Vec<Operand>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let input = stack
            .last()
            .ok_or_else(|| error("R010", "shared payload underflow", span))?;
        let handle = self.shared_handle(input, family, payload, ParameterMode::In, span)?;
        let projected = handle.project(PAYLOAD_STEP, payload, span)?;
        if self
            .program
            .type_context()
            .capabilities_of(payload)
            .is_ok_and(|caps| caps.copy)
        {
            let value = projected
                .with_view(span, |view| self.copy_payload_value(payload, view, 0, span))?;
            self.end_temporary_view(input, span)?;
            if matches!(input, Operand::Owned(_)) {
                handle.retire();
            }
            stack.pop();
            stack.push(Operand::Scalar(value));
        } else {
            if !matches!(input, Operand::Reference(_)) {
                return Err(error(
                    "R106",
                    "payload view requires a surviving strong binding or retained view",
                    span,
                ));
            }
            let binding =
                self.create_view(input, &[PAYLOAD_STEP], ParameterMode::In, true, span)?;
            if let Operand::Reference(parent) = input
                && parent.temporary
                && let Some(loan) = &parent.loan
            {
                loan.auto_end.set(true);
            }
            stack.pop();
            stack.push(Operand::Reference(binding));
        }
        Ok(())
    }
    fn edge_accounting(
        &mut self,
        handle: &SharedHandle,
        span: Span,
    ) -> Result<EdgeAccounting, Diagnostic> {
        if handle.projection.is_none() {
            return Ok(handle.storage.borrow().accounting.clone());
        }
        let storage = handle.storage.borrow();
        let inherited_lease = storage
            .accounting
            .lease
            .clone()
            .filter(|lease| Arc::ptr_eq(&lease.heap, &self.record_heap));
        let mut account = storage
            .accounting
            .strong
            .clone()
            .ok_or_else(|| error("R106", "shared payload accounting expired", span))?;
        let mut view = edge_payload(
            storage
                .edge
                .as_ref()
                .ok_or_else(|| error("R106", "shared storage expired", span))?,
            span,
        )?
        .view();
        let mut ordinal = 0usize;
        fn count_edges(
            runtime: &mut Runtime<'_, '_>,
            view: PayloadRef<'_, Confined>,
            ordinal: &mut usize,
            depth: usize,
            span: Span,
        ) -> Result<(), Diagnostic> {
            runtime.tick(span)?;
            if depth >= 128 {
                return Err(error("R105", "nested edge accounting depth exceeded", span));
            }
            if view.edge().is_some() {
                *ordinal += 1;
            }
            if let Some(count) = view.field_count() {
                for index in 0..count {
                    count_edges(
                        runtime,
                        view.field(index).unwrap(),
                        ordinal,
                        depth + 1,
                        span,
                    )?;
                }
            }
            Ok(())
        }
        for &step in handle.projection.as_ref().unwrap().iter().skip(1) {
            self.tick(span)?;
            if step == PAYLOAD_STEP {
                let next = account
                    .edges
                    .borrow()
                    .get(ordinal)
                    .cloned()
                    .ok_or_else(|| error("R106", "nested payload accounting missing", span))?;
                account = next.strong.ok_or_else(|| {
                    error("R106", "nested strong payload accounting expired", span)
                })?;
                view = edge_payload(
                    view.edge()
                        .ok_or_else(|| error("R106", "nested payload edge missing", span))?,
                    span,
                )?
                .view();
                ordinal = 0;
            } else {
                for index in 0..step {
                    count_edges(
                        self,
                        view.field(index)
                            .ok_or_else(|| error("R106", "nested edge sibling missing", span))?,
                        &mut ordinal,
                        0,
                        span,
                    )?;
                }
                view = view
                    .field(step)
                    .ok_or_else(|| error("R106", "nested edge field missing", span))?;
            }
        }
        if view.edge().is_none() {
            return Err(error(
                "R106",
                "accounting requires an exact shared edge",
                span,
            ));
        }
        let mut result = account
            .edges
            .borrow()
            .get(ordinal)
            .cloned()
            .ok_or_else(|| error("R106", "nested edge accounting missing", span))?;
        if result.strong.is_some() {
            result.lease = inherited_lease.or_else(|| {
                result
                    .lease
                    .take()
                    .filter(|lease| Arc::ptr_eq(&lease.heap, &self.record_heap))
            });
            if result.lease.is_none()
                && let Some(account) = &result.strong
            {
                result.lease = self.shared_import_lease(account, span)?;
            }
        } else {
            result.lease = None;
        }
        result.weak_lease = result
            .weak_lease
            .upgrade()
            .filter(|lease| Arc::ptr_eq(&lease.heap, &self.record_heap))
            .as_ref()
            .map_or_else(Weak::new, Rc::downgrade);
        if let Some(lease) = &result.lease {
            result.weak_lease = Rc::downgrade(lease);
        }
        Ok(result)
    }
    fn copy_payload_value(
        &mut self,
        ty: Type,
        view: PayloadRef<'_, Confined>,
        depth: usize,
        span: Span,
    ) -> Result<Value, Diagnostic> {
        self.tick(span)?;
        if depth >= 128 {
            return Err(error("R105", "shared Copy payload depth exceeded", span));
        }
        if let Some(value) = view.scalar() {
            return scalar_value(value, span);
        }
        let context = self.program.type_context().clone();
        match context
            .definition_of(ty)
            .map_err(|_| error("R010", "invalid Copy payload type", span))?
        {
            TypeDefinition::Record { fields, .. } => {
                let reservation = self.reserve_record(fields.len(), span)?;
                let mut values = Vec::new();
                values
                    .try_reserve_exact(fields.len())
                    .map_err(|_| error("R105", "Copy payload field allocation failed", span))?;
                for (index, field) in fields.iter().enumerate() {
                    let ty = context
                        .ground_type(field.ty)
                        .map_err(|_| error("R010", "invalid payload field type", span))?;
                    values.push(
                        self.copy_payload_value(
                            ty,
                            view.field(index)
                                .ok_or_else(|| error("R010", "missing payload field", span))?,
                            depth + 1,
                            span,
                        )?,
                    );
                }
                self.record(ty, values, reservation, span)
            }
            TypeDefinition::TaggedUnion { .. } => {
                let tag = view
                    .variant_tag()
                    .ok_or_else(|| error("R010", "missing payload variant tag", span))?;
                let payload_ty = context
                    .variant_payload_type(ty, tag)
                    .map_err(|_| error("R010", "invalid payload variant", span))?;
                let reservation = self.reserve_record(1, span)?;
                let payload = self.copy_payload_value(
                    payload_ty,
                    view.field(0)
                        .ok_or_else(|| error("R010", "missing variant payload", span))?,
                    depth + 1,
                    span,
                )?;
                Ok(Value::Variant(VariantValue {
                    context,
                    ty,
                    tag,
                    storage: Rc::new(VariantStorage {
                        payload,
                        depth: depth + 1,
                        _reservation: reservation,
                    }),
                }))
            }
            _ => Err(error("R010", "payload is not Copy storage", span)),
        }
    }
}

struct ImportNode {
    output: Option<Operand>,
    children: Vec<usize>,
    parent: Option<(usize, usize)>,
}
struct ImportPlan {
    nodes: Vec<ImportNode>,
    pending: Vec<(usize, LocalPayload)>,
    lease: Option<Rc<RecordReservation>>,
}
impl ImportPlan {
    fn commit(mut self, payload: LocalPayload, limits: crate::shared_payload::Limits) -> Operand {
        self.pending.push((0, payload));
        while let Some((index, value)) = self.pending.pop() {
            if self.nodes[index].children.is_empty() {
                match self.nodes[index].output.as_mut().unwrap() {
                    Operand::Owned(OwnerHandle::Buffer(buffer)) => {
                        let leaf = value
                            .into_leaf(limits)
                            .expect("preflight leaf remains admitted");
                        let mut storage = buffer.storage.borrow_mut();
                        match leaf {
                            Leaf::Text(value) => {
                                storage.octets = Some(crate::octets::Data::Text(value));
                            }
                            Leaf::Bytes(value) => {
                                storage.octets = Some(crate::octets::Data::Bytes(value));
                            }
                            Leaf::Buffer(value) => storage.values = value,
                            _ => unreachable!("preflight owned storage leaf"),
                        }
                    }
                    Operand::Owned(OwnerHandle::Shared(handle)) => {
                        let Leaf::Edge(edge) = value
                            .into_leaf(limits)
                            .expect("preflight edge remains admitted")
                        else {
                            unreachable!("preflight shared edge")
                        };
                        handle.storage.borrow_mut().edge = Some(edge);
                    }
                    // A Copy subtree was fully materialized before extraction.
                    Operand::Scalar(_) => drop(value),
                    Operand::Owned(OwnerHandle::Record(_)) => {
                        drop(
                            value
                                .into_fields(limits)
                                .expect("preflight empty aggregate"),
                        );
                    }
                    _ => unreachable!("preflight import destination"),
                }
            } else {
                let fields = value
                    .into_fields(limits)
                    .expect("preflight aggregate remains admitted");
                for (child, value) in self.nodes[index].children.iter().copied().zip(fields) {
                    self.pending.push((child, value));
                }
            }
        }
        // Child indices follow their parents. Publish into preallocated owner
        // fields in reverse order; no allocation or fallible work follows claim.
        for index in (1..self.nodes.len()).rev() {
            let (parent, field) = self.nodes[index].parent.unwrap();
            let value = self.nodes[index].output.take().unwrap();
            let Some(Operand::Owned(OwnerHandle::Record(record))) =
                self.nodes[parent].output.as_ref()
            else {
                unreachable!("preflight aggregate parent")
            };
            record.storage.borrow_mut().fields[field] = OwnerField::Present(value);
        }
        self.nodes[0].output.take().unwrap()
    }
}

impl Runtime<'_, '_> {
    pub(super) fn import_shared(
        &mut self,
        value: SharedValue,
        span: Span,
    ) -> Result<Operand, Diagnostic> {
        if !self.program.profile().is_shared()
            || self
                .program
                .type_context()
                .type_definition(
                    &value
                        .context
                        .type_id_of(value.ty())
                        .map_err(|_| error("R010", "invalid host shared identity", span))?,
                )
                .is_err()
            || value.handle.projection.is_some()
        {
            return Err(error(
                "R010",
                "shared host value belongs to another checked source context",
                span,
            ));
        }
        value.handle.with_edge(span, |_| Ok(()))?;
        let handle = self.new_shared_handle(
            value.ty(),
            next_ownership_order(&self.next_order, span)?,
            span,
        )?;
        let mut accounting = value.handle.storage.borrow().accounting.clone();
        accounting.lease = if let Some(account) = &accounting.strong {
            self.shared_import_lease(account, span)?
        } else {
            None
        };
        // A previous invocation's weak lease never grants this invocation quota.
        accounting.weak_lease = accounting
            .lease
            .as_ref()
            .map_or_else(Weak::new, Rc::downgrade);
        // Host observation aliases lose access at the move boundary. They cannot
        // reenter another evaluator and retire a currently borrowed source owner.
        let mut original = value.handle.storage.borrow_mut();
        let mut destination = handle.storage.borrow_mut();
        destination.edge = original.edge.take();
        destination.accounting = accounting;
        original.accounting = EdgeAccounting::default();
        original.control.take();
        drop(destination);
        Ok(Operand::Owned(OwnerHandle::Shared(handle)))
    }
    pub(super) fn import_owned(
        &mut self,
        value: OwnedValue,
        span: Span,
    ) -> Result<Operand, Diagnostic> {
        let context = self.program.type_context();
        let ty = value.binding.ty;
        if !self.program.profile().is_shared()
            || value
                .context
                .type_id_of(ty)
                .and_then(|id| context.type_definition(&id))
                .is_err()
        {
            return Err(error(
                "R010",
                "owning host aggregate belongs to another source context",
                span,
            ));
        }
        let root = value
            .binding
            .value
            .borrow()
            .clone()
            .ok_or_else(|| error("R010", "owning host aggregate was moved or dropped", span))?;
        let maximum = self.staging_limit().min(1_048_576);
        let tree = {
            let mut work = OwnerWork {
                steps: &mut self.steps,
                max_steps: self.limits.max_steps,
                staging_bytes: 0,
                max_staging_bytes: maximum,
            };
            owner_tree(&root, true, ParameterMode::Take, span, &mut work)?
        };
        let mut shared = Vec::new();
        shared.try_reserve_exact(tree.shared.len()).map_err(|_| {
            error(
                "R105",
                "host aggregate edge staging allocation failed",
                span,
            )
        })?;
        // Copy aggregates own immutable heap storage too. Reimport their trees
        // into this invocation before moving any affine host obligation.
        let mut copies = Vec::new();
        let mut work = OwnerWork {
            steps: &mut self.steps,
            max_steps: self.limits.max_steps,
            staging_bytes: 0,
            max_staging_bytes: maximum,
        };
        for record in &tree.records {
            let storage = record.storage.borrow();
            for (index, field) in storage.fields.iter().enumerate() {
                work.tick(span)?;
                if let OwnerField::Present(Operand::Scalar(
                    value @ (Value::Record(_) | Value::Variant(_)),
                )) = field
                {
                    work.reserve(&mut copies, span)?;
                    copies.push((record.clone(), index, value.clone()));
                }
            }
        }
        for (_, _, value) in &mut copies {
            *value = self.import_value(value.clone(), 0, span)?;
        }
        let mut bytes = 0usize;
        for buffer in &tree.buffers {
            self.tick(span)?;
            let storage = buffer.storage.borrow();
            if storage.view.is_some() {
                return Err(error(
                    "R106",
                    "host aggregate cannot own an octet view",
                    span,
                ));
            }
            if !Rc::ptr_eq(&storage.heap, &self.heap) {
                bytes = bytes
                    .checked_add(storage.bytes)
                    .ok_or_else(|| error("R105", "host aggregate byte overflow", span))?;
            }
        }
        for record in &tree.records {
            self.tick(span)?;
            let storage = record.storage.borrow();
            if !Arc::ptr_eq(&storage._reservation.heap, &self.record_heap) {
                bytes = bytes
                    .checked_add(storage._reservation.bytes)
                    .ok_or_else(|| error("R105", "host aggregate byte overflow", span))?;
            }
        }
        for handle in &tree.shared {
            self.tick(span)?;
            handle.with_edge(span, |_| Ok(()))?;
            let mut accounting = handle.storage.borrow().accounting.clone();
            accounting.lease = if let Some(account) = &accounting.strong {
                self.shared_import_lease(account, span)?
            } else {
                None
            };
            accounting.weak_lease = accounting
                .lease
                .as_ref()
                .map_or_else(Weak::new, Rc::downgrade);
            if let Some(control) = &handle.storage.borrow().control
                && !Arc::ptr_eq(&control.heap, &self.record_heap)
            {
                bytes = bytes
                    .checked_add(control.bytes)
                    .ok_or_else(|| error("R105", "host aggregate control byte overflow", span))?;
            }
            shared.push(accounting);
        }
        if bytes > self.staging_limit() {
            return Err(error(
                "R105",
                "host aggregate input heap budget exceeded",
                span,
            ));
        }
        // All graph traversal, leases, output slots, and quota checks precede
        // the move. Ordinary affine storage is exclusive, so its reservations
        // can transfer ledgers; only genuinely shared pointees need leases.
        for buffer in &tree.buffers {
            let mut storage = buffer.storage.borrow_mut();
            if !Rc::ptr_eq(&storage.heap, &self.heap) {
                storage.heap.set(
                    storage
                        .heap
                        .get()
                        .checked_sub(storage.bytes)
                        .expect("input buffer accounting"),
                );
                if let Some(trace) = &storage.trace {
                    trace.borrow_mut().released(storage.bytes);
                }
                self.heap.set(self.heap.get() + storage.bytes);
                storage.heap = self.heap.clone();
                storage.trace = self.trace.clone();
            }
        }
        for record in &tree.records {
            let mut storage = record.storage.borrow_mut();
            if !Arc::ptr_eq(&storage._reservation.heap, &self.record_heap) {
                let bytes = storage._reservation.bytes;
                self.record_heap.fetch_add(bytes, Ordering::Relaxed);
                storage._reservation = RecordReservation {
                    heap: self.record_heap.clone(),
                    bytes,
                };
            }
        }
        for (record, index, value) in copies {
            record.storage.borrow_mut().fields[index] = OwnerField::Present(Operand::Scalar(value));
        }
        for (handle, accounting) in tree.shared.iter().zip(shared) {
            let mut storage = handle.storage.borrow_mut();
            if let Some(control) = &storage.control
                && !Arc::ptr_eq(&control.heap, &self.record_heap)
            {
                let bytes = control.bytes;
                self.record_heap.fetch_add(bytes, Ordering::Relaxed);
                storage.control = Some(RecordReservation {
                    heap: self.record_heap.clone(),
                    bytes,
                });
            }
            storage.accounting = accounting;
        }
        Ok(Operand::Owned(
            value
                .binding
                .value
                .borrow_mut()
                .take()
                .expect("preflight host aggregate remains live"),
        ))
    }
    pub(super) fn shared_view_step(
        &self,
        handle: &SharedHandle,
        field: usize,
        span: Span,
    ) -> Result<SharedHandle, Diagnostic> {
        let context = self.program.type_context();
        let ty = if field == PAYLOAD_STEP {
            let (family, payload) = handle_parts(context, handle.ty)
                .ok_or_else(|| error("R106", "payload path requires a shared handle", span))?;
            if !matches!(
                family,
                SharedHandleFamily::LocalStrong | SharedHandleFamily::AtomicStrong
            ) {
                return Err(error("R106", "weak payload projection is forbidden", span));
            }
            payload
        } else {
            match context
                .definition_of(handle.ty)
                .map_err(|_| error("R106", "invalid shared field path", span))?
            {
                TypeDefinition::Record { fields, .. } => context
                    .ground_type(
                        fields
                            .get(field)
                            .ok_or_else(|| error("R106", "shared field index out of bounds", span))?
                            .ty,
                    )
                    .map_err(|_| error("R106", "invalid shared field type", span))?,
                TypeDefinition::TaggedUnion { .. } if field == 0 => {
                    let tag = handle.with_view(span, |view| {
                        view.variant_tag()
                            .ok_or_else(|| error("R010", "shared variant tag missing", span))
                    })?;
                    context
                        .variant_payload_type(handle.ty, tag)
                        .map_err(|_| error("R106", "shared variant payload type mismatch", span))?
                }
                _ => {
                    return Err(error(
                        "R106",
                        "shared field path requires an aggregate",
                        span,
                    ));
                }
            }
        };
        let projected = handle.project(field, ty, span)?;
        projected.with_view(span, |_| Ok(()))?;
        Ok(projected)
    }
    pub(super) fn read_shared_field(
        &mut self,
        receiver: &Operand,
        handle: &SharedHandle,
        field: usize,
        span: Span,
    ) -> Result<Operand, Diagnostic> {
        self.check_access(receiver, ParameterMode::In, &[field], span)?;
        let projected = self.shared_view_step(handle, field, span)?;
        if !self
            .program
            .type_context()
            .capabilities_of(projected.ty)
            .is_ok_and(|caps| caps.copy)
        {
            return Err(error(
                "R106",
                "non-Copy payload fields require an immutable field view",
                span,
            ));
        }
        projected
            .with_view(span, |view| {
                self.copy_payload_value(projected.ty, view, 0, span)
            })
            .map(Operand::Scalar)
    }
    fn prepare_import(
        &mut self,
        payload: Type,
        owner: &SharedHandle,
        span: Span,
    ) -> Result<ImportPlan, Diagnostic> {
        let accounting = self.edge_accounting(owner, span)?;
        let account = accounting
            .strong
            .ok_or_else(|| error("R010", "strong payload accounting missing", span))?;
        let mut plan = ImportPlan {
            nodes: Vec::new(),
            pending: Vec::new(),
            lease: accounting.lease,
        };
        let mut edge_index = 0usize;
        owner.with_edge(span, |edge| {
            let value = edge_payload(edge, span)?;
            value
                .view()
                .admit(self.shared_limits())
                .map_err(|e| carrier_error(e, span))?;
            if value.ty() != &self.shared_schema(payload, span)? {
                return Err(error(
                    "R010",
                    "payload carrier has another generative schema",
                    span,
                ));
            }
            self.prepare_import_node(
                payload,
                value.view(),
                None,
                &account,
                &mut edge_index,
                &mut plan,
                0,
                span,
            )?;
            Ok(())
        })?;
        plan.pending
            .try_reserve_exact(plan.nodes.len())
            .map_err(|_| {
                error(
                    "R105",
                    "payload extraction worklist allocation failed",
                    span,
                )
            })?;
        Ok(plan)
    }
    #[allow(clippy::too_many_arguments)]
    fn prepare_import_node(
        &mut self,
        ty: Type,
        view: PayloadRef<'_, Confined>,
        parent: Option<(usize, usize)>,
        accounting: &SharedAccounting,
        edge_index: &mut usize,
        plan: &mut ImportPlan,
        depth: usize,
        span: Span,
    ) -> Result<usize, Diagnostic> {
        self.tick(span)?;
        if depth >= 128 || plan.nodes.len() >= self.limits.max_stack_values.min(4096) {
            return Err(error(
                "R105",
                "payload extraction shape budget exceeded",
                span,
            ));
        }
        let bytes = (plan.nodes.len() + 1)
            .checked_mul(
                std::mem::size_of::<ImportNode>()
                    + std::mem::size_of::<(usize, LocalPayload)>()
                    + 2 * std::mem::size_of::<usize>(),
            )
            .filter(|bytes| *bytes <= self.staging_limit().min(1_048_576))
            .ok_or_else(|| error("R105", "payload extraction metadata budget exceeded", span))?;
        let _ = bytes;
        plan.nodes.try_reserve(1).map_err(|_| {
            error(
                "R105",
                "payload extraction metadata allocation failed",
                span,
            )
        })?;
        let index = plan.nodes.len();
        let mut children = Vec::new();
        let output = if self
            .program
            .type_context()
            .capabilities_of(ty)
            .is_ok_and(|caps| caps.copy)
        {
            Operand::Scalar(self.copy_payload_value(ty, view, depth, span)?)
        } else if view.edge().is_some() {
            let handle =
                self.new_shared_handle(ty, next_ownership_order(&self.next_order, span)?, span)?;
            handle.storage.borrow_mut().accounting = accounting
                .edges
                .borrow()
                .get(*edge_index)
                .cloned()
                .ok_or_else(|| {
                    error("R010", "payload extraction edge accounting mismatch", span)
                })?;
            if let Some(lease) = &plan.lease {
                let mut storage = handle.storage.borrow_mut();
                if storage.accounting.strong.is_some() {
                    storage.accounting.lease = Some(lease.clone());
                    storage.accounting.weak_lease = Rc::downgrade(lease);
                } else {
                    storage.accounting.lease = None;
                    storage.accounting.weak_lease = Weak::new();
                }
            }
            *edge_index += 1;
            Operand::Owned(OwnerHandle::Shared(handle))
        } else if view.text().is_some() || view.bytes().is_some() || view.buffer_i64().is_some() {
            let bytes = view
                .reserved_bytes()
                .checked_add(192)
                .ok_or_else(|| error("R105", "payload storage byte overflow", span))?;
            if bytes > self.staging_limit() {
                return Err(error(
                    "R105",
                    "payload extraction heap budget exceeded",
                    span,
                ));
            }
            let order = next_ownership_order(&self.next_order, span)?;
            self.heap.set(self.heap.get() + bytes);
            Operand::Owned(OwnerHandle::Buffer(BufferHandle {
                storage: Rc::new(RefCell::new(BufferStorage {
                    view: None,
                    values: Vec::new(),
                    octets: None,
                    ty,
                    heap: self.heap.clone(),
                    bytes,
                    owner_order: Cell::new(order),
                    next_order: self.next_order.clone(),
                    trace: self.trace.clone(),
                })),
                mode: ParameterMode::Take,
            }))
        } else {
            let count = view
                .field_count()
                .ok_or_else(|| error("R010", "payload extraction aggregate missing", span))?;
            let reservation = self.reserve_owner_record(count, span)?;
            let mut fields = Vec::new();
            fields
                .try_reserve_exact(count)
                .map_err(|_| error("R105", "payload extraction field allocation failed", span))?;
            fields.resize_with(count, || OwnerField::Hole);
            children
                .try_reserve_exact(count)
                .map_err(|_| error("R105", "payload extraction child allocation failed", span))?;
            Operand::Owned(OwnerHandle::Record(OwnerRecordHandle {
                storage: Rc::new(RefCell::new(OwnerRecordStorage {
                    ty,
                    active_variant: view.variant_tag(),
                    cleanup_parent: None,
                    fields,
                    owner_order: next_ownership_order(&self.next_order, span)?,
                    revision: 1,
                    _reservation: reservation,
                })),
                mode: ParameterMode::Take,
            }))
        };
        plan.nodes.push(ImportNode {
            output: Some(output),
            children,
            parent,
        });
        if matches!(
            plan.nodes[index].output,
            Some(Operand::Owned(OwnerHandle::Record(_)))
        ) {
            let context = self.program.type_context().clone();
            let count = view.field_count().unwrap();
            for field in 0..count {
                let child_ty = if let Some(tag) = view.variant_tag() {
                    context.variant_payload_type(ty, tag).map_err(|_| {
                        error("R010", "payload extraction variant type mismatch", span)
                    })?
                } else {
                    let TypeDefinition::Record { fields, .. } = context
                        .definition_of(ty)
                        .map_err(|_| error("R010", "payload extraction type mismatch", span))?
                    else {
                        return Err(error("R010", "payload extraction record missing", span));
                    };
                    context.ground_type(fields[field].ty).map_err(|_| {
                        error("R010", "payload extraction field type mismatch", span)
                    })?
                };
                let child = self.prepare_import_node(
                    child_ty,
                    view.field(field).unwrap(),
                    Some((index, field)),
                    accounting,
                    edge_index,
                    plan,
                    depth + 1,
                    span,
                )?;
                plan.nodes[index].children.push(child);
            }
        }
        Ok(index)
    }
    #[inline(never)]
    pub(super) fn shared_match_control(
        &mut self,
        node: &crate::ast::Node,
        stack: &mut Vec<Operand>,
        locals: &mut Locals,
    ) -> Result<(), Diagnostic> {
        let NodeKind::SharedMatch {
            success_body,
            failure_body,
            ..
        } = &node.kind
        else {
            unreachable!()
        };
        let success = self.stage_shared_match(node, stack)?;
        self.block(
            if success { success_body } else { failure_body },
            stack,
            &mut locals.clone(),
        )?;
        self.consume_join_outputs(node, stack)?;
        Ok(())
    }
    // Carrier plans and edges finish before entering the selected source arm.
    #[inline(never)]
    fn stage_shared_match(
        &mut self,
        node: &crate::ast::Node,
        stack: &mut Vec<Operand>,
    ) -> Result<bool, Diagnostic> {
        let NodeKind::SharedMatch {
            operation,
            family,
            payload,
            ..
        } = &node.kind
        else {
            unreachable!()
        };
        let TypeExpr::Ground(payload) = payload else {
            return Err(error(
                "G901",
                "shared match needs ground source payload",
                node.span,
            ));
        };
        let span = node.span;
        self.reserve_shared_result(stack, false, span)?;
        let input = stack
            .last()
            .ok_or_else(|| error("R010", "shared match underflow", span))?;
        let owner = self.shared_handle(
            input,
            *family,
            *payload,
            if *operation == SharedMatchOperation::Unwrap {
                ParameterMode::Take
            } else {
                ParameterMode::In
            },
            span,
        )?;
        let success = match operation {
            SharedMatchOperation::Upgrade => {
                let strong_family = match family {
                    SharedHandleFamily::LocalWeak => SharedHandleFamily::LocalStrong,
                    SharedHandleFamily::AtomicWeak => SharedHandleFamily::AtomicStrong,
                    _ => return Err(error("R010", "upgrade requires a weak family", span)),
                };
                let strong_ty = self.shared_type(strong_family, *payload, span)?;
                let result = self.new_shared_handle(
                    strong_ty,
                    next_ownership_order(&self.next_order, span)?,
                    span,
                )?;
                let mut accounting = self.edge_accounting(&owner, span)?;
                accounting.strong = accounting.weak.upgrade();
                accounting.lease = accounting
                    .weak_lease
                    .upgrade()
                    .filter(|lease| Arc::ptr_eq(&lease.heap, &self.record_heap));
                if accounting.lease.is_none()
                    && let Some(account) = &accounting.strong
                {
                    accounting.lease = self.shared_import_lease(account, span)?;
                }
                accounting.weak_lease = accounting
                    .lease
                    .as_ref()
                    .map_or_else(Weak::new, Rc::downgrade);
                let edge = owner.with_edge(span, |edge| {
                    Ok(match edge {
                        ConfinedEdge::LocalWeak(value) => {
                            value.upgrade().map(ConfinedEdge::LocalStrong)
                        }
                        ConfinedEdge::AtomicWeak(value) => {
                            value.upgrade().map(ConfinedEdge::AtomicStrong)
                        }
                        _ => return Err(error("R010", "upgrade requires real weak storage", span)),
                    })
                })?;
                self.end_temporary_view(input, span)?;
                if matches!(input, Operand::Owned(_)) {
                    owner.retire();
                }
                stack.pop();
                if let Some(edge) = edge {
                    let mut storage = result.storage.borrow_mut();
                    storage.edge = Some(edge);
                    storage.accounting = accounting;
                    drop(storage);
                    stack.push(Operand::Owned(OwnerHandle::Shared(result)));
                    true
                } else {
                    false
                }
            }
            SharedMatchOperation::Unwrap => {
                let output_order = next_ownership_order(&self.next_order, span)?;
                let plan = self.prepare_import(*payload, &owner, span)?;
                let limits = self.shared_limits();
                let edge = owner
                    .storage
                    .borrow_mut()
                    .edge
                    .take()
                    .expect("preflight strong remains live");
                let extracted = match edge {
                    ConfinedEdge::LocalStrong(value) => {
                        value
                            .try_unwrap(limits)
                            .map_err(|e| crate::shared_payload::Rejected {
                                error: e.error,
                                input: ConfinedEdge::LocalStrong(e.input),
                            })
                    }
                    ConfinedEdge::AtomicStrong(value) => {
                        value
                            .try_unwrap(limits)
                            .map_err(|e| crate::shared_payload::Rejected {
                                error: e.error,
                                input: ConfinedEdge::AtomicStrong(e.input),
                            })
                    }
                    edge => {
                        owner.storage.borrow_mut().edge = Some(edge);
                        return Err(error("R010", "unwrap requires strong storage", span));
                    }
                };
                match extracted {
                    Ok(value) => {
                        let output = plan.commit(value, limits);
                        owner.storage.borrow_mut().accounting = EdgeAccounting::default();
                        owner.storage.borrow_mut().control.take();
                        if let Some(Operand::Reference(binding)) = stack.last() {
                            binding.value.borrow_mut().take();
                        }
                        stack.pop();
                        stack.push(output);
                        true
                    }
                    Err(rejected) => {
                        owner.storage.borrow_mut().edge = Some(rejected.input);
                        if rejected.error != crate::shared_payload::Error::NotUnique {
                            return Err(carrier_error(rejected.error, span));
                        }
                        // Failure forwards this exact incoming owner, never retain.
                        if let Some(Operand::Reference(binding)) = stack.last() {
                            binding.value.borrow_mut().take();
                        }
                        stack.pop();
                        owner.set_order(output_order);
                        stack.push(Operand::Owned(OwnerHandle::Shared(owner)));
                        false
                    }
                }
            }
        };
        Ok(success)
    }
    pub(super) fn shared_buffer_operation(
        &self,
        handle: &SharedHandle,
        index: Option<i64>,
        span: Span,
    ) -> Result<i64, Diagnostic> {
        if handle.ty != Type::BufferI64 {
            return Err(error("R010", "shared buffer operand type mismatch", span));
        }
        handle.with_view(span, |view| {
            let values = view
                .buffer_i64()
                .ok_or_else(|| error("R010", "shared buffer storage missing", span))?;
            match index {
                Some(index) => usize::try_from(index)
                    .ok()
                    .and_then(|index| values.get(index))
                    .copied()
                    .ok_or_else(|| error("R005", "buffer index out of bounds", span)),
                None => i64::try_from(values.len())
                    .map_err(|_| error("R105", "buffer length overflow", span)),
            }
        })
    }
    pub(super) fn shared_octet_operation(
        &mut self,
        handle: &SharedHandle,
        op: crate::octets::Operation,
        indices: [usize; 2],
        span: Span,
    ) -> Result<Option<Operand>, Diagnostic> {
        if op.consumes() {
            return Err(error("R106", "shared payload storage is immutable", span));
        }
        if !crate::check::source_octet_matches(
            self.program.type_context(),
            handle.ty,
            op.text_input(),
            self.program.profile().is_shared(),
        ) {
            return Err(error("R010", "shared octet operand type mismatch", span));
        }
        handle.with_view(span, |view| {
            let bytes = view
                .text()
                .map(str::as_bytes)
                .or_else(|| view.bytes())
                .ok_or_else(|| error("R010", "shared octet storage missing", span))?;
            let bytes = if let Some((start, end)) = handle.extent {
                bytes
                    .get(start..end)
                    .ok_or_else(|| error("R106", "shared octet extent expired", span))?
            } else {
                bytes
            };
            self.read_octet_bytes(op, bytes, handle.ty, indices, span)
        })
    }
    pub(super) fn shared_octet_projection(
        &mut self,
        receiver: Operand,
        (text, [start, end]): (bool, [usize; 2]),
        body: &Block,
        stack: &mut Vec<Operand>,
        locals: &Locals,
        span: Span,
    ) -> Result<(), Diagnostic> {
        self.check_access(&receiver, ParameterMode::In, &[], span)?;
        let OwnerHandle::Shared(handle) = owner_snapshot(&receiver, span)? else {
            unreachable!()
        };
        if !crate::check::source_octet_matches(
            self.program.type_context(),
            handle.ty,
            text,
            self.program.profile().is_shared(),
        ) {
            return Err(error("R010", "shared octet view family mismatch", span));
        }
        let (start, end) = handle.with_view(span, |view| {
            let bytes = view
                .text()
                .map(str::as_bytes)
                .or_else(|| view.bytes())
                .ok_or_else(|| error("R010", "shared octet storage missing", span))?;
            let (base, limit) = handle.extent.unwrap_or((0, bytes.len()));
            let length = limit
                .checked_sub(base)
                .ok_or_else(|| error("R106", "invalid shared octet extent", span))?;
            if start > end || end > length {
                return Err(error("TX101", "byte range out of bounds", span));
            }
            let start = base
                .checked_add(start)
                .ok_or_else(|| error("TX101", "byte range overflow", span))?;
            let end = base
                .checked_add(end)
                .ok_or_else(|| error("TX101", "byte range overflow", span))?;
            if text && std::str::from_utf8(&bytes[start..end]).is_err() {
                return Err(error("TX103", "text view splits a Unicode scalar", span));
            }
            Ok((start, end))
        })?;
        let ranged = handle.with_extent((start, end));
        let binding = self.create_view(&receiver, &[], ParameterMode::In, false, span)?;
        *binding.value.borrow_mut() = Some(OwnerHandle::Shared(ranged));
        stack.push(Operand::Reference(binding.clone()));
        let result = self.block(body, stack, &mut locals.clone());
        if result.is_ok() {
            binding.loan.as_ref().unwrap().end(span)?;
            self.end_temporary_view(&receiver, span)?;
        } else {
            binding.loan.as_ref().unwrap().finish();
        }
        binding.value.borrow_mut().take();
        result
    }
    #[inline(never)]
    pub(super) fn stage_shared_variant_match<'b>(
        &mut self,
        node: &'b crate::ast::Node,
        stack: &mut Vec<Operand>,
    ) -> Result<&'b Block, Diagnostic> {
        let NodeKind::VariantMatch { union_type, arms } = &node.kind else {
            unreachable!()
        };
        let span = node.span;
        let receiver = stack
            .last()
            .ok_or_else(|| error("R010", "shared variant match underflow", span))?;
        if receiver.ty() != *union_type {
            return Err(error("R010", "shared variant match type mismatch", span));
        }
        self.check_access(receiver, ParameterMode::In, &[], span)?;
        let OwnerHandle::Shared(handle) = owner_snapshot(receiver, span)? else {
            unreachable!()
        };
        let tag = handle.with_view(span, |view| {
            view.variant_tag()
                .ok_or_else(|| error("R010", "shared variant tag missing", span))
        })?;
        let body = arms
            .iter()
            .find(|(actual, _)| *actual == tag)
            .map(|(_, body)| body)
            .ok_or_else(|| error("R010", "shared variant exhaustive arm missing", span))?;
        let payload_ty = self
            .program
            .type_context()
            .variant_payload_type(*union_type, tag)
            .map_err(|_| error("R010", "shared variant payload type mismatch", span))?;
        let payload = if self
            .program
            .type_context()
            .capabilities_of(payload_ty)
            .is_ok_and(|caps| caps.copy)
        {
            let projected = self.shared_view_step(&handle, 0, span)?;
            let value = projected.with_view(span, |view| {
                self.copy_payload_value(payload_ty, view, 0, span)
            })?;
            self.end_temporary_view(receiver, span)?;
            Operand::Scalar(value)
        } else {
            let binding = self.create_view(receiver, &[0], ParameterMode::In, true, span)?;
            if let Operand::Reference(parent) = receiver
                && parent.temporary
                && let Some(loan) = &parent.loan
            {
                loan.auto_end.set(true);
            }
            Operand::Reference(binding)
        };
        stack.pop();
        stack.push(payload);
        Ok(body)
    }
}

#[cfg(test)]
mod buffer_payload_tests {
    use super::*;

    fn runtime<'a>(program: &'a CheckedProgram, limits: &'a RunLimits) -> Runtime<'a, 'a> {
        program
            .reference_shared_schemas
            .prepare(program.into(), limits)
            .unwrap();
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
            heap: Rc::new(Cell::new(0)),
            record_heap: Arc::new(AtomicUsize::new(0)),
            next_order: Rc::new(Cell::new(1)),
            trace: None,
            argument_staging_bytes: 0,
            join_moves: Vec::new(),
            field_actions: Vec::new(),
            join_indexed: BTreeSet::new(),
            shared_schemas: Some(program.reference_shared_schemas.clone()),
            shared_imports: Vec::new(),
        }
    }

    #[test]
    fn failed_buffer_creation_and_extraction_preserve_data_owners_and_accounting() {
        for (name, strong, family) in [
            ("local", "LocalShared", SharedHandleFamily::LocalStrong),
            ("atomic", "AtomicShared", SharedHandleFamily::AtomicStrong),
        ] {
            let source = format!(
                "fn publish(take data Buffer<i64>)->{strong}[Buffer<i64>] \
                 effects [allocation trap nontermination-possible] \
                 {{data {name}.shared.new[Buffer<i64>]}} \
                 fn extract(take owner {strong}[Buffer<i64>])->Buffer<i64> \
                 effects [allocation trap nontermination-possible] \
                 {{owner {name}.shared.try_unwrap.match[Buffer<i64>] \
                 {{}} {{{name}.shared.drop[Buffer<i64>] 0 buffer.new}}}}"
            );
            let program = crate::compile_with_profile(
                &source,
                &Default::default(),
                crate::check::LanguageProfile::SharedOwnershipExperiment0,
            )
            .unwrap();
            let extract = program
                .program()
                .functions
                .iter()
                .find(|function| function.name == "extract")
                .unwrap()
                .body
                .iter()
                .find(|node| matches!(node.kind, NodeKind::SharedMatch { .. }))
                .unwrap();
            let defaults = RunLimits::default();
            let mut creation_limit = defaults.clone();
            let mut extraction_limit = defaults.clone();
            let work_limit = RunLimits {
                max_steps: 0,
                ..defaults.clone()
            };
            let mut runtime = runtime(&program, &defaults);
            let span = Span::default();
            let mut values = Vec::with_capacity(256);
            values.extend_from_slice(&[i64::MIN, -1, 0, i64::MAX]);
            let pointer = values.as_ptr();
            let capacity = values.capacity();
            let buffer = runtime.allocate(values, span).unwrap();
            let mut stack = vec![Operand::Owned(OwnerHandle::Buffer(buffer.clone()))];
            let prepared = runtime.prepare_export(&stack[0], span).unwrap();
            creation_limit.max_heap_bytes =
                runtime.heap.get() + 512 + prepared.payload.reserved_bytes() + 512 - 1;
            drop(prepared);
            let ordinary_charge = runtime.heap.get();

            // Fail after staging the original allocation, before committing any move.
            runtime.limits = &creation_limit;
            assert_eq!(
                runtime
                    .shared_operation(
                        SharedOperation::New,
                        family,
                        &TypeExpr::Ground(Type::BufferI64),
                        &mut stack,
                        span,
                    )
                    .unwrap_err()
                    .code,
                "R105"
            );
            assert_eq!(stack.len(), 1);
            assert_eq!(stack[0].ty(), Type::BufferI64);
            assert_eq!(buffer.storage.borrow().values.as_ptr(), pointer);
            assert_eq!(buffer.storage.borrow().values, [i64::MIN, -1, 0, i64::MAX]);
            assert_eq!(runtime.heap.get(), ordinary_charge);
            assert_eq!(runtime.record_heap.load(Ordering::Relaxed), 0);

            runtime.limits = &work_limit;
            assert_eq!(
                runtime.prepare_export(&stack[0], span).err().unwrap().code,
                "R100"
            );
            assert_eq!(buffer.storage.borrow().values.as_ptr(), pointer);
            assert_eq!(runtime.heap.get(), ordinary_charge);
            runtime.limits = &defaults;
            runtime
                .shared_operation(
                    SharedOperation::New,
                    family,
                    &TypeExpr::Ground(Type::BufferI64),
                    &mut stack,
                    span,
                )
                .unwrap();
            assert!(buffer.storage.borrow().values.is_empty());
            drop(buffer);
            assert_eq!(runtime.heap.get(), 0);
            let OwnerHandle::Shared(owner) = owner_snapshot(&stack[0], span).unwrap() else {
                panic!("expected shared Buffer owner");
            };
            let shared_charge = runtime.record_heap.load(Ordering::Relaxed);
            let import_charge = owner
                .with_edge(span, |edge| {
                    let payload = edge_payload(edge, span)?;
                    assert_eq!(payload.view().buffer_i64().unwrap().as_ptr(), pointer);
                    Ok(payload.reserved_bytes() + 192)
                })
                .unwrap();
            extraction_limit.max_heap_bytes = shared_charge + import_charge - 1;
            runtime.limits = &extraction_limit;
            assert_eq!(
                runtime
                    .stage_shared_match(extract, &mut stack)
                    .unwrap_err()
                    .code,
                "R105"
            );
            assert_eq!(stack.len(), 1);
            assert_eq!(runtime.heap.get(), 0);
            assert_eq!(runtime.record_heap.load(Ordering::Relaxed), shared_charge);
            owner
                .with_edge(span, |edge| {
                    assert_eq!(
                        edge_payload(edge, span)?
                            .view()
                            .buffer_i64()
                            .unwrap()
                            .as_ptr(),
                        pointer
                    );
                    Ok(())
                })
                .unwrap();

            runtime.limits = &work_limit;
            assert_eq!(
                runtime
                    .stage_shared_match(extract, &mut stack)
                    .unwrap_err()
                    .code,
                "R100"
            );
            assert_eq!(runtime.heap.get(), 0);
            assert_eq!(runtime.record_heap.load(Ordering::Relaxed), shared_charge);
            runtime.limits = &defaults;
            assert!(runtime.stage_shared_match(extract, &mut stack).unwrap());
            let OwnerHandle::Buffer(output) = owner_snapshot(&stack[0], span).unwrap() else {
                panic!("expected extracted Buffer owner");
            };
            {
                let storage = output.storage.borrow();
                assert_eq!(storage.values.as_ptr(), pointer);
                assert_eq!(storage.values.capacity(), capacity);
                assert_eq!(storage.values, [i64::MIN, -1, 0, i64::MAX]);
            }
            assert_eq!(runtime.record_heap.load(Ordering::Relaxed), 0);
            assert_eq!(runtime.heap.get(), import_charge);
            drop(output);
            drop(stack);
            assert_eq!(runtime.heap.get(), 0);
        }
    }

    #[test]
    fn nested_buffer_projection_traps_release_all_ordinary_and_shared_reservations() {
        for (family, strong, weak) in [
            ("local", "LocalShared", "LocalWeak"),
            ("atomic", "AtomicShared", "AtomicWeak"),
        ] {
            let source = format!(
                r#"
                record Bundle {{ data Buffer<i64>, child {strong}[Buffer<i64>], weak {weak}[Buffer<i64>] }}
                fn main() effects [allocation trap nontermination-possible] {{
                    4 buffer.new {family}.shared.new[Buffer<i64>] let child
                    2 buffer.new child {family}.shared.retain[Buffer<i64>]
                    child {family}.shared.downgrade[Buffer<i64>] record.new Bundle
                    {family}.shared.new[Bundle] let parent
                    child {family}.shared.drop[Buffer<i64>]
                    parent {family}.shared.payload[Bundle]
                    field.with Bundle data in {{ 2 buffer.get drop }}
                }}
                "#
            );
            let program = crate::compile_with_profile(
                &source,
                &Default::default(),
                crate::check::LanguageProfile::SharedOwnershipExperiment0,
            )
            .unwrap();
            let limits = RunLimits::default();
            let mut runtime = runtime(&program, &limits);
            assert_eq!(
                runtime
                    .call("main", &mut Vec::new(), Span::default())
                    .err()
                    .unwrap()
                    .code,
                "R005"
            );
            assert_eq!(runtime.heap.get(), 0, "{family}");
            assert_eq!(runtime.record_heap.load(Ordering::Relaxed), 0, "{family}");
            assert!(
                runtime
                    .loans
                    .iter()
                    .all(|loan| { loan.upgrade().is_none_or(|loan| !loan.active.get()) })
            );
        }
    }
}
